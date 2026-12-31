use crate::{
    repo::{branch_tree, Comparison, Repo, Source},
    screens::{change_screen, explorer, BranchView, Item, Mode, Placement, ReloadSource, Screen},
};
use anyhow::{bail, Context, Result};
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

pub const HELP: &str = "\
fz — Git, filesystem, worktree, and pull-request pickers

Usage: fz <command> [options]
       <command> [options]     when invoked through a command-name symlink

Changes
  gscode              Browse changed files and diffs
  gsadd               Stage or unstage files
  gdn                 List paths changed in main..HEAD

Branches
  gbs                 Pick and check out a local branch
  gbscode             Browse a branch, then its changes
  gtree / gtreec      Print or copy the local branch tree
  restack-cmds        Print descendant restack commands

Worktrees
  detach_worktree     Detach one or more worktrees

Filesystem
  fze                 Explore a directory or open a file
  fzcommits           Browse commits or a file's history

Pull requests
  fzpr                Browse pull requests for the current repository

Run fz <command> --help for flags and keys. Shared picker flags: --refresh --shortcuts --hide-legend --shrink-selector --grow-selector
";
fn command_help(command: &str) {
    match command {
        "gscode" => {
            println!("Usage: gscode [-s|--side-by-side] [--layout auto|top|left] [--diff-style inline|side-by-side] [-b REF|--branch REF|-g|--graph|-c RANGE|--compare RANGE] [query]\n");
            println!("-s / Ctrl-S stacks the picker above the preview; stacked diffs default to side-by-side.");
            println!("Ctrl-R toggles inline vs side-by-side diffs without changing picker layout.");
            for line in include_str!("../../bin/helpers/gscode_shortcuts.tsv").lines().filter(|line| !line.starts_with('#')) {
                let fields: Vec<_> = line.split('\t').collect();
                if fields.len() >= 5 && !matches!(fields[1], "Ctrl-H" | "Ctrl-N") {println!("{}: {}", fields[1].replace("@open_stay@", "Alt-Enter / Ctrl-Enter"), fields[4].replace("last / first", "first / last"));}
            }
        }
        "gbs" | "gbscode" => {
            println!("Usage: {command} [-s|--side-by-side] [--layout auto|top|left] [-g|--graph|--tree|-f|--full-dag|-h|--handmade-dag|-y|--git-graph] [-a|--all-ancestry] [--start-branch BRANCH] [query]");
            println!("-s / Ctrl-S stacks the picker above the preview; Ctrl-R toggles top vs left. Ctrl-X copies the branch, Ctrl-B copies the range.");
            if command == "gbscode" {
                println!("Enter opens the branch comparison. The dirty worktree row opens unstaged changes. --diff-style inline|side-by-side sets the child diff style.");
            }
        }
        "fze" => println!("Usage: fze [--ref REF] [--start DIR] [root-or-file]\nEnter: open; Esc: up (including past the starting folder); Ctrl-X: copy; Ctrl-T: recurse; Ctrl-R: sort.\nA file path starts in that file's directory with the file selected."),
        "gdn" => println!("Usage: gdn\nList files changed in main..HEAD."),
        "fzcommits" => println!("Usage: fzcommits [FILE] [--checkout] [-s|--side-by-side] [--diff-style inline|side-by-side]\nWithout FILE, Enter opens commit changes. Ctrl-F opens file history from changes. With FILE, Ctrl-G opens commit changes. Enter: open; Alt-Enter: open+stay; Ctrl-D: diff; Ctrl-S: picker layout; Ctrl-R: inline/two-panel diff."),
        "gtree" | "gtreec" => println!("Usage: {command}\nPrint the local branch tree (gtreec copies it)."),
        "restack-cmds" => println!("Usage: restack-cmds [--push|--no-push]\nPrint descendant tree and restack commands."),
        "gsadd" => println!("Usage: gsadd [query]\nTab: toggle; Ctrl-A: select all; Enter: apply; Ctrl-C: cancel."),
        "detach_worktree" | "detach-worktree" => println!("Usage: detach_worktree [query]\nTab: toggle; Ctrl-A: select attached worktrees; Enter: detach selected; Ctrl-C: cancel.\nRows marked branch still have a branch checked out; detached rows are already detached."),
        "fzpr" => {
            println!("Usage: fzpr [-s|--side-by-side] [--layout auto|top|left] [-g|--graph|--tree] [query]");
            println!("Enter: branch vs parent changes; Ctrl-W: open in browser; Ctrl-O: checkout; Ctrl-X: copy branch; Ctrl-D: comments; Ctrl-G: tree/list.");
            println!("{}", crate::pull_request::HELP);
        }
        _ => println!("{HELP}"),
    }
    for shortcut in crate::shortcuts::GLOBAL {
        println!(
            "Ctrl-{}  {}  {}",
            shortcut.key.to_ascii_uppercase(),
            shortcut.flag.unwrap_or_default(),
            shortcut.description
        );
    }
    if matches!(command, "gbs" | "gbscode") {
        println!("{}", crate::pull_request::HELP);
    }
}

fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            _ => result.push(component.as_os_str()),
        }
    }
    result
}

fn shell_quote(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "_-/.".contains(c))
    {
        s.into()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn restack(repo: &Repo, push: bool) -> Result<()> {
    let branches = repo.branches()?;
    let current = branches
        .iter()
        .position(|b| b.current)
        .context("requires a checked-out local branch")?;
    let order = branch_tree(&branches, Some(current));
    for (_, label) in &order {
        println!("{label}");
    }
    println!("\nCHANGE_MSG='...'\ngit add . && git commit -m \"$CHANGE_MSG\"");
    if push {
        println!("git push origin HEAD");
    }
    for (i, _) in order.into_iter().skip(1) {
        let branch = &branches[i];
        println!("git checkout {}\ngit merge --no-edit {}\n# resolve merge conflicts and logical issues due to merge",shell_quote(&branch.name),shell_quote(&branches[branch.parents[0]].name));
        if push {
            println!("git push origin HEAD");
        }
    }
    Ok(())
}

pub fn start(
    command: &str,
    args: Vec<String>,
    repo: Option<&Repo>,
    cwd: &Path,
) -> Result<Option<Screen>> {
    let require = || repo.context("not inside a Git repository");
    let mut args = args.into_iter();
    let mut query = Vec::new();
    let mut side = false;
    let mut placement = Placement::Auto;
    let mut diff_style = None;
    let mut value = None;
    let mut graph = false;
    let mut all = false;
    let mut initial = None;
    let mut view = if command == "gbscode" {
        BranchView::Tree
    } else {
        BranchView::List
    };
    let mut root = None;
    let mut checkout = false;
    let mut explicit = false;
    let mut push = true;
    let mut globals = Vec::new();
    while let Some(arg) = args.next() {
        if let Some(command) = crate::shortcuts::flag(&arg) {
            if command == crate::shortcuts::Command::Layout {
                side = true;
            } else {
                globals.push(command);
            }
            continue;
        }
        let (key, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)));
        let mut next = || {
            inline
                .map(str::to_owned)
                .or_else(|| args.next())
                .context(format!("{key} requires a value"))
        };
        match (command, key) {
            (_, "--") => {
                query.extend(args);
                break;
            }
            (_, "-s") => side = true,
            ("gscode" | "gbs" | "gbscode" | "fzpr", "--layout") => {
                placement = match next()?.as_str() {
                    "auto" => Placement::Auto,
                    "top" => Placement::Top,
                    "left" => Placement::Left,
                    _ => bail!("--layout requires auto, top, or left"),
                }
            }
            ("gscode" | "gbscode" | "fzcommits", "--diff-style") => {
                diff_style = Some(match next()?.as_str() {
                    "inline" | "unified" => false,
                    "side-by-side" | "side" => true,
                    _ => bail!("--diff-style requires inline or side-by-side"),
                });
            }
            ("gscode", "-c" | "--compare") => {
                if value.is_some() || graph {
                    bail!("choose one comparison mode");
                }
                value = Some(next()?);
                explicit = true;
            }
            ("gscode", "-b" | "--branch") => {
                if value.is_some() || graph {
                    bail!("choose one comparison mode");
                }
                value = Some(next()?);
            }
            ("gscode", "-g" | "--graph" | "--tree") => {
                if value.is_some() {
                    bail!("choose one comparison mode");
                }
                graph = true;
            }
            ("gbs" | "gbscode" | "fzpr", "-g" | "--graph" | "--tree") => view = BranchView::Tree,
            ("gbs" | "gbscode", "-f" | "--full" | "--full-dag" | "--dag") => {
                view = BranchView::Full
            }
            ("gbs" | "gbscode", "-h" | "--handmade" | "--handmade-dag" | "--branch-dag") => {
                view = BranchView::Handmade
            }
            ("gbs" | "gbscode", "-y" | "--git-graph" | "--y-graph") => view = BranchView::Graph,
            ("gbs" | "gbscode", "-a" | "--all" | "--all-ancestry") => all = true,
            ("gbs" | "gbscode", "--start-branch") => initial = Some(next()?),
            ("fze", "--ref") => value = Some(next()?),
            ("fze", "--start") => initial = Some(next()?),
            ("fze", _) if !arg.starts_with('-') => {
                if root.is_some() {
                    bail!("only one root allowed");
                }
                root = Some(arg);
            }
            ("fzcommits", "--checkout") => checkout = true,
            ("restack-cmds", "--no-push" | "-n") => push = false,
            ("restack-cmds", "--push" | "-p") => push = true,
            (_, "--help" | "-h") => {
                command_help(command);
                return Ok(None);
            }
            (_, _) if !arg.starts_with('-') => query.push(arg),
            _ => bail!("unknown option {arg}"),
        }
    }
    let query = query.join(" ");
    let reference = if command == "fze" {
        value.clone()
    } else {
        None
    };
    let screen = match command {
        "gdn" => {
            let repo = require()?;
            for change in repo.changes(&repo.compare("main..HEAD")?)? {
                println!("{}", change.path.display());
            }
            return Ok(None);
        }
        "gtree" | "gtreec" => {
            let branches = require()?.branches()?;
            let tree = branch_tree(&branches, None)
                .into_iter()
                .map(|(_, label)| label)
                .collect::<Vec<_>>()
                .join("\n");
            let output = if tree.is_empty() {
                tree
            } else {
                format!("{tree}\n")
            };
            if command == "gtreec" {
                crate::actions::copy(std::ffi::OsStr::new(&output))?;
            } else {
                print!("{output}");
            }
            return Ok(None);
        }
        "restack-cmds" => {
            restack(require()?, push)?;
            return Ok(None);
        }
        "gscode" => {
            let repo = require()?;
            if graph {
                value = Some(repo.current_parent()?.name);
            }
            if let Some(spec) = value {
                if explicit {
                    let comparison = repo.compare(&spec)?;
                    change_screen(
                        comparison.clone(),
                        comparison.left.clone(),
                        true,
                        spec,
                        query,
                        side,
                    )
                } else {
                    let comparison = repo.compare(&format!("{spec}..HEAD"))?;
                    change_screen(
                        comparison.clone(),
                        comparison.left.clone(),
                        false,
                        format!("{spec}..HEAD"),
                        query,
                        side,
                    )
                }
            } else {
                change_screen(
                    Comparison {
                        left: Source::Index,
                        right: Source::Worktree,
                    },
                    repo.resolve("HEAD")
                        .map(Source::Commit)
                        .unwrap_or(Source::Empty),
                    false,
                    "Working tree".into(),
                    query,
                    side,
                )
            }
        }
        "gbs" | "gbscode" => Screen::new(
            Mode::Branches {
                branches: require()?.branches()?,
                view,
                browse: command == "gbscode",
                diff_style: diff_style.take(),
                all,
            },
            "Branches".into(),
            query,
            false,
        ),
        "gsadd" => Screen::new(
            Mode::Stage {
                original: HashSet::new(),
                selected: HashSet::new(),
            },
            "Stage changes".into(),
            query,
            false,
        ),
        "detach_worktree" | "detach-worktree" => Screen::new(
            Mode::Detach {
                worktrees: require()?.worktrees()?,
                selected: HashSet::new(),
            },
            "Worktrees".into(),
            query,
            false,
        ),
        "fzpr" => {
            let repo = require()?;
            let requests = crate::pull_request::list(repo)?;
            if requests.is_empty() {
                println!("No pull requests found");
                return Ok(None);
            }
            Screen::new(
                Mode::PullRequests { requests, view },
                "Pull requests".into(),
                query,
                side,
            )
        }
        "fze" => {
            let source = if let Some(reference) = value {
                Source::Commit(require()?.resolve(&reference)?)
            } else {
                Source::Worktree
            };
            let requested = root.as_ref().map(|path| {
                let path = cwd.join(path);
                path.canonicalize().unwrap_or_else(|_| normalize(&path))
            });
            let mut explorer_root = requested.clone().unwrap_or_else(|| {
                repo.map(|r| r.root.clone())
                    .unwrap_or_else(|| cwd.to_owned())
            });
            let is_file = if source == Source::Worktree {
                if !explorer_root.exists() {
                    bail!("path does not exist: {}", explorer_root.display());
                }
                explorer_root.is_file()
            } else {
                let repo = require()?;
                let relative = explorer_root.strip_prefix(&repo.root)?;
                if relative.as_os_str().is_empty() || repo.directory_exists(&source, relative)? {
                    false
                } else if repo.blob(&source, relative)?.is_some() {
                    true
                } else {
                    bail!("path does not exist in ref: {}", explorer_root.display());
                }
            };
            let start_file = requested.filter(|_| is_file);
            if start_file.is_some() {
                explorer_root.pop();
            }
            let root = explorer_root;
            let mut current = if let Some(file) = &start_file {
                file.parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| root.clone())
            } else {
                initial
                    .as_ref()
                    .map(|p| normalize(&cwd.join(p)))
                    .unwrap_or_else(|| root.clone())
            };
            if !current.starts_with(&root) {
                current = root.clone();
            }
            while current != root
                && match &source {
                    Source::Worktree => !current.is_dir(),
                    _ => {
                        let repo = require()?;
                        current
                            .strip_prefix(&repo.root)
                            .ok()
                            .and_then(|relative| repo.directory_exists(&source, relative).ok())
                            != Some(true)
                    }
                }
            {
                current.pop();
            }
            explorer(root, current, source)
        }
        "fzcommits" => {
            let repo = require()?;
            if query.is_empty() && checkout {
                bail!("--checkout requires a file");
            }
            let path = if query.is_empty() {
                None
            } else {
                Some(
                    normalize(&cwd.join(&query))
                        .strip_prefix(&repo.root)?
                        .to_owned(),
                )
            };
            Screen::new(
                Mode::History {
                    path,
                    checkout,
                    tip: None,
                },
                if query.is_empty() {
                    "Commits".into()
                } else {
                    query
                },
                String::new(),
                side,
            )
        }
        _ => bail!("{HELP}"),
    };
    let mut screen = screen;
    screen.stacked = side || screen.stacked;
    screen.placement = placement;
    if placement == Placement::Top {
        screen.stacked = true;
    } else if placement == Placement::Left {
        screen.stacked = false;
    }
    if let Some(side_by_side) = diff_style {
        screen.apply_diff_style(side_by_side, Screen::terminal_width());
    }
    if matches!(screen.mode, Mode::Changes { .. }) && screen.title != "Working tree" {
        screen.reload_source = Some(if graph {
            ReloadSource::GraphParent
        } else {
            ReloadSource::Comparison(screen.title.clone())
        });
    }
    if let Some(reference) = reference {
        screen.reload_source = Some(ReloadSource::Reference(reference));
    }
    use crate::shortcuts::Command;
    for command in globals.iter().copied() {
        match command {
            Command::Refresh | Command::Shortcuts | Command::Copy | Command::Layout => {}
            Command::Breadcrumbs => screen.hide_breadcrumbs = true,
            Command::CycleLegend => screen.hide_legend = true,
            Command::Shrink => screen.selector = screen.selector.saturating_sub(5).max(15),
            Command::Grow => screen.selector = (screen.selector + 5).min(75),
        }
    }
    screen.refresh(repo)?;
    if let Mode::Stage { original, selected } = &mut screen.mode {
        if screen.entries.is_empty() {
            return Ok(None);
        }
        // The refreshed rows already carry staging status. Derive the initial
        // selection from them rather than scanning the worktree twice.
        *original = screen
            .entries
            .iter()
            .filter_map(|entry| match &entry.item {
                Item::Change(change) if change.staged => Some(change.path.clone()),
                _ => None,
            })
            .collect();
        *selected = original.clone();
    }
    if let (Mode::Branches { branches, .. }, Some(name)) = (&screen.mode, initial) {
        if let Some(index) = screen.matches.iter().position(
            |&i| matches!(screen.entries[i].item,Item::Branch(b) if branches[b].name==name),
        ) {
            screen.cursor = index;
        }
    }
    if command == "fze" {
        if let Some(path) = root.as_ref() {
            let path = cwd.join(path);
            let path = path.canonicalize().unwrap_or_else(|_| normalize(&path));
            if let Some(index) = screen.matches.iter().position(
                |&i| matches!(&screen.entries[i].item, Item::File(entry, false) if entry == &path),
            ) {
                screen.cursor = index;
            }
        }
    }
    if globals.contains(&Command::Refresh) {
        screen.reload(repo)?;
    }
    if globals.contains(&Command::Shortcuts) {
        screen.start_help = true;
    }
    Ok(Some(screen))
}
