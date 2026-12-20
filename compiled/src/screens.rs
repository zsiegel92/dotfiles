use crate::{
    preview::{clean, Preview},
    repo::{branch_tree, Branch, Change, Comparison, Repo, Source},
};
use anyhow::{anyhow, Result};
use git2::Oid;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub enum Item {
    Change(Change),
    Branch(usize),
    File(PathBuf, bool),
    Commit(Oid),
    Help,
}
#[derive(Clone)]
pub struct Entry {
    pub label: String,
    pub search: String,
    pub item: Item,
    pub preview: Preview,
}
#[derive(Clone, Copy, PartialEq)]
pub enum BranchView {
    List,
    Tree,
    Full,
    Handmade,
    Graph,
}

pub enum Mode {
    Changes {
        comparison: Comparison,
        editor_left: Source,
        committed_editor: bool,
        filter: usize,
        content_mode: bool,
        content_query: String,
        filename_query: String,
        file_preview: bool,
    },
    Branches {
        branches: Vec<Branch>,
        view: BranchView,
        browse: bool,
        all: bool,
    },
    Explorer {
        root: PathBuf,
        current: PathBuf,
        source: Source,
        recursive: bool,
        sort: usize,
    },
    History {
        path: PathBuf,
        checkout: bool,
    },
    Stage {
        original: HashSet<PathBuf>,
        selected: HashSet<PathBuf>,
    },
    Help,
    Pager {
        changeset: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Auto,
    Top,
    Left,
}

pub struct Screen {
    pub mode: Mode,
    pub title: String,
    pub query: String,
    pub entries: Vec<Entry>,
    pub matches: Vec<usize>,
    pub cursor: usize,
    pub scroll: usize,
    pub side: bool,
    pub selector: u16,
    pub placement: Placement,
    content_cache: HashMap<PathBuf, Option<String>>,
}

impl Screen {
    pub fn new(mode: Mode, title: String, query: String, side: bool) -> Self {
        Self {
            mode,
            title,
            query,
            side,
            entries: vec![],
            matches: vec![],
            cursor: 0,
            scroll: 0,
            selector: 45,
            placement: Placement::Auto,
            content_cache: HashMap::new(),
        }
    }

    pub fn placement(&self, width: u16) -> Placement {
        match self.placement {
            Placement::Auto if matches!(self.mode, Mode::Changes { .. }) && self.side => {
                Placement::Top
            }
            Placement::Auto if width < 90 => Placement::Top,
            Placement::Auto => Placement::Left,
            placement => placement,
        }
    }

    pub fn current(&self) -> Option<&Entry> {
        self.matches
            .get(self.cursor)
            .and_then(|&index| self.entries.get(index))
    }

    pub fn refresh(&mut self, repo: Option<&Repo>) -> Result<()> {
        let mut entries = Vec::new();
        match &self.mode {
            Mode::Changes { comparison, .. } => {
                let repo = repo.ok_or_else(|| anyhow!("repository required"))?;
                for change in repo.changes_with_stats(comparison, true)? {
                    let display = pathdiff::diff_paths(
                        repo.root.join(&change.path),
                        std::env::current_dir()?,
                    )
                    .unwrap_or_else(|| change.path.clone());
                    let label = clean(&display.to_string_lossy());
                    entries.push(Entry {
                        label: label.clone(),
                        search: label,
                        item: Item::Change(change.clone()),
                        preview: Preview::Diff {
                            path: change.path,
                            comparison: comparison.clone(),
                            staged: None,
                        },
                    });
                }
            }
            Mode::Stage { .. } => {
                let repo = repo.ok_or_else(|| anyhow!("repository required"))?;
                let head = repo
                    .resolve("HEAD")
                    .map(Source::Commit)
                    .unwrap_or(Source::Empty);
                for change in repo.dirty()? {
                    let display = pathdiff::diff_paths(
                        repo.root.join(&change.path),
                        std::env::current_dir()?,
                    )
                    .unwrap_or_else(|| change.path.clone());
                    let label = clean(&display.to_string_lossy());
                    let staged = change.staged.then(|| Comparison {
                        left: head.clone(),
                        right: Source::Index,
                    });
                    entries.push(Entry {
                        label: label.clone(),
                        search: label,
                        item: Item::Change(change.clone()),
                        preview: Preview::Diff {
                            path: change.path,
                            comparison: Comparison {
                                left: Source::Index,
                                right: Source::Worktree,
                            },
                            staged,
                        },
                    });
                }
            }
            Mode::Branches {
                branches,
                view,
                all,
                ..
            } => {
                let order = match view {
                    BranchView::Tree => branch_tree(branches, None),
                    BranchView::Graph => repo
                        .ok_or_else(|| anyhow!("repository required"))?
                        .git_graph_rows(branches)?,
                    _ => {
                        let mut order: Vec<_> = (0..branches.len()).collect();
                        if *view != BranchView::List {
                            let mut visited = HashSet::new();
                            let mut sorted = Vec::new();
                            fn visit(
                                i: usize,
                                branches: &[Branch],
                                seen: &mut HashSet<usize>,
                                out: &mut Vec<usize>,
                            ) {
                                if seen.insert(i) {
                                    for parent in &branches[i].parents {
                                        visit(*parent, branches, seen, out);
                                    }
                                    out.push(i);
                                }
                            }
                            for i in order {
                                visit(i, branches, &mut visited, &mut sorted);
                            }
                            order = sorted;
                            if matches!(view, BranchView::Handmade | BranchView::Graph) {
                                order.reverse();
                            }
                        }
                        let mut lanes = Vec::new();
                        order
                            .into_iter()
                            .map(|i| {
                                let branch = &branches[i];
                                let parents = branch
                                    .parents
                                    .iter()
                                    .map(|&j| branches[j].name.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                let label = format!(
                                    "{}{}",
                                    if branch.current { "* " } else { "" },
                                    branch.name
                                );
                                let label = if *view == BranchView::Handmade {
                                    let lane = if let Some(lane) =
                                        lanes.iter().position(|&idx| idx == i)
                                    {
                                        lane
                                    } else {
                                        lanes.push(i);
                                        lanes.len() - 1
                                    };
                                    let prefix = (0..lanes.len())
                                        .map(|index| {
                                            if index == lane {
                                                if branch.parents.len() > 1 {
                                                    "●┬"
                                                } else {
                                                    "● "
                                                }
                                            } else {
                                                "│ "
                                            }
                                        })
                                        .collect::<String>();
                                    let new_parents = branch
                                        .parents
                                        .iter()
                                        .filter(|parent| !lanes.contains(parent))
                                        .copied()
                                        .collect::<Vec<_>>();
                                    lanes.splice(lane..=lane, new_parents);
                                    format!("{prefix} {label}")
                                } else {
                                    label
                                };
                                (
                                    i,
                                    if matches!(view, BranchView::List | BranchView::Handmade)
                                        || parents.is_empty()
                                    {
                                        label
                                    } else {
                                        format!("{label} ← {parents}")
                                    },
                                )
                            })
                            .collect()
                    }
                };
                for (i, label) in order {
                    let branch = &branches[i];
                    let preview = if matches!(view, BranchView::Tree | BranchView::Full) {
                        let comparisons = branch
                            .parents
                            .iter()
                            .take(if *view == BranchView::Tree {
                                1
                            } else {
                                usize::MAX
                            })
                            .map(|&p| {
                                let parent = &branches[p];
                                (
                                    format!("{}..{}", parent.name, branch.name),
                                    Comparison {
                                        left: Source::Commit(parent.oid),
                                        right: Source::Commit(branch.oid),
                                    },
                                )
                            })
                            .collect::<Vec<_>>();
                        if comparisons.is_empty() {
                            Preview::Text(format!("no parent branch found for {}", branch.name))
                        } else {
                            Preview::Branch { comparisons }
                        }
                    } else {
                        let mut ancestry = Vec::new();
                        let mut pending = vec![i];
                        let mut seen = HashSet::new();
                        while let Some(index) = pending.pop() {
                            if !seen.insert(index) {
                                continue;
                            }
                            ancestry.push(format!("● {}", branches[index].name));
                            if *all || branches[index].name != "main" {
                                pending.extend(branches[index].parents.iter().rev());
                            }
                        }
                        Preview::Text(ancestry.join("\n"))
                    };
                    entries.push(Entry {
                        label,
                        search: branch.name.clone(),
                        item: Item::Branch(i),
                        preview,
                    });
                }
            }
            Mode::Explorer {
                current,
                source,
                recursive,
                sort,
                ..
            } => {
                let mut files = Vec::new();
                match source {
                    Source::Worktree => walk_fs(current, *recursive, &mut files)?,
                    _ => {
                        let repo = repo.ok_or_else(|| anyhow!("repository required"))?;
                        let tree = repo.tree(source)?.unwrap();
                        let relative = current.strip_prefix(&repo.root)?;
                        let tree = if relative.as_os_str().is_empty() {
                            tree
                        } else {
                            tree.get_path(relative)?
                                .to_object(&repo.git)?
                                .peel_to_tree()?
                        };
                        walk_tree(&repo.git, &tree, current, *recursive, &mut files)?;
                    }
                }
                files.sort_by_key(|(path, _)| path.to_string_lossy().to_lowercase());
                if *sort != 0 && *source == Source::Worktree {
                    files.sort_by_key(|(path, _)| {
                        std::cmp::Reverse(std::fs::symlink_metadata(path).ok().and_then(|meta| {
                            if *sort == 1 {
                                meta.modified().ok()
                            } else {
                                meta.created().ok()
                            }
                        }))
                    });
                }
                if *sort != 0 {
                    if let Source::Commit(oid) = source {
                        let repo = repo.ok_or_else(|| anyhow!("repository required"))?;
                        let paths = files
                            .iter()
                            .map(|(path, _)| path.clone())
                            .collect::<Vec<_>>();
                        let dates = repo.file_dates(*oid, &paths)?;
                        let mut dated = files.into_iter().zip(dates).collect::<Vec<_>>();
                        dated.sort_by_key(|(_, date)| {
                            std::cmp::Reverse(if *sort == 1 {
                                date.modified
                            } else {
                                date.added
                            })
                        });
                        files = dated.into_iter().map(|(file, _)| file).collect();
                    }
                }
                for (path, directory) in files {
                    let search = clean(&path.strip_prefix(current)?.to_string_lossy());
                    entries.push(Entry {
                        label: format!("{search}{}", if directory { "/" } else { "" }),
                        search,
                        item: Item::File(path.clone(), directory),
                        preview: Preview::File {
                            path,
                            source: source.clone(),
                            directory,
                        },
                    });
                }
            }
            Mode::History { path, .. } => {
                let repo = repo.ok_or_else(|| anyhow!("repository required"))?;
                let mut walk = repo.git.revwalk()?;
                walk.push_head()?;
                walk.set_sorting(git2::Sort::TIME | git2::Sort::TOPOLOGICAL)?;
                let mut signatures = HashMap::new();
                for oid in walk {
                    let oid = oid?;
                    let commit = repo.git.find_commit(oid)?;
                    if commit.parent_count() > 1 {
                        continue;
                    }
                    let left = commit
                        .parent_id(0)
                        .map(Source::Commit)
                        .unwrap_or(Source::Empty);
                    let comparison = Comparison {
                        left,
                        right: Source::Commit(oid),
                    };
                    let mut signature = |id| -> Result<_> {
                        if let std::collections::hash_map::Entry::Vacant(entry) =
                            signatures.entry(id)
                        {
                            entry.insert(repo.path_signature(id, path)?);
                        }
                        Ok(signatures[&id])
                    };
                    let current = signature(oid)?;
                    let previous = match comparison.left {
                        Source::Commit(parent) => signature(parent)?,
                        _ => None,
                    };
                    if current == previous {
                        continue;
                    }
                    let date = chrono::DateTime::from_timestamp(commit.time().seconds(), 0)
                        .and_then(|time| {
                            chrono::FixedOffset::east_opt(commit.time().offset_minutes() * 60).map(
                                |zone| time.with_timezone(&zone).format("%Y-%m-%d").to_string(),
                            )
                        })
                        .unwrap_or_default();
                    let label = format!(
                        "{} {} {} {}",
                        &oid.to_string()[..12],
                        date,
                        commit.author().name().unwrap_or(""),
                        commit.summary().unwrap_or("")
                    );
                    entries.push(Entry {
                        search: label.clone(),
                        label,
                        item: Item::Commit(oid),
                        preview: Preview::Diff {
                            path: path.clone(),
                            comparison,
                            staged: None,
                        },
                    });
                }
            }
            Mode::Pager { .. } => return Ok(()),
            Mode::Help => {
                entries.push(Entry {
                    label: "Ctrl-R  picker layout".into(),
                    search: "Ctrl-R picker layout top left".into(),
                    item: Item::Help,
                    preview: Preview::Text("Switch the picker and preview between stacked and left/right layouts. Ctrl-S selects the default for the new diff mode.".into()),
                });
                for text in include_str!("../../bin/helpers/gscode_shortcuts.tsv")
                    .lines()
                    .filter(|line| !line.starts_with('#'))
                {
                    let text = text
                        .replace("@open_stay@", "Alt-Enter / Ctrl-Enter")
                        .replace("@diff_sides@", "selected versions")
                        .replace("@search_target@", "filename / content");
                    let fields: Vec<_> = text.split('\t').collect();
                    if fields.len() >= 5 {
                        entries.push(Entry {
                            label: format!("{}  {}", fields[1], fields[3]),
                            search: format!("{} {}", fields[1], fields[3]),
                            item: Item::Help,
                            preview: Preview::Text(fields[4].into()),
                        });
                    }
                }
            }
        }
        self.content_cache.clear();
        self.entries = entries;
        self.refilter(repo);
        Ok(())
    }
    pub fn refilter(&mut self, repo: Option<&Repo>) {
        use fuzzy_matcher::skim::SkimMatcherV2;
        let matcher = SkimMatcherV2::default();
        let content_cache = &mut self.content_cache;
        self.matches = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| {
                let mut query = self.query.as_str();
                if let Mode::Changes {
                    filter,
                    content_mode,
                    content_query,
                    filename_query,
                    ..
                } = &self.mode
                {
                    if let Item::Change(Change { path, status, .. }) = &entry.item {
                        if *filter != 0 && *status != [' ', 'A', 'D', 'M'][*filter] {
                            return None;
                        }
                        let content = if *content_mode { query } else { content_query };
                        if *content_mode {
                            query = filename_query;
                        }
                        if !content.is_empty() {
                            let root = &repo?.root;
                            let data = content_cache.entry(path.clone()).or_insert_with(|| {
                                std::fs::read(root.join(path))
                                    .ok()
                                    .map(|bytes| String::from_utf8_lossy(&bytes).to_lowercase())
                            });
                            if !data.as_ref()?.contains(&content.to_lowercase()) {
                                return None;
                            }
                        }
                    }
                }
                if matches_query(&matcher, &entry.search, query) {
                    Some(i)
                } else {
                    None
                }
            })
            .collect();
        self.cursor = self.cursor.min(self.matches.len().saturating_sub(1));
        self.scroll = 0;
    }

    pub fn header(&self) -> &'static str {
        match self.mode {
            Mode::Changes {..} => "enter: code · alt-enter: open+stay · ctrl-d: code --diff · ctrl-y: browse folder · ctrl-p: current file · ctrl-s: side-by-side · ctrl-t: filter · ctrl-w: search · ctrl-x: copy · ctrl-o/h: pager · ctrl-j/k: resize · ctrl-r: layout · ctrl-l: shortcuts",
            Mode::Branches {..} => "enter: select branch · ctrl-enter: switch+stay · ctrl-g/f/h/y: views · ctrl-w: MR · ctrl-b: copy branch · ctrl-x: copy range",
            Mode::Explorer {..} => "enter: open · esc: up · ctrl-x: copy · ctrl-t: recurse · ctrl-s: sort",
            Mode::History {..} => "enter: open · alt-enter: open+stay · ctrl-d: code --diff · ctrl-s: side-by-side",
            Mode::Stage {..} => "tab: toggle · ctrl-a: select all · enter/alt-enter: apply · ctrl-c: cancel",
            Mode::Help => "ctrl-l / esc: back",
            Mode::Pager { .. } => "j/k: scroll · space/b: page · n/N: hunk · g/G: ends · q: back",
        }
    }
}

fn walk_fs(dir: &Path, recursive: bool, out: &mut Vec<(PathBuf, bool)>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name() == ".git" {
            continue;
        }
        let directory = entry.file_type()?.is_dir();
        out.push((entry.path(), directory));
        if recursive && directory {
            let _ = walk_fs(&entry.path(), true, out);
        }
    }
    Ok(())
}
fn walk_tree(
    git: &git2::Repository,
    tree: &git2::Tree<'_>,
    dir: &Path,
    recursive: bool,
    out: &mut Vec<(PathBuf, bool)>,
) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    for entry in tree.iter() {
        let path = dir.join(std::ffi::OsStr::from_bytes(entry.name_bytes()));
        let directory = entry.kind() == Some(git2::ObjectType::Tree);
        if directory || entry.kind() == Some(git2::ObjectType::Blob) {
            out.push((path.clone(), directory));
            if recursive && directory {
                walk_tree(git, &git.find_tree(entry.id())?, &path, true, out)?;
            }
        }
    }
    Ok(())
}

pub fn change_screen(
    comparison: Comparison,
    editor_left: Source,
    committed_editor: bool,
    title: String,
    query: String,
    side: bool,
) -> Screen {
    Screen::new(
        Mode::Changes {
            comparison,
            editor_left,
            committed_editor,
            filter: 0,
            content_mode: false,
            content_query: String::new(),
            filename_query: String::new(),
            file_preview: false,
        },
        title,
        query,
        side,
    )
}

pub fn explorer(root: PathBuf, current: PathBuf, source: Source) -> Screen {
    Screen::new(
        Mode::Explorer {
            root,
            current,
            source,
            recursive: false,
            sort: 0,
        },
        "Files".into(),
        String::new(),
        false,
    )
}

fn matches_query(matcher: &fuzzy_matcher::skim::SkimMatcherV2, text: &str, query: &str) -> bool {
    use fuzzy_matcher::FuzzyMatcher;
    let mut groups = Vec::<Vec<&str>>::new();
    let mut alternative = false;
    for term in query.split_whitespace() {
        if term == "|" {
            alternative = true;
        } else if alternative && !groups.is_empty() {
            groups.last_mut().unwrap().push(term);
            alternative = false;
        } else {
            groups.push(vec![term]);
            alternative = false;
        }
    }
    groups.iter().all(|group| {
        group.iter().any(|term| {
            let (negative, term) = term
                .strip_prefix('!')
                .map_or((false, *term), |rest| (true, rest));
            let exact = term.starts_with('\'');
            let term = term.strip_prefix('\'').unwrap_or(term);
            let prefix = term.starts_with('^');
            let term = term.strip_prefix('^').unwrap_or(term);
            let suffix = term.ends_with('$');
            let term = term.strip_suffix('$').unwrap_or(term);
            let matched = if exact || prefix || suffix || negative {
                let (text, term) = if term.chars().any(char::is_uppercase) {
                    (text.to_owned(), term.to_owned())
                } else {
                    (text.to_lowercase(), term.to_lowercase())
                };
                match (prefix, suffix) {
                    (true, true) => text == term,
                    (true, false) => text.starts_with(&term),
                    (false, true) => text.ends_with(&term),
                    (false, false) => text.contains(&term),
                }
            } else {
                matcher.fuzzy_match(text, term).is_some()
            };
            matched != negative
        })
    })
}
