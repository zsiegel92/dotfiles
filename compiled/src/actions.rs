use crate::{
    repo::{Change, Comparison, Repo, Source},
    screens::{change_screen, explorer, BranchView, Item, Mode, Placement, Screen},
};
use anyhow::{bail, Context, Result};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
use std::{
    ffi::OsStr,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
fn snapshot(repo: &Repo, source: &Source, path: &Path) -> Result<PathBuf> {
    if *source == Source::Worktree {
        return Ok(repo.root.join(path));
    }
    let dir = tempfile::Builder::new()
        .prefix("fz-snapshot-")
        .tempdir()?
        .keep();
    let target = dir.join(path.file_name().context("file name missing")?);
    std::fs::write(&target, repo.blob(source, path)?.unwrap_or_default())?;
    Ok(target)
}
fn launch(program: &str, args: &[&OsStr]) -> Result<()> {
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
fn code(path: &Path) -> Result<()> {
    launch("code", &[path.as_os_str()])
}
fn diff_editor(repo: &Repo, left: &Source, right: &Source, path: &Path) -> Result<()> {
    let a = snapshot(repo, left, path)?;
    let b = snapshot(repo, right, path)?;
    launch(
        "code",
        &[OsStr::new("--diff"), a.as_os_str(), b.as_os_str()],
    )
}
pub fn copy(text: &OsStr) -> Result<()> {
    let mut child = Command::new("pbcopy").stdin(Stdio::piped()).spawn()?;
    child
        .stdin
        .take()
        .context("clipboard stdin")?
        .write_all(text.as_encoded_bytes())?;
    if !child.wait()?.success() {
        bail!("clipboard command failed");
    }
    Ok(())
}

pub enum Action {
    Stay,
    Pop,
    Push(Box<Screen>),
    Refresh,
}
pub fn handle(
    screen: &mut Screen,
    key: KeyEvent,
    repo: Option<&Repo>,
    cwd: &Path,
) -> Result<Action> {
    let require = || repo.context("repository required");
    let ctrl = key.modifiers.contains(M::CONTROL);
    let alt = key.modifiers.contains(M::ALT);
    let shift = key.modifiers.contains(M::SHIFT);
    let ch = match key.code {
        K::Char(c) => c,
        _ => '\0',
    };
    let current_entry = screen.current().cloned();
    let item = current_entry.as_ref().map(|e| e.item.clone());
    if ctrl && ch == 'c' {
        return Ok(Action::Pop);
    }
    if matches!(screen.mode, Mode::Pager { .. }) && (ch == 'q' || key.code == K::Esc) {
        return Ok(Action::Pop);
    }
    if matches!(screen.mode, Mode::Pager { changeset: false }) {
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
        if let Mode::Explorer { root, current, .. } = &mut screen.mode {
            if current != root {
                current.pop();
                screen.query.clear();
                return Ok(Action::Refresh);
            }
        }
        if screen.side && matches!(screen.mode, Mode::Changes { .. }) {
            screen.side = false;
            screen.placement = Placement::Auto;
            return Ok(Action::Stay);
        }
        return Ok(Action::Pop);
    }
    if ctrl && ch == 'l' {
        if matches!(screen.mode, Mode::Help) {
            return Ok(Action::Pop);
        }
        let mut help = Screen::new(Mode::Help, "Shortcuts".into(), String::new(), false);
        help.refresh(repo)?;
        return Ok(Action::Push(Box::new(help)));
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
                    Mode::Branches { .. } | Mode::History { .. } | Mode::Stage { .. }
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
                if up != matches!(screen.mode, Mode::Changes { .. }) {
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
                    's' => {
                        screen.side = !screen.side;
                        screen.placement = Placement::Auto;
                        return Ok(Action::Stay);
                    }
                    'r' => {
                        let width = crossterm::terminal::size()
                            .map(|(width, _)| width)
                            .unwrap_or(120);
                        screen.placement = match screen.placement(width) {
                            Placement::Top => Placement::Left,
                            _ => Placement::Top,
                        };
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
                    'j' => {
                        screen.selector = screen.selector.saturating_sub(5).max(15);
                        return Ok(Action::Stay);
                    }
                    'k' => {
                        screen.selector = (screen.selector + 5).min(75);
                        return Ok(Action::Stay);
                    }
                    'o' | 'h' => {
                        if let Some(entry) = current_entry.as_ref() {
                            let mut pager = Screen::new(
                                Mode::Pager {
                                    changeset: ch == 'h',
                                },
                                "Diff · q to return".into(),
                                String::new(),
                                true,
                            );
                            if ch == 'h' {
                                pager.entries = screen.entries.clone();
                                pager.matches = screen.matches.clone();
                                pager.cursor = screen.cursor;
                            } else {
                                pager.entries = vec![entry.clone()];
                                pager.matches = vec![0];
                            }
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
                                && repo.git.index()?.get_path(&path, 0).is_none()
                            {
                                code(&repo.root.join(&path))?;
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
                            )?;
                            return Ok(Action::Stay);
                        }
                        'x' => {
                            copy(
                                pathdiff::diff_paths(repo.root.join(&path), cwd)
                                    .unwrap_or_else(|| path.clone())
                                    .as_os_str(),
                            )?;
                            return Ok(Action::Stay);
                        }
                        'y' => {
                            let dir = repo.root.join(&path).parent().unwrap().to_owned();
                            let source = if *committed_editor {
                                comparison.right.clone()
                            } else {
                                Source::Worktree
                            };
                            let mut next = explorer(repo.root.clone(), dir, source);
                            next.refresh(Some(repo))?;
                            return Ok(Action::Push(Box::new(next)));
                        }
                        _ => {}
                    }
                }
                if key.code == K::Enter {
                    code(&repo.root.join(path))?;
                    return Ok(Action::Refresh);
                }
            }
        }
        Mode::Branches {
            branches,
            view,
            browse,
            ..
        } => {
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
            if let Some(Item::Branch(i)) = item {
                let branch = &branches[i];
                let repo = require()?;
                if ctrl {
                    match ch {
                        'b' => {
                            copy(OsStr::new(&branch.name))?;
                            return Ok(Action::Stay);
                        }
                        'x' => {
                            let parent = branch.parents.first().context("no inferred parent")?;
                            copy(OsStr::new(&format!(
                                "{}..{}",
                                branches[*parent].name, branch.name
                            )))?;
                            return Ok(Action::Stay);
                        }
                        'w' => {
                            launch(
                                "glab",
                                &[
                                    OsStr::new("mr"),
                                    OsStr::new("view"),
                                    OsStr::new(&branch.name),
                                    OsStr::new("--web"),
                                ],
                            )?;
                            return Ok(Action::Stay);
                        }
                        _ => {}
                    }
                }
                if key.code == K::Enter || ctrl && ch == 'j' {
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
                        next.refresh(Some(repo))?;
                        return Ok(Action::Push(Box::new(next)));
                    }
                    repo.git_write(&[OsStr::new("checkout"), OsStr::new(&branch.name)])?;
                    if alt || ctrl {
                        *branches = repo.branches()?;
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
            if ctrl && ch == 's' {
                *sort = (*sort + 1) % 3;
                return Ok(Action::Refresh);
            }
            if let Some(Item::File(path, directory)) = item {
                if ctrl && ch == 'x' {
                    copy(
                        pathdiff::diff_paths(&path, cwd)
                            .unwrap_or_else(|| path.clone())
                            .as_os_str(),
                    )?;
                    return Ok(Action::Stay);
                }
                if key.code == K::Enter {
                    if directory {
                        *current = path;
                        screen.query.clear();
                        return Ok(Action::Refresh);
                    }
                    if *source == Source::Worktree {
                        code(&path)?;
                    } else {
                        let repo = require()?;
                        code(&snapshot(repo, source, path.strip_prefix(&repo.root)?)?)?;
                    }
                    return Ok(Action::Stay);
                }
            }
        }
        Mode::History { path, checkout } => {
            if ctrl && ch == 's' {
                screen.side = !screen.side;
                return Ok(Action::Stay);
            }
            if let Some(Item::Commit(oid)) = item {
                let repo = require()?;
                if ctrl && ch == 'd' {
                    let left = repo
                        .git
                        .find_commit(oid)?
                        .parent_id(0)
                        .map(Source::Commit)
                        .unwrap_or(Source::Empty);
                    diff_editor(repo, &left, &Source::Commit(oid), path)?;
                    return Ok(Action::Stay);
                }
                if key.code == K::Enter {
                    if *checkout && !alt && !ctrl {
                        if repo.dirty()?.iter().any(|c| c.path == *path)
                            || (std::fs::symlink_metadata(repo.root.join(&*path)).is_ok()
                                && repo.git.index()?.get_path(path, 0).is_none())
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
                        code(&snapshot(repo, &Source::Commit(oid), path)?)?;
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
        Mode::Pager { .. } => {}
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
