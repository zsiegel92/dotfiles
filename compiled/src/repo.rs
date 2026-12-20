use anyhow::{anyhow, Context, Result};
use git2::{BranchType, Delta, Diff, DiffOptions, Oid, Repository, Status, StatusOptions};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Worktree,
    Index,
    Commit(Oid),
    Empty,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Comparison {
    pub left: Source,
    pub right: Source,
}

#[derive(Clone, Debug)]
pub struct Change {
    pub path: PathBuf,
    pub status: char,
    pub staged: bool,
    pub stats: Option<(usize, usize)>,
}

#[derive(Clone, Debug)]
pub struct Branch {
    pub name: String,
    pub oid: Oid,
    pub current: bool,
    pub parents: Vec<usize>,
}

#[derive(Clone, Copy, Default)]
pub struct FileDates {
    pub modified: i64,
    pub added: i64,
}

type ChangeCache = Arc<Mutex<lru::LruCache<Comparison, Vec<Change>>>>;

pub struct Repo {
    pub git: Repository,
    pub root: PathBuf,
    dates: RefCell<HashMap<Oid, HashMap<PathBuf, FileDates>>>,
    changes: ChangeCache,
}

impl Repo {
    pub fn discover(path: &Path) -> Result<Self> {
        let git = Repository::discover(path)?;
        let root = git
            .workdir()
            .context("repository has no working tree")?
            .to_owned();
        Ok(Self {
            git,
            root,
            dates: RefCell::new(HashMap::new()),
            changes: Arc::new(Mutex::new(lru::LruCache::new(
                NonZeroUsize::new(32).unwrap(),
            ))),
        })
    }

    pub fn worker_handle(&self) -> Result<Self> {
        let mut worker = Self::discover(&self.root)?;
        worker.changes = Arc::clone(&self.changes);
        Ok(worker)
    }

    pub fn resolve(&self, name: &str) -> Result<Oid> {
        Ok(self.git.revparse_single(name)?.peel_to_commit()?.id())
    }

    pub fn compare(&self, spec: &str) -> Result<Comparison> {
        let (a, b, three) = if let Some((a, b)) = spec.split_once("...") {
            (a, b, true)
        } else if let Some((a, b)) = spec.split_once("..") {
            (a, b, false)
        } else {
            return Err(anyhow!("expected A..B or A...B"));
        };
        let a = self.resolve(if a.is_empty() { "HEAD" } else { a })?;
        let b = self.resolve(if b.is_empty() { "HEAD" } else { b })?;
        Ok(Comparison {
            left: Source::Commit(if three { self.git.merge_base(a, b)? } else { a }),
            right: Source::Commit(b),
        })
    }

    pub fn tree(&self, source: &Source) -> Result<Option<git2::Tree<'_>>> {
        match source {
            Source::Commit(oid) => Ok(Some(self.git.find_commit(*oid)?.tree()?)),
            Source::Empty => Ok(None),
            _ => Err(anyhow!("source has no tree")),
        }
    }

    pub fn path_signature(&self, commit: Oid, path: &Path) -> Result<Option<(Oid, i32)>> {
        let tree = self.git.find_commit(commit)?.tree()?;
        match tree.get_path(path) {
            Ok(entry) => Ok(Some((entry.id(), entry.filemode()))),
            Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn blob(&self, source: &Source, path: &Path) -> Result<Option<Vec<u8>>> {
        let oid = match source {
            Source::Worktree => {
                let full = self.root.join(path);
                return match std::fs::symlink_metadata(&full) {
                    Ok(meta) if meta.file_type().is_symlink() => Ok(Some(
                        std::fs::read_link(full)?
                            .as_os_str()
                            .as_encoded_bytes()
                            .to_vec(),
                    )),
                    Ok(_) => Ok(Some(std::fs::read(full)?)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e.into()),
                };
            }
            Source::Index => self.git.index()?.get_path(path, 0).map(|entry| entry.id),
            Source::Empty => None,
            Source::Commit(_) => {
                let tree = self.tree(source)?.unwrap();
                match tree.get_path(path) {
                    Ok(entry) => Some(entry.id()),
                    Err(e) if e.code() == git2::ErrorCode::NotFound => None,
                    Err(e) => return Err(e.into()),
                }
            }
        };
        oid.map(|id| self.git.find_blob(id).map(|blob| blob.content().to_vec()))
            .transpose()
            .map_err(Into::into)
    }

    pub fn diff(&self, comparison: &Comparison, path: Option<&Path>) -> Result<Diff<'_>> {
        let mut opts = DiffOptions::new();
        opts.include_untracked(true)
            .recurse_untracked_dirs(true)
            .show_untracked_content(true);
        if let Some(path) = path {
            opts.disable_pathspec_match(true).pathspec(path);
        }
        match (&comparison.left, &comparison.right) {
            (Source::Index, Source::Worktree) => {
                Ok(self.git.diff_index_to_workdir(None, Some(&mut opts))?)
            }
            (left, Source::Index) => {
                Ok(self
                    .git
                    .diff_tree_to_index(self.tree(left)?.as_ref(), None, Some(&mut opts))?)
            }
            (left, Source::Worktree) => Ok(self
                .git
                .diff_tree_to_workdir_with_index(self.tree(left)?.as_ref(), Some(&mut opts))?),
            (left, right) => Ok(self.git.diff_tree_to_tree(
                self.tree(left)?.as_ref(),
                self.tree(right)?.as_ref(),
                Some(&mut opts),
            )?),
        }
    }

    pub fn changes(&self, comparison: &Comparison) -> Result<Vec<Change>> {
        self.changes_with_stats(comparison, false)
    }

    pub fn changes_with_stats(&self, comparison: &Comparison, stats: bool) -> Result<Vec<Change>> {
        let immutable = matches!(comparison.left, Source::Commit(_) | Source::Empty)
            && matches!(comparison.right, Source::Commit(_) | Source::Empty);
        if immutable {
            if let Some(cached) = self.changes.lock().unwrap().get(comparison) {
                return Ok(cached.clone());
            }
        }
        let diff = self.diff(comparison, None)?;
        let changes: Vec<_> = diff
            .deltas()
            .enumerate()
            .filter_map(|(i, delta)| {
                let status = match delta.status() {
                    Delta::Added | Delta::Untracked => 'A',
                    Delta::Deleted => 'D',
                    Delta::Modified => 'M',
                    Delta::Typechange => 'T',
                    Delta::Conflicted => 'U',
                    _ => return None,
                };
                Some(Change {
                    path: delta.new_file().path()?.to_owned(),
                    status,
                    staged: false,
                    stats: if stats {
                        git2::Patch::from_diff(&diff, i)
                            .ok()
                            .flatten()
                            .and_then(|patch| patch.line_stats().ok())
                            .map(|(_, a, d)| (a, d))
                    } else {
                        None
                    },
                })
            })
            .collect();
        if immutable && stats {
            self.changes
                .lock()
                .unwrap()
                .put(comparison.clone(), changes.clone());
        }
        Ok(changes)
    }

    pub fn dirty(&self) -> Result<Vec<Change>> {
        let mut opts = StatusOptions::new();
        opts.include_untracked(true)
            .recurse_untracked_dirs(true)
            .exclude_submodules(true);
        let statuses = self.git.statuses(Some(&mut opts))?;
        let staged_mask = Status::INDEX_NEW
            | Status::INDEX_MODIFIED
            | Status::INDEX_DELETED
            | Status::INDEX_RENAMED
            | Status::INDEX_TYPECHANGE;
        Ok(statuses
            .iter()
            .map(|entry| {
                let s = entry.status();
                let path = entry.path_bytes();
                #[cfg(unix)]
                let path = PathBuf::from(std::ffi::OsStr::from_bytes(path));
                #[cfg(not(unix))]
                let path = PathBuf::from(String::from_utf8_lossy(path).as_ref());
                let status = if s.is_conflicted() {
                    'U'
                } else if s.intersects(Status::WT_DELETED | Status::INDEX_DELETED) {
                    'D'
                } else if s.intersects(Status::WT_NEW | Status::INDEX_NEW) {
                    'A'
                } else {
                    'M'
                };
                Change {
                    path,
                    status,
                    staged: s.intersects(staged_mask),
                    stats: None,
                }
            })
            .collect())
    }

    pub fn branches(&self) -> Result<Vec<Branch>> {
        let mut branches = Vec::new();
        for item in self.git.branches(Some(BranchType::Local))? {
            let (branch, _) = item?;
            branches.push(Branch {
                name: branch.name()?.context("non-UTF8 branch name")?.to_owned(),
                oid: branch.get().peel_to_commit()?.id(),
                current: branch.is_head(),
                parents: vec![],
            });
        }
        branches.sort_by(|a, b| a.name.cmp(&b.name));
        let mut tips: HashMap<Oid, Vec<usize>> = HashMap::new();
        for (i, branch) in branches.iter().enumerate() {
            tips.entry(branch.oid).or_default().push(i);
        }
        // Each commit is decoded at most once across all parent searches.
        let mut graph = HashMap::<Oid, Vec<Oid>>::new();
        for branch in &mut branches {
            let start = branch.oid;
            let mut queue = VecDeque::from([start]);
            let mut seen = HashSet::from([start]);
            let mut parents = Vec::new();
            while let Some(oid) = queue.pop_front() {
                if oid != start {
                    if let Some(indices) = tips.get(&oid) {
                        parents.extend(indices);
                        continue;
                    }
                }
                if let std::collections::hash_map::Entry::Vacant(entry) = graph.entry(oid) {
                    entry.insert(match self.git.find_commit(oid) {
                        Ok(commit) => commit.parent_ids().collect(),
                        Err(error)
                            if error.code() == git2::ErrorCode::NotFound
                                && self.git.is_shallow() =>
                        {
                            vec![]
                        }
                        Err(error) => return Err(error.into()),
                    });
                }
                for parent in &graph[&oid] {
                    if seen.insert(*parent) {
                        queue.push_back(*parent);
                    }
                }
            }
            branch.parents = parents;
        }
        Ok(branches)
    }

    pub fn git_graph_rows(&self, branches: &[Branch]) -> Result<Vec<(usize, String)>> {
        let mut walk = self.git.revwalk()?;
        let mut tips = HashMap::<Oid, Vec<usize>>::new();
        for (i, branch) in branches.iter().enumerate() {
            walk.push(branch.oid)?;
            tips.entry(branch.oid).or_default().push(i);
        }
        walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)?;
        let mut lanes = Vec::new();
        let mut rows = Vec::new();
        for oid in walk {
            let oid = oid?;
            let lane = if let Some(lane) = lanes.iter().position(|id| *id == oid) {
                lane
            } else {
                lanes.push(oid);
                lanes.len() - 1
            };
            if let Some(indices) = tips.get(&oid) {
                let prefix = (0..lanes.len())
                    .map(|i| if i == lane { "* " } else { "| " })
                    .collect::<String>();
                for index in indices {
                    rows.push((
                        *index,
                        format!(
                            "{prefix}{}{}",
                            if branches[*index].current { "* " } else { "" },
                            branches[*index].name
                        ),
                    ));
                }
            }
            let parents = self
                .git
                .find_commit(oid)?
                .parent_ids()
                .filter(|id| !lanes.contains(id))
                .collect::<Vec<_>>();
            lanes.splice(lane..=lane, parents);
        }
        Ok(rows)
    }

    pub fn file_dates(&self, oid: Oid, paths: &[PathBuf]) -> Result<Vec<FileDates>> {
        let mut cache = self.dates.borrow_mut();
        if let std::collections::hash_map::Entry::Vacant(entry) = cache.entry(oid) {
            let mut dates = HashMap::<PathBuf, FileDates>::new();
            let mut walk = self.git.revwalk()?;
            walk.push(oid)?;
            walk.set_sorting(git2::Sort::TIME | git2::Sort::TOPOLOGICAL)?;
            for id in walk {
                let id = id?;
                let commit = self.git.find_commit(id)?;
                if commit.parent_count() > 1 {
                    continue;
                }
                let left = commit
                    .parent_id(0)
                    .map(Source::Commit)
                    .unwrap_or(Source::Empty);
                let comparison = Comparison {
                    left,
                    right: Source::Commit(id),
                };
                let diff = self.diff(&comparison, None)?;
                let timestamp = commit.time().seconds();
                for delta in diff.deltas() {
                    let Some(path) = delta.new_file().path() else {
                        continue;
                    };
                    for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
                        let date = dates.entry(ancestor.to_owned()).or_default();
                        if date.modified == 0 {
                            date.modified = timestamp;
                        }
                        if delta.status() == Delta::Added {
                            if ancestor == path {
                                if date.added == 0 {
                                    date.added = timestamp;
                                }
                            } else if date.added == 0 || timestamp < date.added {
                                date.added = timestamp;
                            }
                        }
                    }
                }
            }
            entry.insert(dates);
        }
        Ok(paths
            .iter()
            .map(|path| {
                path.strip_prefix(&self.root)
                    .ok()
                    .and_then(|p| cache[&oid].get(p))
                    .copied()
                    .unwrap_or_default()
            })
            .collect())
    }

    pub fn git_write(&self, args: &[&std::ffi::OsStr]) -> Result<()> {
        let output = Command::new("git")
            .current_dir(&self.root)
            .args(args)
            .output()?;
        if !output.status.success() {
            return Err(anyhow!(
                "{}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }
}

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

pub fn branch_tree(branches: &[Branch], root: Option<usize>) -> Vec<(usize, String)> {
    let mut children = vec![Vec::new(); branches.len()];
    let mut roots = Vec::new();
    for (i, branch) in branches.iter().enumerate() {
        if let Some(parent) = branch.parents.first() {
            children[*parent].push(i);
        } else {
            roots.push(i);
        }
    }
    fn visit(
        i: usize,
        branches: &[Branch],
        children: &[Vec<usize>],
        prefix: &str,
        connector: &str,
        next_prefix: &str,
        out: &mut Vec<(usize, String)>,
    ) {
        let branch = &branches[i];
        out.push((
            i,
            format!(
                "{prefix}{connector}{}{}",
                if branch.current { "* " } else { "" },
                branch.name
            ),
        ));
        for (pos, child) in children[i].iter().enumerate() {
            let last = pos + 1 == children[i].len();
            visit(
                *child,
                branches,
                children,
                next_prefix,
                if last { "└─ " } else { "├─ " },
                &format!("{next_prefix}{}", if last { "   " } else { "│  " }),
                out,
            );
        }
    }
    let mut out = Vec::new();
    for i in root.map(|i| vec![i]).unwrap_or(roots) {
        visit(i, branches, &children, "", "", "", &mut out);
    }
    out
}
