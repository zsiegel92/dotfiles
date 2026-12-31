use crate::{
    preview::{Anchor, LineLocation},
    repo::{Change, Comparison, Repo, Source},
    screens::{change_screen, explorer, BranchView, Item, Mode, ReloadSource, Screen},
};
use anyhow::{bail, Context, Result};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
fn snapshot(repo: &Repo, source: &Source, path: &Path) -> Result<PathBuf> {
    let live = repo.root.join(path);
    if *source == Source::Worktree || (repo.is_checked_out(source) && live.exists()) {
        return Ok(live);
    }
    let dir = tempfile::Builder::new()
        .prefix("fz-snapshot-")
        .tempdir()?
        .keep();
    let target = dir.join(path.file_name().context("file name missing")?);
    std::fs::write(&target, repo.blob(source, path)?.unwrap_or_default())?;
    Ok(target)
}

fn live_source(repo: &Repo, source: &Source) -> Source {
    if repo.is_checked_out(source) {
        Source::Worktree
    } else {
        source.clone()
    }
}
pub(crate) fn launch(program: &str, args: &[&OsStr]) -> Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
fn code(path: &Path, line: Option<usize>) -> Result<()> {
    crate::editor::open(path, line)
}
fn diff_editor(
    repo: &Repo,
    left: &Source,
    right: &Source,
    path: &Path,
    anchor: Option<Anchor<'_>>,
) -> Result<()> {
    let a = snapshot(repo, left, path)?;
    let b = snapshot(repo, right, path)?;
    let location = LineLocation {
        left: anchor.and_then(|anchor| anchor.line_for(Some(repo), left)),
        right: anchor.and_then(|anchor| anchor.line_for(Some(repo), right)),
    };
    crate::editor::open_diff(&a, &b, location)
}
pub fn copy(text: &OsStr) -> Result<()> {
    let text = text.to_string_lossy();
    if let Ok(path) = std::env::var("FZ_TEST_CLIPBOARD") {
        std::fs::write(path, text.as_bytes())?;
        return Ok(());
    }
    arboard::Clipboard::new()
        .context("clipboard unavailable")?
        .set_text(text.as_ref())
        .context("clipboard write failed")?;
    Ok(())
}

fn copy_current(screen: &Screen, repo: Option<&Repo>, cwd: &Path) -> Result<()> {
    let Some(entry) = screen.current() else {
        return Ok(());
    };
    let path = match (&entry.item, &screen.mode) {
        (Item::Branch(i), Mode::Branches { branches, .. }) => {
            return copy(branches[*i].name.as_ref())
        }
        (Item::PullRequest(i), Mode::PullRequests { requests, .. }) => {
            return copy(requests[*i].source_branch.as_ref())
        }
        (Item::Worktree(i), Mode::Detach { worktrees, .. }) => {
            return copy(worktrees[*i].path.as_os_str())
        }
        (Item::CommentFile(i), Mode::Comments { threads, .. }) => {
            return copy(threads[*i].path.as_ref())
        }
        (Item::Commit(oid), _) => return copy(oid.to_string().as_ref()),
        (Item::Change(change), _) => repo.context("repository required")?.root.join(&change.path),
        (Item::File(path, _), _) => path.clone(),
        (Item::Help, _) => return copy(entry.label.as_ref()),
        _ => return Ok(()),
    };
    copy(pathdiff::diff_paths(&path, cwd).unwrap_or(path).as_os_str())
}

pub enum Action {
    Stay,
    ToggleBreadcrumbs,
    SetLegend(bool),
    Pop,
    Push(Box<Screen>),
    Refresh,
}
pub fn handle(
    screen: &mut Screen,
    key: KeyEvent,
    repo: Option<&Repo>,
    cwd: &Path,
    anchor: Option<Anchor<'_>>,
) -> Result<Action> {
    let require = || repo.context("repository required");
    let ctrl = key.modifiers.contains(M::CONTROL);
    // Some terminals report Option/Alt as Super or Meta, especially for arrows.
    let alt = key.modifiers.intersects(M::ALT | M::SUPER | M::META);
    let shift = key.modifiers.contains(M::SHIFT);
    let ch = match key.code {
        K::Char(c) => c,
        _ => '\0',
    };
    if ctrl && ch == 'c' {
        return Ok(Action::Pop);
    }
    if let Some(command) = crate::shortcuts::keyboard(key) {
        use crate::shortcuts::Command;
        match command {
            Command::Breadcrumbs => return Ok(Action::ToggleBreadcrumbs),
            Command::Refresh => return Ok(Action::Refresh),
            Command::Shortcuts => {
                return Ok(if matches!(screen.mode, Mode::Help) {
                    Action::Pop
                } else {
                    Action::Push(Box::new(screen.help()))
                })
            }
            Command::CycleLegend => {
                return Ok(if matches!(screen.mode, Mode::Help) {
                    Action::SetLegend(false)
                } else if screen.hide_legend {
                    Action::SetLegend(true)
                } else {
                    Action::Push(Box::new(screen.help()))
                })
            }
            Command::Layout => screen.toggle_picker_layout(),
            Command::Copy => copy_current(screen, repo, cwd)?,
            Command::Shrink => screen.selector = screen.selector.saturating_sub(5).max(15),
            Command::Grow => screen.selector = (screen.selector + 5).min(75),
        }
        return Ok(Action::Stay);
    }
    if matches!(screen.mode, Mode::Pager) && (ch == 'q' || key.code == K::Esc) {
        return Ok(Action::Pop);
    }
    if matches!(screen.mode, Mode::Pager) {
        match key.code {
            K::Up | K::Char('k') => screen.scroll = screen.scroll.saturating_sub(1),
            K::Down | K::Char('j') => screen.scroll = screen.scroll.saturating_add(1),
            K::PageUp | K::Char('b') => screen.scroll = screen.scroll.saturating_sub(20),
            K::PageDown | K::Char(' ') => screen.scroll = screen.scroll.saturating_add(20),
            K::Char('g') => screen.scroll = 0,
            K::Char('G') => screen.scroll = usize::MAX,
            _ => {}
        }
        return Ok(Action::Stay);
    }
    if key.code == K::Esc {
        if let Mode::Explorer {
            root,
            current,
            source,
            ..
        } = &mut screen.mode
        {
            let can_leave_root = matches!(source, Source::Worktree)
                || repo.is_some_and(|repo| current != &repo.root);
            if (current != root || can_leave_root) && current.pop() {
                if !current.starts_with(&*root) {
                    *root = current.clone();
                }
                screen.query.clear();
                return Ok(Action::Refresh);
            }
        }
        if screen.layout_modified()
            && matches!(
                screen.mode,
                Mode::Changes { .. }
                    | Mode::History { .. }
                    | Mode::Branches { .. }
                    | Mode::PullRequests { .. }
                    | Mode::Comments { .. }
            )
        {
            screen.restore_default_layout();
            return Ok(Action::Stay);
        }
        return Ok(Action::Pop);
    }
    if key.code == K::Up
        || key.code == K::Down
        || matches!(key.code, K::PageUp | K::PageDown)
        || (alt && matches!(ch, 'u' | 'd'))
    {
        let up = matches!(key.code, K::Up | K::PageUp) || ch == 'u';
        if shift
            || matches!(key.code, K::PageUp | K::PageDown)
            || (alt
                && matches!(
                    screen.mode,
                    Mode::Branches { .. }
                        | Mode::History { .. }
                        | Mode::Stage { .. }
                        | Mode::Detach { .. }
                        | Mode::PullRequests { .. }
                        | Mode::Comments { .. }
                ))
            || (alt && matches!(ch, 'u' | 'd'))
        {
            let amount =
                if matches!(key.code, K::PageUp | K::PageDown) || alt && shift || ch != '\0' {
                    15
                } else {
                    1
                };
            screen.scroll = if up {
                screen.scroll.saturating_sub(amount)
            } else {
                screen.scroll.saturating_add(amount)
            };
        } else {
            screen.cursor = if alt {
                if up {
                    0
                } else {
                    screen.matches.len().saturating_sub(1)
                }
            } else if up {
                screen.cursor.saturating_sub(1)
            } else {
                (screen.cursor + 1).min(screen.matches.len().saturating_sub(1))
            };
            screen.scroll = 0;
        }
        return Ok(Action::Stay);
    }
    if ctrl
        && ch == 'r'
        && matches!(
            screen.mode,
            Mode::Branches { .. } | Mode::PullRequests { .. }
        )
    {
        screen.toggle_picker_layout();
        return Ok(Action::Stay);
    }
    if let Some(link) = screen.link().filter(|l| l.accepts(key)) {
        use crate::screens::Link;
        let Some(entry) = screen.current() else {
            return Ok(Action::Stay);
        };
        let repo = require()?;
        let mut child = match (link, &screen.mode, &entry.item) {
            (Link::File, Mode::Changes { comparison, .. }, Item::Change(change)) => {
                let tip = match comparison.right {
                    Source::Commit(id) => Some(id),
                    _ => None,
                };
                Screen::new(
                    Mode::History {
                        path: Some(change.path.clone()),
                        tip,
                        checkout: false,
                    },
                    change.path.display().to_string(),
                    String::new(),
                    false,
                )
            }
            (Link::Commit | Link::EnterCommit, _, Item::Commit(id)) => {
                let left = repo
                    .parent(*id)?
                    .map(Source::Commit)
                    .unwrap_or(Source::Empty);
                change_screen(
                    Comparison {
                        left: left.clone(),
                        right: Source::Commit(*id),
                    },
                    left,
                    true,
                    id.to_string()[..12].into(),
                    String::new(),
                    false,
                )
            }
            _ => bail!("Invalid navigation target"),
        };
        child.copy_layout_from(screen);
        child.refresh(Some(repo))?;
        return Ok(Action::Push(Box::new(child)));
    }
    let current_entry = screen.current().cloned();
    let item = current_entry.as_ref().map(|e| e.item.clone());
    match &mut screen.mode {
        Mode::Changes {
            comparison,
            editor_left,
            committed_editor,
            filter,
            content_mode,
            content_query,
            filename_query,
            file_preview,
        } => {
            if ctrl {
                match ch {
                    'r' => {
                        screen.toggle_diff_style();
                        return Ok(Action::Stay);
                    }
                    'p' => {
                        *file_preview = !*file_preview;
                        screen.scroll = 0;
                        return Ok(Action::Stay);
                    }
                    't' => {
                        *filter = (*filter + 1) % 4;
                        screen.refilter(repo);
                        return Ok(Action::Stay);
                    }
                    'w' => {
                        if *content_mode {
                            *content_query =
                                std::mem::replace(&mut screen.query, filename_query.clone());
                        } else {
                            *filename_query =
                                std::mem::replace(&mut screen.query, content_query.clone());
                        }
                        *content_mode = !*content_mode;
                        screen.refilter(repo);
                        return Ok(Action::Stay);
                    }
                    'o' => {
                        if let Some(entry) = current_entry.as_ref() {
                            let mut pager = Screen::new(
                                Mode::Pager,
                                "Diff · q to return".into(),
                                String::new(),
                                true,
                            );
                            pager.entries = vec![entry.clone()];
                            pager.matches = vec![0];
                            return Ok(Action::Push(Box::new(pager)));
                        }
                    }
                    _ => {}
                }
            }
            if let Some(Item::Change(Change { path, .. })) = item {
                let repo = require()?;
                if ctrl {
                    match ch {
                        'd' => {
                            if !*committed_editor
                                && *editor_left != Source::Empty
                                && repo.blob(editor_left, &path)?.is_none()
                                && !repo.tracked(&path)?
                            {
                                code(
                                    &repo.root.join(&path),
                                    anchor.and_then(|anchor| {
                                        anchor.line_for(Some(repo), &Source::Worktree)
                                    }),
                                )?;
                                return Ok(Action::Stay);
                            }
                            diff_editor(
                                repo,
                                editor_left,
                                if *committed_editor {
                                    &comparison.right
                                } else {
                                    &Source::Worktree
                                },
                                &path,
                                anchor,
                            )?;
                            return Ok(Action::Stay);
                        }
                        'y' => {
                            let file = repo.root.join(&path);
                            let dir = file
                                .parent()
                                .context("file has no parent directory")?
                                .to_owned();
                            let source = if *committed_editor {
                                live_source(repo, &comparison.right)
                            } else {
                                Source::Worktree
                            };
                            let mut next = explorer(repo.root.clone(), dir, source);
                            next.refresh(Some(repo))?;
                            next.focus_file(&file);
                            return Ok(Action::Push(Box::new(next)));
                        }
                        _ => {}
                    }
                }
                if key.code == K::Enter {
                    let source = if *committed_editor {
                        live_source(repo, &comparison.right)
                    } else {
                        Source::Worktree
                    };
                    let relative = path.clone();
                    code(
                        &snapshot(repo, &source, &relative)?,
                        anchor.and_then(|anchor| anchor.line_for(Some(repo), &source)),
                    )?;
                    return Ok(Action::Refresh);
                }
            }
        }
        Mode::Branches {
            branches,
            view,
            browse,
            diff_style,
            ..
        } => {
            let diff_style = *diff_style;
            if ctrl {
                let target = match ch {
                    'g' => Some(BranchView::Tree),
                    'f' => Some(BranchView::Full),
                    'h' => Some(BranchView::Handmade),
                    'y' => Some(BranchView::Graph),
                    _ => None,
                };
                if let Some(target) = target {
                    *view = if target == *view {
                        BranchView::List
                    } else {
                        target
                    };
                    return Ok(Action::Refresh);
                }
            }
            if matches!(item, Some(Item::DirtyWorktree)) && key.code == K::Enter && !(ctrl || alt) {
                let repo = require()?;
                let mut next = change_screen(
                    Comparison {
                        left: Source::Index,
                        right: Source::Worktree,
                    },
                    repo.resolve("HEAD")
                        .map(Source::Commit)
                        .unwrap_or(Source::Empty),
                    false,
                    "Working tree".into(),
                    String::new(),
                    screen.stacked,
                );
                next.copy_layout_from(screen);
                if let Some(side_by_side) = diff_style {
                    next.apply_diff_style(side_by_side, Screen::terminal_width());
                }
                next.refresh(Some(repo))?;
                return Ok(Action::Push(Box::new(next)));
            }
            if let Some(Item::Branch(i)) = item {
                let branch = &branches[i];
                let repo = require()?;
                if ctrl {
                    match ch {
                        'b' => {
                            let parent = branch.parents.first().context("no inferred parent")?;
                            copy(OsStr::new(&format!(
                                "{}..{}",
                                branches[*parent].name, branch.name
                            )))?;
                            return Ok(Action::Stay);
                        }
                        'w' => {
                            crate::pull_request::open(repo, &branch.name)?;
                            return Ok(Action::Stay);
                        }
                        _ => {}
                    }
                }
                if key.code == K::Enter {
                    if *browse && !(ctrl || alt) {
                        let parent =
                            &branches[*branch.parents.first().context("no inferred parent")?];
                        let comparison = Comparison {
                            left: Source::Commit(parent.oid),
                            right: Source::Commit(branch.oid),
                        };
                        let mut next = change_screen(
                            comparison.clone(),
                            comparison.left.clone(),
                            true,
                            format!("{}..{}", parent.name, branch.name),
                            String::new(),
                            true,
                        );
                        next.reload_source = Some(ReloadSource::Comparison(next.title.clone()));
                        if let Some(side_by_side) = diff_style {
                            next.apply_diff_style(side_by_side, Screen::terminal_width());
                        }
                        next.refresh(Some(repo))?;
                        return Ok(Action::Push(Box::new(next)));
                    }
                    repo.git_write(&[OsStr::new("checkout"), OsStr::new(&branch.name)])?;
                    if alt || ctrl {
                        return Ok(Action::Refresh);
                    }
                    return Ok(Action::Pop);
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
            if ctrl && ch == 't' {
                *recursive = !*recursive;
                return Ok(Action::Refresh);
            }
            if ctrl && ch == 'r' {
                *sort = (*sort + 1) % 3;
                return Ok(Action::Refresh);
            }
            if let Some(Item::File(path, directory)) = item {
                if key.code == K::Enter {
                    if directory {
                        *current = path;
                        screen.query.clear();
                        return Ok(Action::Refresh);
                    }
                    if *source == Source::Worktree {
                        code(
                            &path,
                            anchor.and_then(|anchor| anchor.line_for(repo, source)),
                        )?;
                    } else {
                        let repo = require()?;
                        let relative = path.strip_prefix(&repo.root).unwrap_or(&path);
                        let open_source = live_source(repo, source);
                        code(
                            &snapshot(repo, &open_source, relative)?,
                            anchor.and_then(|anchor| anchor.line_for(Some(repo), &open_source)),
                        )?;
                    }
                    return Ok(Action::Stay);
                }
            }
        }
        Mode::History { path, checkout, .. } => {
            if ctrl && ch == 'r' {
                screen.toggle_diff_style();
                return Ok(Action::Stay);
            }
            if let (Some(path), Some(Item::Commit(oid))) = (path, item) {
                let repo = require()?;
                if ctrl && ch == 'd' {
                    let left = repo
                        .parent(oid)?
                        .map(Source::Commit)
                        .unwrap_or(Source::Empty);
                    diff_editor(repo, &left, &Source::Commit(oid), path, anchor)?;
                    return Ok(Action::Stay);
                }
                if key.code == K::Enter {
                    if *checkout && !alt && !ctrl {
                        if repo.dirty()?.iter().any(|c| c.path == *path)
                            || (std::fs::symlink_metadata(repo.root.join(&*path)).is_ok()
                                && !repo.tracked(path)?)
                        {
                            bail!("file has local changes; refusing to overwrite");
                        }
                        repo.git_write(&[
                            OsStr::new("--literal-pathspecs"),
                            OsStr::new("restore"),
                            OsStr::new(&format!("--source={oid}")),
                            OsStr::new("--worktree"),
                            OsStr::new("--"),
                            path.as_os_str(),
                        ])?;
                    } else {
                        if repo.blob(&Source::Commit(oid), path)?.is_none() {
                            bail!("file does not exist at this commit");
                        }
                        code(
                            &snapshot(repo, &Source::Commit(oid), path)?,
                            anchor.and_then(|anchor| {
                                anchor.line_for(Some(repo), &Source::Commit(oid))
                            }),
                        )?;
                    }
                    return Ok(if alt || ctrl {
                        Action::Stay
                    } else {
                        Action::Pop
                    });
                }
            }
        }
        Mode::Stage { original, selected } => {
            if ctrl && ch == 'a' {
                for i in &screen.matches {
                    if let Item::Change(Change { path, .. }) = &screen.entries[*i].item {
                        selected.insert(path.clone());
                    }
                }
                return Ok(Action::Stay);
            }
            if key.code == K::Tab {
                if let Some(Item::Change(Change { path, .. })) = item {
                    if !selected.remove(&path) {
                        selected.insert(path);
                    }
                    screen.cursor = (screen.cursor + 1).min(screen.matches.len().saturating_sub(1));
                }
                return Ok(Action::Stay);
            }
            if key.code == K::Enter {
                let repo = require()?;
                if selected.is_empty() && original.is_empty() {
                    if let Some(Item::Change(Change { path, .. })) = item {
                        selected.insert(path);
                    }
                }
                // Git's own index transaction and filters handle staging, including
                // submodules, split indexes, and clean filters.
                let reset: Vec<_> = original.difference(selected).collect();
                if !reset.is_empty() {
                    let mut args = vec![
                        OsStr::new("--literal-pathspecs"),
                        OsStr::new("reset"),
                        OsStr::new("--"),
                    ];
                    args.extend(reset.iter().map(|p| p.as_os_str()));
                    repo.git_write(&args)?;
                }
                if !selected.is_empty() {
                    let mut args = vec![
                        OsStr::new("--literal-pathspecs"),
                        OsStr::new("add"),
                        OsStr::new("--"),
                    ];
                    args.extend(selected.iter().map(|p| p.as_os_str()));
                    repo.git_write(&args)?;
                }
                return Ok(Action::Pop);
            }
        }
        Mode::Detach {
            worktrees,
            selected,
        } => {
            if ctrl && ch == 'a' {
                for worktree in worktrees.iter() {
                    if !worktree.detached {
                        selected.insert(worktree.path.clone());
                    }
                }
                return Ok(Action::Stay);
            }
            if key.code == K::Tab {
                if let Some(Item::Worktree(i)) = item {
                    let path = worktrees[i].path.clone();
                    if !selected.remove(&path) {
                        selected.insert(path);
                    }
                    screen.cursor = (screen.cursor + 1).min(screen.matches.len().saturating_sub(1));
                }
                return Ok(Action::Stay);
            }
            if key.code == K::Enter {
                let repo = require()?;
                if selected.is_empty() {
                    if let Some(Item::Worktree(i)) = item {
                        selected.insert(worktrees[i].path.clone());
                    }
                }
                let targets: Vec<_> = selected.iter().cloned().collect();
                for path in targets {
                    let already = worktrees
                        .iter()
                        .any(|worktree| worktree.path == path && worktree.detached);
                    if already {
                        continue;
                    }
                    repo.git_write_at(&path, &[OsStr::new("checkout"), OsStr::new("--detach")])?;
                }
                return Ok(Action::Pop);
            }
        }
        Mode::PullRequests { requests, view } => {
            if ctrl && ch == 'g' {
                *view = if matches!(*view, BranchView::Tree) {
                    BranchView::List
                } else {
                    BranchView::Tree
                };
                return Ok(Action::Refresh);
            }
            if let Some(Item::PullRequest(i)) = item {
                let request = requests[i].clone();
                let repo = require()?;
                if ctrl {
                    match ch {
                        'w' => {
                            crate::pull_request::open_url(&request.url)?;
                            return Ok(Action::Stay);
                        }
                        'o' => {
                            repo.git_write(&[
                                OsStr::new("switch"),
                                OsStr::new("--"),
                                OsStr::new(&request.source_branch),
                            ])?;
                            return Ok(Action::Refresh);
                        }
                        'd' => {
                            let threads = crate::pull_request::comments(repo, &request)?;
                            let mut next = Screen::new(
                                Mode::Comments {
                                    request: request.clone(),
                                    threads,
                                },
                                format!("#{} comments", request.number),
                                String::new(),
                                screen.stacked,
                            );
                            next.copy_layout_from(screen);
                            next.refresh(Some(repo))?;
                            return Ok(Action::Push(Box::new(next)));
                        }
                        _ => {}
                    }
                }
                if key.code == K::Enter {
                    let (comparison, title) = crate::pull_request::comparison(repo, &request)?;
                    let mut next = change_screen(
                        comparison.clone(),
                        comparison.left.clone(),
                        true,
                        format!("{}...{}", request.target_branch, request.source_branch),
                        String::new(),
                        screen.stacked,
                    );
                    next.copy_layout_from(screen);
                    next.reload_source = Some(ReloadSource::Comparison(title));
                    next.refresh(Some(repo))?;
                    return Ok(Action::Push(Box::new(next)));
                }
            }
        }
        Mode::Comments { request, threads } => {
            if ctrl {
                match ch {
                    'r' => {
                        screen.toggle_diff_style();
                        return Ok(Action::Stay);
                    }
                    'p' => {
                        screen.scroll = 0;
                        return Ok(Action::Stay);
                    }
                    _ => {}
                }
            }
            if let Some(Item::CommentFile(i)) = item {
                let path = threads[i].path.clone();
                if matches!(path.as_str(), "(pull request)" | "(merge request)") {
                    return Ok(Action::Stay);
                }
                let repo = require()?;
                if key.code == K::Enter || (ctrl && ch == 'd') {
                    let (comparison, spec) = crate::pull_request::comparison(repo, request)?;
                    let mut next = change_screen(
                        comparison.clone(),
                        comparison.left.clone(),
                        true,
                        format!("{}...{}", request.target_branch, request.source_branch),
                        String::new(),
                        screen.stacked,
                    );
                    next.copy_layout_from(screen);
                    next.reload_source = Some(ReloadSource::Comparison(spec));
                    next.refresh(Some(repo))?;
                    next.cursor = next.matches.iter().position(|&index| {
                        matches!(&next.entries[index].item, Item::Change(change) if change.path == Path::new(&path))
                    }).with_context(|| format!("file not present in the local PR diff: {path}"))?;
                    return Ok(Action::Push(Box::new(next)));
                }
            }
        }
        Mode::Pager => {}
        Mode::Help => {
            if ch == 'q' && screen.title.starts_with("Diff") {
                return Ok(Action::Pop);
            }
        }
    }
    match key.code {
        K::Char(c) if !ctrl && !alt => {
            screen.query.push(c);
            screen.cursor = 0;
            screen.refilter(repo);
        }
        K::Backspace => {
            screen.query.pop();
            screen.cursor = 0;
            screen.refilter(repo);
        }
        _ if ctrl && ch == 'u' => {
            screen.query.clear();
            screen.refilter(repo);
        }
        _ => {}
    }
    Ok(Action::Stay)
}
