use crate::{
    repo::{branch_tree, Comparison, Repo, Source},
    screens::{change_screen, explorer, BranchView, Item, Mode, Placement, Screen},
};
use anyhow::{bail, Context, Result};
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

pub const HELP: &str =
    "fz <gscode|gbs|gbscode|fze|gdn|fzcommits|restack-cmds|gsadd|gtree|gtreec> [options]";
fn command_help(command: &str) {
    match command {
        "gscode" => {
            println!("Usage: gscode [-s|--side-by-side] [-b REF|--branch REF|-g|--graph|-c RANGE|--compare RANGE] [query]\n");
            println!("--layout auto|top|left; Ctrl-R switches layout, Ctrl-S resets the default.");
            for line in include_str!("../../bin/helpers/gscode_shortcuts.tsv").lines().filter(|line| !line.starts_with('#')) {
                let fields: Vec<_> = line.split('\t').collect();
                if fields.len() >= 5 {println!("{}: {}", fields[1].replace("@open_stay@", "Alt-Enter / Ctrl-Enter"), fields[4]);}
            }
        }
        "gbs" | "gbscode" => println!("Usage: {command} [-g|--graph|--tree|-f|--full-dag|-h|--handmade-dag|-y|--git-graph] [-a|--all-ancestry] [--start-branch BRANCH] [query]"),
        "fze" => println!("Usage: fze [--ref REF] [--start DIR] [root]\nEnter: open; Esc: up; Ctrl-X: copy; Ctrl-T: recurse; Ctrl-S: sort."),
        "gdn" => println!("Usage: gdn\nList files changed in main..HEAD."),
        "fzcommits" => println!("Usage: fzcommits FILE [--checkout] [-s|--side-by-side]\nEnter: open; Alt-Enter: open+stay; Ctrl-D: diff; Ctrl-S: toggle preview."),
        "gtree" | "gtreec" => println!("Usage: {command}\nPrint the local branch tree (gtreec copies it)."),
        "restack-cmds" => println!("Usage: restack-cmds [--push|--no-push]\nPrint descendant tree and restack commands."),
        "gsadd" => println!("Usage: gsadd [query]\nTab: toggle; Ctrl-A: select all; Enter: apply; Ctrl-C: cancel."),
        _ => println!("{HELP}"),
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
    while let Some(arg) = args.next() {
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
            ("gscode" | "fzcommits", "-s" | "--side-by-side") => side = true,
            ("gscode", "--layout") => {
                placement = match next()?.as_str() {
                    "auto" => Placement::Auto,
                    "top" => Placement::Top,
                    "left" => Placement::Left,
                    _ => bail!("--layout requires auto, top, or left"),
                }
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
            ("gbs" | "gbscode", "-g" | "--graph" | "--tree") => view = BranchView::Tree,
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
                let branches = repo.branches()?;
                let current = branches
                    .iter()
                    .find(|b| b.current)
                    .context("no current branch")?;
                value = Some(
                    branches[*current
                        .parents
                        .first()
                        .context("no inferred parent branch")?]
                    .name
                    .clone(),
                );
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
        "fze" => {
            let root = root.map(|p| cwd.join(p)).unwrap_or_else(|| {
                repo.map(|r| r.root.clone())
                    .unwrap_or_else(|| cwd.to_owned())
            });
            let root = root.canonicalize().unwrap_or_else(|_| normalize(&root));
            let source = if let Some(reference) = value {
                Source::Commit(require()?.resolve(&reference)?)
            } else {
                Source::Worktree
            };
            let mut current = initial
                .as_ref()
                .map(|p| normalize(&cwd.join(p)))
                .unwrap_or_else(|| root.clone());
            if !current.starts_with(&root) {
                current = root.clone();
            }
            while current != root
                && match &source {
                    Source::Worktree => !current.is_dir(),
                    _ => {
                        let repo = require()?;
                        !repo.directory_exists(&source, current.strip_prefix(&repo.root)?)?
                    }
                }
            {
                current.pop();
            }
            explorer(root, current, source)
        }
        "fzcommits" => {
            let repo = require()?;
            if query.is_empty() {
                bail!("fzcommits requires a file");
            }
            let path = normalize(&cwd.join(query))
                .strip_prefix(&repo.root)?
                .to_owned();
            Screen::new(
                Mode::History { path, checkout },
                "File history".into(),
                String::new(),
                side,
            )
        }
        _ => bail!("{HELP}"),
    };
    let mut screen = screen;
    screen.placement = placement;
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
    Ok(Some(screen))
}
