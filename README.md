# Dotfiles

A toolkit for interacting with Git, GitHub, GitLab, the filesystem and VS Code from the terminal. The original commands compose existing Unix utilities, and an experimental Rust executable implements a growing set of the same workflows.

## Regular tools

Assuming this repository is checked out at `~/code/dotfiles`, add this line to `~/.zshrc` (Zsh) or `~/.bashrc` (Bash). Adjust the path to match your checkout.

```sh
source "$HOME/code/dotfiles/source_all"
```

Open a new terminal or run the same line in your current shell. For Bash login shells that load `~/.bash_profile`, source `~/.bashrc` from that file or put the setup line there.

[source_all](source_all) adds `bin/` and `bin/aliases/` to PATH and sets `DOTFILES_DIR` to the repository root. In Zsh it also loads shell functions and registers completions when the completion system is initialized.

### Dependencies

The tools use Git, Bash, Zsh, Python and various CLI utilities. On macOS, Homebrew can install the core dependencies for the Git and filesystem pickers.

```sh
brew install git bash zsh python uv fzf bat git-delta ripgrep jq
```

### Faster status on large repositories

`gscode` and `gsadd` ask Git which files are dirty. Git can keep that scan cheap with two optional caches:

- `core.fsmonitor` lets Git start its filesystem-monitor daemon and reuse it from later CLI invocations. The picker itself stays a normal command; Git owns the daemon.
- `core.untrackedCache` stores untracked-directory metadata in the index so later `git status` scans can skip unchanged directories.

Enable them in Git config for the Unix-style tools:

```sh
git config --global core.fsmonitor true
git config --global core.untrackedCache true
```

Or set these in `~/.zshrc` / `~/.bashrc` for the current environment only:

```sh
export FZ_FSMONITOR=1
export FZ_UNTRACKED_CACHE=1
```

`git diff` and `git ls-files` honor fsmonitor, so the Unix-style pickers use that daemon as soon as Git is configured. Git 2.49's `git ls-files --others` still walks the worktree even when the untracked cache is enabled, so those pickers list untracked files through `git status -uall` whenever `core.untrackedCache` or `FZ_UNTRACKED_CACHE` is on. `FZ_FSMONITOR` and `FZ_UNTRACKED_CACHE` make the Unix-style pickers pass the matching Git config for that process. Compiled pickers always use the in-process Gitoxide status scan regardless of these settings.

Some workflows need additional tools.

- `hunk` for the interactive Hunk diff viewer.
- `code` for editor and diff actions. Enable the VS Code shell command so it is on PATH.
- `gh` and `glab` for GitHub and GitLab workflows, respectively. Configure authentication for the service you use.
- `gt` for Graphite-specific commands.

Clipboard and application-opening workflows use macOS utilities such as `pbcopy` and `open`.

### Discover and use the commands

```sh
dotfiles-help       # List commands and aliases with descriptions
dotfiles-help git   # Filter by command name
```

Run these common commands from a Git repository.

| Command | Purpose |
| --- | --- |
| `gscode` | Browse changed files, preview diffs and open files in VS Code. |
| `gscode -s` | Start with the picker stacked above the preview. Stacked diffs default to side-by-side. |
| `gscode -b main` | Browse committed changes relative to main. |
| `gbscode` | Browse the branch tree and drill into a branch's changes. |
| `gbs -g` | Browse and check out local branches using a tree view. |
| `gbs -s` / `gbscode -s` | Start with the picker stacked above the preview; Ctrl-S toggles. |
| `gsadd` | Interactively stage or unstage changed files. |
| `detach_worktree` | Select one or more worktrees and detach their HEADs. |
| `gdn` | List paths changed in main..HEAD. |
| `gtree` / `gtreec` | Print or copy the local Git branch tree. |
| `restack-cmds --no-push` | Print descendant branches and commands to restack them. |
| `fze` / `fze --ref main` | Explore the filesystem or a committed Git tree. |
| `fzcommits [path/to/file]` | Browse a file's Git history and open snapshots or diffs. Ctrl-S toggles picker layout; Ctrl-R toggles diff style. |
| `fzpr` / `fzgl` | Browse pull requests. `fzpr` detects GitHub and GitLab from origin and falls back to Stash. Override with `FZ_PR_PROVIDER`. |

Run `fzcommits` without a path to search commits reachable from HEAD. Enter opens the selected commit against its first parent (an empty tree for the initial commit). From any change list, Ctrl-F follows the selected path back from the comparison’s right side or HEAD for local changes. Ctrl-G in file history opens the entire highlighted commit. Esc returns one layer after resetting any layout overrides. Ctrl-N toggles the nested trail. Use `--no-breadcrumbs` to start with it hidden.

In the interactive pickers, the on-screen legend shows available shortcuts. In gscode, press Ctrl-L for the full shortcut guide.

## Compiled tools (experimental)

The Rust implementation in [compiled/](compiled/) supports the shared Git, filesystem, worktree, and pull-request pickers with a shared terminal UI, native Git reads, cached asynchronous previews and syntax-highlighted diffs.

Build it from the repository root with Rust 1.95 or newer and the platform linker. The Git and syntax-highlighting dependencies are pure Rust.

```sh
make build
```

Run `make check` for formatting, linting, and tests, or `make lint` and `make test` separately. Use `make fmt` to apply Rust formatting.

The executable is built at `compiled/target/release/fz`. After sourcing `source_all`, you can run the compiled tools as `fz` subcommands:

```sh
fz gscode
fz gscode -s -c main..HEAD
fz gbscode
fz fze --ref main
fz gtree
fz gsadd
fz detach_worktree
fz fzpr
```

### Use the original command names for the compiled tools

`source_all` already puts the Unix-style tools on PATH under names such as `gscode`, `gbs`, `gbscode`, and `fze`. To keep those same names and run the compiled implementation instead, source [source_compiled_dotfiles_overrides](source_compiled_dotfiles_overrides) **after** `source_all`:

```sh
source "$HOME/code/dotfiles/source_all"
source "$HOME/code/dotfiles/source_compiled_dotfiles_overrides"
```

With only the first line, `gscode`, `gbs`, `gbscode`, `fze`, `gdn`, `fzcommits`, `restack-cmds`, `gsadd`, `gtree`, `gtreec`, `detach_worktree`, and `fzpr` run the Unix-style tools. With both lines, those same names run the compiled binary. Commands that exist only in the Unix toolkit stay available either way.

The override script creates `compiled/target/bin` symlinks and puts that directory first on PATH. Comment out the override line and open a new shell to return to the Unix-style tools. Use `command -v gscode` to see which implementation the current shell will run.

Rebuild with the same Cargo command after updating the repository. The next sourced override refreshes the symlinks. If the release binary is missing, the override prints the build command and leaves PATH unchanged.

### Profile the Unix and compiled tools

[profile_pickers](profile_pickers) times both implementations against the same repository. It launches each command by absolute path, so a sourced override does not change the comparison. Interactive pickers run in a PTY; batch commands are timed as ordinary processes.

```sh
uv run --script "$DOTFILES_DIR/profile_pickers" --repo /path/to/large-repo
uv run --script "$DOTFILES_DIR/profile_pickers" --repo /path/to/large-repo --suite pickers --json /tmp/picker-profile.json
```

The default suite covers `gscode`, `gscode -b <base>`, `gscode -s -c <base>..HEAD`, `gbs`, `gbs -g`, `gbscode`, `gdn`, `gtree`, and `restack-cmds --no-push`. `<base>` is `main` when that ref exists, otherwise `master`, `origin/HEAD`, or `HEAD`. Use `--list` to see every scenario, `--suite all` to include `gsadd` and `fze`, `--timeout` for slow repositories, and `--impl compiled` or `--impl legacy` to measure one side. Progress lines go to stderr; the comparison table goes to stdout. Successful commands that exit before opening a picker are reported as `empty` with elapsed time; readiness and settling times apply only to runs that opened a picker.

The compiled tools' Git reads, fuzzy selection and preview rendering are in-process. Gitoxide provides Git access, and Syntactic provides TextMate highlighting. Git mutations use the Git executable, editor actions use `code`, clipboard writes stay in the Rust binary, and pull-request reads use the GitHub, GitLab, and Stash REST APIs.

See the [compiled tool README](compiled/README.md) for the complete command list, keyboard shortcuts, architecture, and current compatibility details.
