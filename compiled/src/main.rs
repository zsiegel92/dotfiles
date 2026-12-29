mod actions;
mod bench;
mod cli;
mod editor;
mod fuzzy;
mod grammar_pack;
mod highlight;
mod preview;
mod pull_request;
mod repo;
mod screens;
mod shortcuts;
mod text_diff;
mod theme;
mod ui;
mod view;

use anyhow::Result;
use cli::{start, HELP};
use repo::Repo;
use std::{ffi::OsStr, path::Path};
use ui::run_ui;

fn main() -> Result<()> {
    let cwd = std::env::current_dir()?;
    let mut args = std::env::args();
    let exe = args.next().unwrap_or_default();
    let name = Path::new(&exe)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("fz");
    let commands = [
        "gscode",
        "gbs",
        "gbscode",
        "fze",
        "gdn",
        "fzcommits",
        "restack-cmds",
        "gsadd",
        "gtree",
        "gtreec",
        "detach_worktree",
        "detach-worktree",
        "fzpr",
    ];
    let command = if commands.contains(&name) {
        name.to_owned()
    } else {
        args.next().unwrap_or_default()
    };
    if command.is_empty() || command == "--help" {
        println!("{HELP}");
        return Ok(());
    }
    let args: Vec<_> = args.collect();
    let discover_at = if command == "fze" {
        // A positional root or file can be outside the shell's repository.
        let mut position = None;
        let mut skip = false;
        for arg in &args {
            if skip {
                skip = false;
                continue;
            }
            if arg == "--ref" || arg == "--start" {
                skip = true;
            } else if !arg.starts_with('-') {
                let path = cwd.join(arg);
                position = Some(if path.is_file() {
                    path.parent().map(Path::to_path_buf).unwrap_or(path)
                } else {
                    path
                });
            }
        }
        position.unwrap_or_else(|| cwd.clone())
    } else {
        cwd.clone()
    };
    let repo = Repo::discover(&discover_at)
        .or_else(|error| {
            if command == "fze"
                && args
                    .iter()
                    .any(|arg| arg == "--ref" || arg.starts_with("--ref="))
            {
                Repo::discover(&cwd)
            } else {
                Err(error)
            }
        })
        .ok();
    if command == "__bench" {
        return bench::run(
            repo.as_ref()
                .ok_or_else(|| anyhow::anyhow!("repository required"))?,
            &args,
        );
    }
    if let Some(screen) = start(&command, args, repo.as_ref(), &cwd)? {
        run_ui(screen, repo.as_ref(), &cwd)?;
    }
    Ok(())
}
