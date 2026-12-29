use anyhow::{anyhow, Context, Result};
use gix::{
    bstr::{BStr, ByteSlice},
    Repository,
};
pub type Oid = gix::ObjectId;
use std::{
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
    pub other_worktree: bool,
    pub parents: Vec<usize>,
}

impl Branch {
    pub fn marker(&self) -> &'static str {
        if self.current {
            "* "
        } else if self.other_worktree {
            "× "
        } else {
            ""
        }
    }
}

#[derive(Clone, Debug)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub detached: bool,
    pub current: bool,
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
    dates: Arc<Mutex<HashMap<Oid, HashMap<PathBuf, FileDates>>>>,
    changes: ChangeCache,
}

impl Repo {
    pub fn discover(path: &Path) -> Result<Self> {
        let mut git = gix::discover(path)?;
        git.object_cache_size(16 * 1024 * 1024);
        let root = git
            .workdir()
            .context("repository has no working tree")?
            .to_owned();
        Ok(Self {
            git,
            root,
            dates: Arc::new(Mutex::new(HashMap::new())),
            changes: Arc::new(Mutex::new(lru::LruCache::new(
                NonZeroUsize::new(32).unwrap(),
            ))),
        })
    }

    pub fn worker_handle(&self) -> Result<Self> {
        let mut worker = Self::discover(&self.root)?;
        worker.changes = Arc::clone(&self.changes);
        worker.dates = Arc::clone(&self.dates);
        Ok(worker)
    }

    pub fn resolve(&self, name: &str) -> Result<Oid> {
        Ok(self
            .git
            .rev_parse_single(name)?
            .object()?
            .peel_to_commit()?
            .id)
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
            left: Source::Commit(if three {
                self.git
                    .merge_base(a, b)?
                    .context("no merge base")?
                    .detach()
            } else {
                a
            }),
            right: Source::Commit(b),
        })
    }

    fn tree(&self, source: &Source) -> Result<gix::Tree<'_>> {
        match source {
            Source::Commit(oid) => Ok(self.git.find_commit(*oid)?.tree()?),
            Source::Empty => Ok(self.git.empty_tree()),
            _ => Err(anyhow!("source has no tree")),
        }
    }

    pub fn directory_exists(&self, source: &Source, path: &Path) -> Result<bool> {
        if path.as_os_str().is_empty() {
            return Ok(true);
        }
        Ok(self
            .tree(source)?
            .lookup_entry_by_path(path)?
            .is_some_and(|entry| entry.mode().is_tree()))
    }

    pub fn tree_entries(
        &self,
        source: &Source,
        path: &Path,
        recursive: bool,
    ) -> Result<Vec<(PathBuf, bool)>> {
        let tree = self.tree(source)?;
        let tree = if path.as_os_str().is_empty() {
            tree
        } else {
            let entry = tree
                .lookup_entry_by_path(path)?
                .context("directory does not exist")?;
            self.git.find_tree(entry.object_id())?
        };
        fn walk(
            repo: &Repository,
            tree: gix::Tree<'_>,
            parent: &Path,
            recursive: bool,
            out: &mut Vec<(PathBuf, bool)>,
        ) -> Result<()> {
            for entry in tree.iter() {
                let entry = entry?;
                let path = parent.join(path_from_bytes(entry.filename()));
                let directory = entry.mode().is_tree();
                if directory || entry.mode().is_blob_or_symlink() {
                    out.push((path.clone(), directory));
                    if directory && recursive {
                        walk(repo, repo.find_tree(entry.id().detach())?, &path, true, out)?;
                    }
                }
            }
            Ok(())
        }
        let mut out = Vec::new();
        walk(&self.git, tree, Path::new(""), recursive, &mut out)?;
        Ok(out)
    }

    pub fn path_signature(
        &self,
        commit: Oid,
        path: &Path,
    ) -> Result<Option<(Oid, gix::objs::tree::EntryMode)>> {
        Ok(self
            .tree(&Source::Commit(commit))?
            .lookup_entry_by_path(path)?
            .map(|entry| (entry.object_id(), entry.mode())))
    }

    pub fn tracked(&self, path: &Path) -> Result<bool> {
        Ok(self
            .git
            .index_or_empty()?
            .entry_by_path_and_stage(
                path.as_os_str().as_encoded_bytes().as_bstr(),
                gix::index::entry::Stage::Unconflicted,
            )
            .is_some())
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
                    Ok(meta) if meta.is_file() => Ok(Some(std::fs::read(full)?)),
                    Ok(_) => Ok(None),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e.into()),
                };
            }
            Source::Index => self
                .git
                .index_or_empty()?
                .entry_by_path_and_stage(
                    path.as_os_str().as_encoded_bytes().as_bstr(),
                    gix::index::entry::Stage::Unconflicted,
                )
                .map(|entry| entry.id),
            Source::Empty => None,
            Source::Commit(_) => self
                .tree(source)?
                .lookup_entry_by_path(path)?
                .filter(|entry| entry.mode().is_blob_or_symlink())
                .map(|entry| entry.object_id()),
        };
        oid.filter(|id| !id.is_null())
            .map(|id| self.git.find_blob(id).map(|blob| blob.data.clone()))
            .transpose()
            .map_err(Into::into)
    }

    fn diff_worktree_blob(
        &self,
        path: &Path,
        pipeline: &mut gix::filter::Pipeline<'_>,
        index: &gix::index::State,
    ) -> Result<Vec<u8>> {
        use std::io::Read;
        let data = self.blob(&Source::Worktree, path)?.unwrap_or_default();
        if !std::fs::symlink_metadata(self.root.join(path)).is_ok_and(|meta| meta.is_file()) {
            return Ok(data);
        }
        let mut converted = Vec::new();
        pipeline
            .convert_to_git(data.as_slice(), path, index)?
            .read_to_end(&mut converted)?;
        Ok(converted)
    }

    pub fn diff_blobs(&self, comparison: &Comparison, path: &Path) -> Result<(Vec<u8>, Vec<u8>)> {
        let old = self.blob(&comparison.left, path)?.unwrap_or_default();
        let new = if comparison.right == Source::Worktree {
            let (mut pipeline, index) = self.git.filter_pipeline(None)?;
            self.diff_worktree_blob(path, &mut pipeline, &index)?
        } else {
            self.blob(&comparison.right, path)?.unwrap_or_default()
        };
        Ok((old, new))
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
        let mut changes = if immutable {
            let left = self.tree(&comparison.left)?;
            let right = self.tree(&comparison.right)?;
            let mut result = Vec::new();
            use gix::object::tree::diff::Change as TreeChange;
            left.changes()?
                .options(|options| {
                    options.track_path().track_rewrites(None);
                })
                .for_each_to_obtain_tree(&right, |change| {
                    let (status, mode) = match change {
                        TreeChange::Addition { entry_mode, .. } => ('A', entry_mode),
                        TreeChange::Deletion { entry_mode, .. } => ('D', entry_mode),
                        TreeChange::Modification {
                            entry_mode,
                            previous_entry_mode,
                            ..
                        } => (
                            if entry_mode.kind() != previous_entry_mode.kind() {
                                'T'
                            } else {
                                'M'
                            },
                            entry_mode,
                        ),
                        TreeChange::Rewrite { entry_mode, .. } => ('R', entry_mode),
                    };
                    if !mode.is_tree() {
                        result.push(Change {
                            path: path_from_bytes(change.location()),
                            status,
                            staged: false,
                            stats: None,
                        });
                    }
                    Ok(std::ops::ControlFlow::Continue(()))
                })?;
            result
        } else if comparison.left == Source::Index && comparison.right == Source::Worktree {
            self.status_changes(false)?
        } else if comparison.right == Source::Index {
            use gix::diff::index::ChangeRef;
            let tree = self.tree(&comparison.left)?;
            let index = self.git.index_or_empty()?;
            let mut result = Vec::new();
            self.git.tree_index_status(
                &tree.id,
                &index,
                None,
                gix::status::tree_index::TrackRenames::Disabled,
                |change, _, _| {
                    let status = match change {
                        ChangeRef::Addition { .. } => 'A',
                        ChangeRef::Deletion { .. } => 'D',
                        _ => 'M',
                    };
                    result.push(Change {
                        path: path_from_bytes(change.location()),
                        status,
                        staged: true,
                        stats: None,
                    });
                    Ok(std::ops::ControlFlow::Continue(()))
                },
            )?;
            result
        } else {
            return Err(anyhow!("unsupported comparison"));
        };
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        if stats {
            let mut filter = (comparison.right == Source::Worktree)
                .then(|| self.git.filter_pipeline(None))
                .transpose()?;
            for change in &mut changes {
                let old = self.blob(&comparison.left, &change.path);
                let new = match &mut filter {
                    Some((pipeline, index)) => {
                        self.diff_worktree_blob(&change.path, pipeline, index)
                    }
                    None => self
                        .blob(&comparison.right, &change.path)
                        .map(Option::unwrap_or_default),
                };
                change.stats = match (old, new) {
                    (Ok(old), Ok(new)) => crate::text_diff::stats(&old.unwrap_or_default(), &new),
                    _ => None,
                };
            }
        }
        if immutable && stats {
            self.changes
                .lock()
                .unwrap()
                .put(comparison.clone(), changes.clone());
        }
        Ok(changes)
    }

    fn status_changes(&self, include_staged: bool) -> Result<Vec<Change>> {
        use gix::status::{index_worktree::iter::Summary, Item, UntrackedFiles};
        let platform = self
            .git
            .status(gix::progress::Discard)?
            .untracked_files(UntrackedFiles::Files)
            .index_worktree_rewrites(None)
            .tree_index_track_renames(gix::status::tree_index::TrackRenames::Disabled)
            .index_worktree_submodules(gix::status::Submodule::Given {
                ignore: gix::submodule::config::Ignore::All,
                check_dirty: false,
            });
        let mut changes = std::collections::BTreeMap::<PathBuf, Change>::new();
        let items: Box<dyn Iterator<Item = gix::Result<Item>>> = if include_staged {
            Box::new(platform.into_iter(Vec::new())?)
        } else {
            Box::new(
                platform
                    .into_index_worktree_iter(Vec::new())?
                    .map(|item| item.map(Item::IndexWorktree)),
            )
        };
        for item in items {
            let item = item?;
            let path = path_from_bytes(item.location());
            let (status, staged) = match item {
                Item::IndexWorktree(item) => {
                    let Some(summary) = item.summary() else {
                        continue;
                    };
                    (
                        match summary {
                            Summary::Removed => 'D',
                            Summary::Added | Summary::IntentToAdd => 'A',
                            Summary::TypeChange => 'T',
                            Summary::Conflict => 'U',
                            _ => 'M',
                        },
                        false,
                    )
                }
                Item::TreeIndex(change) => {
                    if !include_staged {
                        continue;
                    }
                    use gix::diff::index::Change;
                    (
                        match change {
                            Change::Addition { .. } => 'A',
                            Change::Deletion { .. } => 'D',
                            _ => 'M',
                        },
                        true,
                    )
                }
            };
            changes
                .entry(path.clone())
                .and_modify(|entry| {
                    entry.staged |= staged;
                    if status == 'U'
                        || entry.status != 'U'
                            && (status == 'D' || entry.status != 'D' && status == 'A')
                    {
                        entry.status = status;
                    }
                })
                .or_insert(Change {
                    path,
                    status,
                    staged,
                    stats: None,
                });
        }
        Ok(changes.into_values().collect())
    }

    pub fn dirty(&self) -> Result<Vec<Change>> {
        self.status_changes(true)
    }

    pub fn parent(&self, oid: Oid) -> Result<Option<Oid>> {
        Ok(self
            .git
            .find_commit(oid)?
            .parent_ids()
            .next()
            .map(|id| id.detach()))
    }

    pub fn current_parent(&self) -> Result<Branch> {
        let branches = self.branches()?;
        let current = branches
            .iter()
            .find(|b| b.current)
            .context("no current branch")?;
        Ok(branches[*current
            .parents
            .first()
            .context("no inferred parent branch")?]
        .clone())
    }

    pub fn branches(&self) -> Result<Vec<Branch>> {
        let mut branches = Vec::new();
        let head = self.git.head_name()?;
        let mut checked_out = HashSet::new();
        for worktree in self.git.worktrees()? {
            if let Ok(repo) = worktree.into_repo_with_possibly_inaccessible_worktree() {
                if let Ok(Some(name)) = repo.head_name() {
                    checked_out.insert(name.to_string());
                }
            }
        }
        // Include the main worktree when invoked from a linked worktree.
        if let Ok(main) = gix::open(self.git.common_dir()) {
            if let Ok(Some(name)) = main.head_name() {
                checked_out.insert(name.to_string());
            }
        }
        let refs = self.git.references()?;
        for reference in refs.local_branches()? {
            let mut branch = reference?;
            let name = branch.name().shorten().to_string();
            let current = head
                .as_ref()
                .is_some_and(|head| head.as_ref() == branch.name());
            let other_worktree = !current && checked_out.contains(&branch.name().to_string());
            let oid = branch.peel_to_commit()?.id;
            branches.push(Branch {
                name,
                oid,
                current,
                other_worktree,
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
                        Ok(commit) => commit.parent_ids().map(|id| id.detach()).collect(),
                        Err(_) if self.git.is_shallow()? => {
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
        let mut tips = HashMap::<Oid, Vec<usize>>::new();
        for (i, branch) in branches.iter().enumerate() {
            tips.entry(branch.oid).or_default().push(i);
        }
        let walk = self
            .git
            .rev_walk(branches.iter().map(|branch| branch.oid))
            .sorting(gix::revision::walk::Sorting::TopoOrder)
            .all()?;
        let mut lanes = Vec::new();
        let mut rows = Vec::new();
        for oid in walk {
            let info = oid?;
            let oid = info.id;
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
                            branches[*index].marker(),
                            branches[*index].name
                        ),
                    ));
                }
            }
            let parents = info
                .parent_ids
                .iter()
                .filter(|id| !lanes.contains(id))
                .copied()
                .collect::<Vec<_>>();
            lanes.splice(lane..=lane, parents);
            if rows.len() == branches.len() {
                break;
            }
        }
        Ok(rows)
    }

    pub fn file_dates(&self, oid: Oid, paths: &[PathBuf]) -> Result<Vec<FileDates>> {
        let mut cache = self.dates.lock().unwrap();
        if let std::collections::hash_map::Entry::Vacant(entry) = cache.entry(oid) {
            let mut dates = HashMap::<PathBuf, FileDates>::new();
            let walk = self
                .git
                .rev_walk([oid])
                .sorting(gix::revision::walk::Sorting::DateOrder)
                .all()?;
            for info in walk {
                let info = info?;
                if info.parent_ids.len() > 1 {
                    continue;
                }
                let comparison = Comparison {
                    left: info
                        .parent_ids
                        .first()
                        .copied()
                        .map(Source::Commit)
                        .unwrap_or(Source::Empty),
                    right: Source::Commit(info.id),
                };
                let changes = self.changes(&comparison)?;
                let timestamp = info.commit_time.unwrap_or(0);
                for delta in changes {
                    let path = delta.path.as_path();

                    for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
                        let date = dates.entry(ancestor.to_owned()).or_default();
                        if date.modified == 0 {
                            date.modified = timestamp;
                        }
                        if delta.status == 'A' {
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
        self.git_write_at(&self.root, args)
    }

    pub fn git_write_at(&self, dir: &Path, args: &[&std::ffi::OsStr]) -> Result<()> {
        let output = Command::new("git").current_dir(dir).args(args).output()?;
        if !output.status.success() {
            return Err(anyhow!(
                "{}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }

    pub fn head_commit(&self) -> Result<Oid> {
        self.resolve("HEAD")
    }

    /// True when `source` is the commit currently checked out in this worktree.
    pub fn is_checked_out(&self, source: &Source) -> bool {
        match source {
            Source::Worktree | Source::Index => true,
            Source::Commit(oid) => self.head_commit().ok() == Some(*oid),
            Source::Empty => false,
        }
    }

    pub fn worktrees(&self) -> Result<Vec<Worktree>> {
        let mut worktrees = Vec::new();
        if let Ok(main) = self.git.main_repo() {
            if let Some(worktree) = worktree_from_repo(&main, &self.root) {
                worktrees.push(worktree);
            }
        }
        for proxy in self.git.worktrees()? {
            let fallback = proxy.base().ok();
            match proxy.into_repo_with_possibly_inaccessible_worktree() {
                Ok(repo) => {
                    if let Some(worktree) = worktree_from_repo(&repo, &self.root) {
                        worktrees.push(worktree);
                    } else if let Some(path) = fallback {
                        worktrees.push(inaccessible_worktree(path, &self.root));
                    }
                }
                Err(_) => {
                    if let Some(path) = fallback {
                        worktrees.push(inaccessible_worktree(path, &self.root));
                    }
                }
            }
        }
        Ok(worktrees)
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    left == right
        || left
            .canonicalize()
            .is_ok_and(|path| right.canonicalize().is_ok_and(|other| path == other))
}

fn inaccessible_worktree(path: PathBuf, current_root: &Path) -> Worktree {
    Worktree {
        current: same_path(&path, current_root),
        path,
        branch: None,
        detached: true,
    }
}

fn worktree_from_repo(repo: &Repository, current_root: &Path) -> Option<Worktree> {
    let path = repo.workdir()?.to_owned();
    let branch = repo
        .head_name()
        .ok()
        .flatten()
        .map(|name| name.shorten().to_string());
    Some(Worktree {
        current: same_path(&path, current_root),
        detached: branch.is_none(),
        branch,
        path,
    })
}

fn path_from_bytes(path: &BStr) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(path.as_ref()))
}

/// Render a forest from parent links. Shared by stacked branches and stacked PRs.
pub fn forest_tree(
    len: usize,
    parent: impl Fn(usize) -> Option<usize>,
    label: impl Fn(usize) -> String,
    root: Option<usize>,
) -> Vec<(usize, String)> {
    let mut children = vec![Vec::new(); len];
    let mut roots = Vec::new();
    for i in 0..len {
        if let Some(parent) = parent(i).filter(|&p| p < len && p != i) {
            children[parent].push(i);
        } else {
            roots.push(i);
        }
    }
    struct Walk<'a, L> {
        children: &'a [Vec<usize>],
        label: &'a L,
        seen: HashSet<usize>,
        out: Vec<(usize, String)>,
    }
    impl<L: Fn(usize) -> String> Walk<'_, L> {
        fn visit(&mut self, i: usize, prefix: &str, connector: &str, next_prefix: &str) {
            if !self.seen.insert(i) {
                return;
            }
            self.out
                .push((i, format!("{prefix}{connector}{}", (self.label)(i))));
            for (pos, child) in self.children[i].iter().enumerate() {
                let last = pos + 1 == self.children[i].len();
                self.visit(
                    *child,
                    next_prefix,
                    if last { "└─ " } else { "├─ " },
                    &format!("{next_prefix}{}", if last { "   " } else { "│  " }),
                );
            }
        }
    }
    let mut walk = Walk {
        children: &children,
        label: &label,
        seen: HashSet::new(),
        out: Vec::new(),
    };
    for i in root.map(|i| vec![i]).unwrap_or(roots) {
        walk.visit(i, "", "", "");
    }
    for i in 0..len {
        if !walk.seen.contains(&i) {
            walk.visit(i, "", "", "");
        }
    }
    walk.out
}

pub fn branch_tree(branches: &[Branch], root: Option<usize>) -> Vec<(usize, String)> {
    forest_tree(
        branches.len(),
        |i| branches[i].parents.first().copied(),
        |i| format!("{}{}", branches[i].marker(), branches[i].name),
        root,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn status_and_filtered_diff_match_git_semantics() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitattributes"), "*.txt text eol=lf\n").unwrap();
        std::fs::write(root.join(".gitignore"), "ignored\n").unwrap();
        std::fs::write(root.join("file.txt"), "first\nsecond\n").unwrap();
        std::fs::write(root.join("deleted"), "old\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "initial"]);
        std::fs::write(root.join("file.txt"), "first\r\nmodified\r\n").unwrap();
        std::fs::write(root.join("staged"), "staged\n").unwrap();
        git(root, &["add", "staged"]);
        std::fs::remove_file(root.join("deleted")).unwrap();
        std::fs::write(root.join("untracked"), "untracked\n").unwrap();
        std::fs::write(root.join("ignored"), "ignored\n").unwrap();
        let repo = Repo::discover(root).unwrap();
        let changes = repo
            .changes_with_stats(
                &Comparison {
                    left: Source::Index,
                    right: Source::Worktree,
                },
                true,
            )
            .unwrap();
        assert_eq!(
            changes
                .iter()
                .map(|c| (c.path.to_str().unwrap(), c.status, c.stats))
                .collect::<Vec<_>>(),
            vec![
                ("deleted", 'D', Some((0, 1))),
                ("file.txt", 'M', Some((1, 1))),
                ("untracked", 'A', Some((1, 0)))
            ]
        );
        git(root, &["config", "core.fsmonitor", "false"]);
        git(root, &["config", "core.untrackedCache", "true"]);
        git(root, &["status", "--porcelain=v1", "-uall"]);
        git(root, &["config", "core.fsmonitor", "true"]);
        let repo = Repo::discover(root).unwrap();
        let cached = repo.status_changes(false).unwrap();
        assert_eq!(
            cached
                .iter()
                .map(|c| (c.path.to_str().unwrap(), c.status))
                .collect::<Vec<_>>(),
            vec![("deleted", 'D'), ("file.txt", 'M'), ("untracked", 'A')]
        );
        let all = repo.dirty().unwrap();
        assert_eq!(
            all.iter()
                .filter(|c| c.staged)
                .map(|c| c.path.to_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["staged"]
        );
        let staged = repo
            .changes(&Comparison {
                left: Source::Commit(repo.resolve("HEAD").unwrap()),
                right: Source::Index,
            })
            .unwrap();
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].path, Path::new("staged"));
    }

    #[test]
    fn worktrees_include_main_and_linked_checkouts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("file.txt"), "one\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "initial"]);
        git(root, &["branch", "feature"]);
        let linked = tempfile::tempdir().unwrap();
        git(
            root,
            &[
                "worktree",
                "add",
                linked.path().to_str().unwrap(),
                "feature",
            ],
        );
        let repo = Repo::discover(root).unwrap();
        let worktrees = repo.worktrees().unwrap();
        assert_eq!(worktrees.len(), 2);
        assert!(worktrees.iter().any(|worktree| {
            worktree.current && worktree.branch.as_deref() == Some("main") && !worktree.detached
        }));
        assert!(worktrees.iter().any(|worktree| {
            !worktree.current
                && worktree.branch.as_deref() == Some("feature")
                && same_path(&worktree.path, linked.path())
        }));
        git(
            root,
            &[
                "worktree",
                "remove",
                "--force",
                linked.path().to_str().unwrap(),
            ],
        );
    }
}
