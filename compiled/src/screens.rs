use crate::repo::Oid;
use crate::{
    fuzzy::Engine,
    preview::{clean, Preview},
    pull_request::{CommentThread, PullRequest},
    repo::{branch_tree, forest_tree, Branch, Change, Comparison, Repo, Source, Worktree},
};
use anyhow::{anyhow, Result};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub enum Item {
    Change(Change),
    Branch(usize),
    DirtyWorktree,
    File(PathBuf, bool),
    Commit(Oid),
    Worktree(usize),
    PullRequest(usize),
    CommentFile(usize),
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

#[derive(Clone)]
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
        diff_style: Option<bool>,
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
        path: Option<PathBuf>,
        tip: Option<Oid>,
        checkout: bool,
    },
    Stage {
        original: HashSet<PathBuf>,
        selected: HashSet<PathBuf>,
    },
    Detach {
        worktrees: Vec<Worktree>,
        selected: HashSet<PathBuf>,
    },
    PullRequests {
        requests: Vec<PullRequest>,
        view: BranchView,
    },
    Comments {
        request: PullRequest,
        threads: Vec<CommentThread>,
    },
    Help,
    Pager,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Auto,
    Top,
    Left,
}

/// Named data sources that must be resolved again on refresh.
#[derive(Clone)]
pub enum ReloadSource {
    Comparison(String),
    GraphParent,
    Reference(String),
}

#[derive(Clone)]
pub struct Screen {
    pub mode: Mode,
    pub title: String,
    pub query: String,
    pub entries: Vec<Entry>,
    pub matches: Vec<usize>,
    pub cursor: usize,
    pub scroll: usize,
    pub stacked: bool,
    pub invert_diff: bool,
    pub selector: u16,
    pub trail: String,
    pub hide_breadcrumbs: bool,
    pub hide_legend: bool,
    pub start_help: bool,
    pub reload_source: Option<ReloadSource>,
    pub placement: Placement,
    content_cache: HashMap<PathBuf, Option<String>>,
}

impl Screen {
    pub fn new(mode: Mode, title: String, query: String, stacked: bool) -> Self {
        Self {
            mode,
            title,
            query,
            stacked,
            invert_diff: false,
            entries: vec![],
            matches: vec![],
            cursor: 0,
            scroll: 0,
            selector: 45,
            trail: String::new(),
            hide_breadcrumbs: false,
            hide_legend: false,
            start_help: false,
            reload_source: None,
            placement: Placement::Auto,
            content_cache: HashMap::new(),
        }
    }

    pub fn terminal_width() -> u16 {
        crossterm::terminal::size()
            .map(|(width, _)| width)
            .unwrap_or(120)
    }

    pub fn placement(&self, width: u16) -> Placement {
        match self.placement {
            Placement::Auto if self.stacked || width < 90 => Placement::Top,
            Placement::Auto => Placement::Left,
            placement => placement,
        }
    }

    pub fn picker_stacked(&self, width: u16) -> bool {
        matches!(self.placement(width), Placement::Top)
    }

    /// Side-by-side diffs default to the stacked picker layout. `invert_diff`
    /// flips that pairing so an independent diff-style toggle survives Ctrl-S.
    pub fn diff_side_by_side(&self, width: u16) -> bool {
        if matches!(self.mode, Mode::Pager) {
            return true;
        }
        self.picker_stacked(width) != self.invert_diff
    }

    pub fn shows_diff(&self) -> bool {
        matches!(
            self.mode,
            Mode::Changes {
                file_preview: false,
                ..
            } | Mode::History { .. }
                | Mode::Comments { .. }
        )
    }

    pub fn layout_modified(&self) -> bool {
        self.stacked || self.invert_diff || self.placement != Placement::Auto
    }

    pub fn restore_default_layout(&mut self) {
        self.stacked = false;
        self.invert_diff = false;
        self.placement = Placement::Auto;
    }

    pub fn copy_layout_from(&mut self, other: &Screen) {
        self.stacked = other.stacked;
        self.invert_diff = other.invert_diff;
        self.placement = other.placement;
    }

    pub fn toggle_picker_layout(&mut self) {
        self.toggle_picker_layout_at(Self::terminal_width());
    }

    pub fn toggle_picker_layout_at(&mut self, width: u16) {
        if self.picker_stacked(width) {
            self.stacked = false;
            self.placement = if width < 90 {
                Placement::Left
            } else {
                Placement::Auto
            };
        } else {
            self.stacked = true;
            self.placement = Placement::Auto;
        }
    }

    pub fn toggle_diff_style(&mut self) {
        self.invert_diff = !self.invert_diff;
    }

    pub fn apply_diff_style(&mut self, side_by_side: bool, width: u16) {
        self.invert_diff = side_by_side != self.picker_stacked(width);
    }

    pub fn current(&self) -> Option<&Entry> {
        self.matches
            .get(self.cursor)
            .and_then(|&index| self.entries.get(index))
    }

    pub fn focus_file(&mut self, path: &Path) {
        if let Some(index) = self.matches.iter().position(
            |&i| matches!(&self.entries[i].item, Item::File(entry, false) if entry == path),
        ) {
            self.cursor = index;
        }
    }

    pub fn reload(&mut self, repo: Option<&Repo>) -> Result<()> {
        let selection = self.current().map(|entry| entry.search.clone());
        if let Mode::Branches { branches, .. } = &mut self.mode {
            *branches = repo
                .ok_or_else(|| anyhow!("repository required"))?
                .branches()?;
        }
        if let Mode::Detach { worktrees, .. } = &mut self.mode {
            *worktrees = repo
                .ok_or_else(|| anyhow!("repository required"))?
                .worktrees()?;
        }
        if let Mode::PullRequests { requests, .. } = &mut self.mode {
            *requests =
                crate::pull_request::list(repo.ok_or_else(|| anyhow!("repository required"))?)?;
        }
        if let Mode::Changes {
            comparison,
            editor_left,
            ..
        } = &mut self.mode
        {
            if let Some(repo) = repo {
                let spec = match &self.reload_source {
                    Some(ReloadSource::Comparison(spec)) => Some(spec.clone()),
                    Some(ReloadSource::GraphParent) => {
                        Some(format!("{}..HEAD", repo.current_parent()?.name))
                    }
                    _ => None,
                };
                if let Some(spec) = spec {
                    *comparison = repo.compare(&spec)?;
                    *editor_left = comparison.left.clone();
                    if matches!(self.reload_source, Some(ReloadSource::GraphParent)) {
                        self.title = spec;
                    }
                } else {
                    *editor_left = repo
                        .resolve("HEAD")
                        .map(Source::Commit)
                        .unwrap_or(Source::Empty);
                }
            }
        }
        if let (Mode::Explorer { source, .. }, Some(ReloadSource::Reference(reference))) =
            (&mut self.mode, &self.reload_source)
        {
            *source = Source::Commit(
                repo.ok_or_else(|| anyhow!("repository required"))?
                    .resolve(reference)?,
            );
        }
        self.refresh(repo)?;
        if let Mode::Stage { original, selected } = &mut self.mode {
            let added = selected
                .difference(original)
                .cloned()
                .collect::<HashSet<_>>();
            let removed = original
                .difference(selected)
                .cloned()
                .collect::<HashSet<_>>();
            *original = self
                .entries
                .iter()
                .filter_map(|entry| match &entry.item {
                    Item::Change(change) if change.staged => Some(change.path.clone()),
                    _ => None,
                })
                .collect();
            *selected = original.difference(&removed).cloned().collect();
            selected.extend(self.entries.iter().filter_map(|entry| match &entry.item {
                Item::Change(change) if added.contains(&change.path) => Some(change.path.clone()),
                _ => None,
            }));
        }
        if let Mode::Detach {
            selected,
            worktrees,
        } = &mut self.mode
        {
            selected.retain(|path| worktrees.iter().any(|worktree| worktree.path == *path));
        }

        if let Some(selected) = selection {
            if let Some(index) = self
                .matches
                .iter()
                .position(|&i| self.entries[i].search == selected)
            {
                self.cursor = index;
            }
        }
        Ok(())
    }

    pub fn help(&self) -> Self {
        let mut help = Self::new(Mode::Help, "Shortcuts".into(), String::new(), false);
        let mut add = |key: &str, label: &str, description: String| {
            help.entries.push(Entry {
                label: format!("{key}  {label}"),
                search: format!("{key} {label} {description}"),
                item: Item::Help,
                preview: Preview::Text(description),
            });
        };
        if let Some(link) = self.link() {
            add(&link.key(), link.label(), link.label().into());
        }
        for shortcut in crate::shortcuts::GLOBAL {
            add(
                &format!("Ctrl-{}", shortcut.key.to_ascii_uppercase()),
                shortcut.label,
                match shortcut.flag {
                    Some(flag) => format!("{}\nCLI: {flag}", shortcut.description),
                    None => shortcut.description.into(),
                },
            );
        }
        if !matches!(self.mode, Mode::Changes { .. }) {
            for shortcut in self.local_header().split(" · ") {
                if let Some((key, label)) = shortcut.split_once(": ") {
                    if key == "ctrl-w" && matches!(self.mode, Mode::Branches { .. }) {
                        add(key, label, crate::pull_request::HELP.into());
                    } else {
                        add(key, label, label.to_owned());
                    }
                }
            }
        }
        if matches!(self.mode, Mode::Changes { .. }) {
            for line in include_str!("../../bin/helpers/gscode_shortcuts.tsv")
                .lines()
                .filter(|line| !line.starts_with('#'))
            {
                let fields: Vec<_> = line.split('\t').collect();
                if fields.len() >= 5
                    && !matches!(
                        fields[1],
                        "Ctrl-S" | "Ctrl-X" | "Ctrl-H" | "Ctrl-F" | "Ctrl-N"
                    )
                    && !fields[1].starts_with("Ctrl-J")
                    && !fields[1].starts_with("Ctrl-L")
                {
                    add(
                        &fields[1].replace("@open_stay@", "Alt-Enter / Ctrl-Enter"),
                        fields[3],
                        fields[4].replace("last / first", "first / last"),
                    );
                }
            }
        }
        help.refilter(None);
        help
    }

    pub fn refresh(&mut self, repo: Option<&Repo>) -> Result<()> {
        let mut entries = Vec::new();
        match &self.mode {
            Mode::Changes { comparison, .. } => {
                let repo = repo.ok_or_else(|| anyhow!("repository required"))?;
                let mut changes = repo.changes_with_stats(comparison, true)?;
                changes.sort_by_key(|change| {
                    std::cmp::Reverse(change.stats.map_or(0, |(a, d)| a + d))
                });
                for change in changes {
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
                browse,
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
                                let label = format!("{}{}", branch.marker(), branch.name);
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
                if *browse {
                    let comparison = Comparison {
                        left: Source::Index,
                        right: Source::Worktree,
                    };
                    let repo = repo.ok_or_else(|| anyhow!("repository required"))?;
                    if !repo.changes(&comparison)?.is_empty() {
                        entries.insert(
                            0,
                            Entry {
                                label: "dirty worktree".into(),
                                search: "dirty worktree".into(),
                                item: Item::DirtyWorktree,
                                preview: Preview::Branch {
                                    comparisons: vec![("Working tree".into(), comparison)],
                                },
                            },
                        );
                    }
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
                        let relative = current.strip_prefix(&repo.root)?;
                        files = repo
                            .tree_entries(source, relative, *recursive)?
                            .into_iter()
                            .map(|(path, dir)| (current.join(path), dir))
                            .collect();
                    }
                }
                files.sort_by_key(|(path, _)| path.to_string_lossy().to_lowercase());
                if *sort != 0 && *source == Source::Worktree {
                    files.sort_by_cached_key(|(path, _)| {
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
            Mode::History { path, tip, .. } => {
                let repo = repo.ok_or_else(|| anyhow!("repository required"))?;
                let walk = repo
                    .git
                    .rev_walk([match tip {
                        Some(id) => *id,
                        None => repo.resolve("HEAD")?,
                    }])
                    .sorting(gix::revision::walk::Sorting::DateOrder)
                    .all()?;
                let mut signatures = HashMap::new();
                for info in walk {
                    let info = info?;
                    let oid = info.id;
                    if path.is_some() && info.parent_ids.len() > 1 {
                        continue;
                    }
                    let left = info
                        .parent_ids
                        .first()
                        .copied()
                        .map(Source::Commit)
                        .unwrap_or(Source::Empty);
                    let comparison = Comparison {
                        left,
                        right: Source::Commit(oid),
                    };
                    if let Some(path) = path {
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
                    }
                    let commit = repo.git.find_commit(oid)?;
                    let date = commit
                        .time()?
                        .format_or_unix(gix::date::time::format::SHORT);
                    let summary = clean(&commit.message()?.summary().to_string());
                    let label = format!(
                        "{} {} {} {}",
                        &oid.to_string()[..12],
                        date,
                        commit.author()?.name,
                        summary
                    );
                    entries.push(Entry {
                        search: label.clone(),
                        label,
                        item: Item::Commit(oid),
                        preview: match path {
                            Some(path) => Preview::Diff {
                                path: path.clone(),
                                comparison,
                                staged: None,
                            },
                            None => Preview::Branch {
                                comparisons: vec![(summary, comparison)],
                            },
                        },
                    });
                }
            }
            Mode::Detach { worktrees, .. } => {
                for (i, worktree) in worktrees.iter().enumerate() {
                    let state = if worktree.detached {
                        "detached"
                    } else {
                        "branch"
                    };
                    let name = worktree.branch.clone().unwrap_or_else(|| "HEAD".into());
                    let marker = if worktree.current { "* " } else { "" };
                    let label = format!("{marker}{state}  {name}  {}", worktree.path.display());
                    entries.push(Entry {
                        search: format!("{state} {name} {}", worktree.path.display()),
                        label,
                        item: Item::Worktree(i),
                        preview: Preview::Text(format!(
                            "{}\n{}\n{}",
                            worktree.path.display(),
                            if worktree.detached {
                                "already detached"
                            } else {
                                "branch checked out"
                            },
                            name
                        )),
                    });
                }
            }
            Mode::PullRequests { requests, view } => {
                let parent_of = |i: usize| {
                    let target = &requests[i].target_branch;
                    requests
                        .iter()
                        .position(|other| other.source_branch == *target)
                };
                let order = if matches!(view, BranchView::Tree | BranchView::Full) {
                    forest_tree(requests.len(), parent_of, |i| requests[i].label(), None)
                } else {
                    (0..requests.len())
                        .map(|i| (i, requests[i].label()))
                        .collect()
                };
                for (i, label) in order {
                    let request = &requests[i];
                    entries.push(Entry {
                        search: format!(
                            "{} {} {} {}",
                            request.number,
                            request.title,
                            request.source_branch,
                            request.target_branch
                        ),
                        label,
                        item: Item::PullRequest(i),
                        preview: Preview::Text(request.summary()),
                    });
                }
            }
            Mode::Comments { threads, request } => {
                for (i, thread) in threads.iter().enumerate() {
                    entries.push(Entry {
                        label: thread.label(),
                        search: thread.search(),
                        item: Item::CommentFile(i),
                        preview: Preview::Text(thread.render(request)),
                    });
                }
            }
            Mode::Pager => return Ok(()),
            Mode::Help => return Ok(()),
        }
        self.content_cache.clear();
        self.entries = entries;
        self.refilter(repo);
        Ok(())
    }
    pub fn match_query(&self) -> &str {
        match &self.mode {
            Mode::Changes {
                content_mode: true,
                filename_query,
                ..
            } => filename_query,
            _ => &self.query,
        }
    }

    pub fn refilter(&mut self, repo: Option<&Repo>) {
        let mut engine = Engine::default();
        let content_cache = &mut self.content_cache;
        let rank = matches!(self.mode, Mode::Changes { .. } | Mode::History { .. });
        let mut scored = self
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
                engine.score(&entry.search, query).map(|score| (i, score))
            })
            .collect::<Vec<_>>();
        if rank && !self.match_query().is_empty() {
            scored.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        }
        self.matches = scored.into_iter().map(|(i, _)| i).collect();
        self.cursor = self.cursor.min(self.matches.len().saturating_sub(1));
        self.scroll = 0;
    }

    pub fn link(&self) -> Option<Link> {
        match self.mode {
            Mode::Changes { .. } => Some(Link::File),
            Mode::History { path: Some(_), .. } => Some(Link::Commit),
            Mode::History { path: None, .. } => Some(Link::EnterCommit),
            _ => None,
        }
    }
    pub fn header(&self) -> String {
        let global = crate::shortcuts::GLOBAL
            .iter()
            .map(|s| {
                let label = match (s.command, &self.mode) {
                    (
                        crate::shortcuts::Command::Copy,
                        Mode::Branches { .. } | Mode::PullRequests { .. },
                    ) => "copy branch",
                    _ => s.label,
                };
                format!("ctrl-{}: {label}", s.key)
            })
            .collect::<Vec<_>>()
            .join(" · ");
        let link = self
            .link()
            .map(|l| format!("{}: {} · ", l.key(), l.label()))
            .unwrap_or_default();
        format!("{link}{} · {global}", self.local_header())
    }

    fn local_header(&self) -> &'static str {
        match self.mode {
            Mode::Changes {..} => "enter: code · alt-enter: open+stay · ctrl-d: code --diff · ctrl-y: browse folder · ctrl-p: current file · ctrl-t: filter · ctrl-w: search · ctrl-o: pager · ctrl-r: inline/two-panel diff",
            Mode::Branches { browse: true, .. } => "enter: changes · dirty worktree: local diff · alt/ctrl-enter: switch+stay · ctrl-g/f/h/y: views · ctrl-r: placement · ctrl-w: PR · ctrl-b: copy range",
            Mode::Branches {..} => "enter: select branch · alt/ctrl-enter: switch+stay · ctrl-g/f/h/y: views · ctrl-r: placement · ctrl-w: PR · ctrl-b: copy range",
            Mode::Explorer {..} => "enter: open · esc: up · ctrl-t: recurse · ctrl-r: sort",
            Mode::History {path:None,..} => "type: filter",
            Mode::History {..} => "enter: open · alt-enter: open+stay · ctrl-d: code --diff · ctrl-r: inline/two-panel diff",
            Mode::Stage {..} => "tab: toggle · ctrl-a: select all · enter/alt-enter: apply · ctrl-c: cancel",
            Mode::Detach {..} => "tab: toggle · ctrl-a: select all · enter: detach · ctrl-c: cancel",
            Mode::PullRequests {..} => "enter: changes · ctrl-w: web · ctrl-o: checkout · ctrl-d: comments · ctrl-g: tree · ctrl-r: placement",
            Mode::Comments {..} => "enter: file diff · ctrl-d: code --diff · ctrl-p: current file · ctrl-r: inline/two-panel diff",
            Mode::Help => "ctrl-l / esc: back",
            Mode::Pager => "j/k: scroll · space/b: page · n/N: hunk · g/G: ends · q: back",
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
#[derive(Clone, Copy)]
pub enum Link {
    File,
    Commit,
    EnterCommit,
}
impl Link {
    fn control(self) -> Option<char> {
        match self {
            Self::File => Some('f'),
            Self::Commit => Some('g'),
            Self::EnterCommit => None,
        }
    }
    pub fn accepts(self, key: crossterm::event::KeyEvent) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};
        match self.control() {
            Some(c) => key.code == KeyCode::Char(c) && key.modifiers == KeyModifiers::CONTROL,
            None => key.code == KeyCode::Enter && key.modifiers.is_empty(),
        }
    }
    fn key(self) -> String {
        self.control()
            .map(|c| format!("ctrl-{c}"))
            .unwrap_or("enter".into())
    }
    fn label(self) -> &'static str {
        match self {
            Self::File => "file history",
            Self::Commit | Self::EnterCommit => "commit changes",
        }
    }
}
pub fn change_screen(
    comparison: Comparison,
    editor_left: Source,
    committed_editor: bool,
    title: String,
    query: String,
    stacked: bool,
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
        stacked,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn changes() -> Screen {
        Screen::new(
            Mode::Changes {
                comparison: Comparison {
                    left: Source::Index,
                    right: Source::Worktree,
                },
                editor_left: Source::Empty,
                committed_editor: false,
                filter: 0,
                content_mode: false,
                content_query: String::new(),
                filename_query: String::new(),
                file_preview: false,
            },
            "Working tree".into(),
            String::new(),
            false,
        )
    }

    #[test]
    fn navigation_keys_are_discoverable_and_do_not_shadow_global_commands() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let history = |path| {
            Screen::new(
                Mode::History {
                    path,
                    checkout: false,
                    tip: None,
                },
                String::new(),
                String::new(),
                false,
            )
        };
        for (screen, key, label) in [
            (
                changes(),
                KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL),
                "file history",
            ),
            (
                history(None),
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                "commit changes",
            ),
            (
                history(Some("example".into())),
                KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL),
                "commit changes",
            ),
        ] {
            let link = screen.link().unwrap();
            assert!(link.accepts(key));
            assert!(crate::shortcuts::keyboard(key).is_none());
            assert!(screen
                .header()
                .contains(&format!("{}: {label}", link.key())));
            let guide = screen.help();
            assert_eq!(
                guide
                    .entries
                    .iter()
                    .filter(|entry| entry.label == format!("{}  {label}", link.key()))
                    .count(),
                1
            );
            assert!(!guide
                .entries
                .iter()
                .any(|entry| entry.label.starts_with("Ctrl-H ")));
            assert!(guide
                .entries
                .iter()
                .any(|entry| entry.search.contains("--no-breadcrumbs")));
        }
    }

    #[test]
    fn diff_style_follows_picker_layout_unless_inverted() {
        let mut screen = changes();
        assert!(!screen.picker_stacked(120));
        assert!(!screen.diff_side_by_side(120));

        screen.toggle_picker_layout_at(120);
        assert!(screen.picker_stacked(120));
        assert!(screen.diff_side_by_side(120));

        screen.toggle_diff_style();
        assert!(screen.picker_stacked(120));
        assert!(!screen.diff_side_by_side(120));

        screen.toggle_picker_layout_at(120);
        assert!(!screen.picker_stacked(120));
        assert!(screen.diff_side_by_side(120));

        screen.toggle_picker_layout_at(120);
        assert!(screen.picker_stacked(120));
        assert!(!screen.diff_side_by_side(120));
    }

    #[test]
    fn narrow_auto_stack_defaults_to_side_by_side_diffs() {
        let screen = changes();
        assert!(screen.picker_stacked(80));
        assert!(screen.diff_side_by_side(80));
    }
}
