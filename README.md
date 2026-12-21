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
| `gscode -s` | Start with a side-by-side diff preview. |
| `gscode -b main` | Browse committed changes relative to main. |
| `gbscode` | Browse the branch tree and drill into a branch's changes. |
| `gbs -g` | Browse and check out local branches using a tree view. |
| `gsadd` | Interactively stage or unstage changed files. |
| `gdn` | List paths changed in main..HEAD. |
| `gtree` / `gtreec` | Print or copy the local Git branch tree. |
| `restack-cmds --no-push` | Print descendant branches and commands to restack them. |
| `fze` / `fze --ref main` | Explore the filesystem or a committed Git tree. |
| `fzcommits path/to/file` | Browse a file's Git history and open snapshots or diffs. |
| `fzpr` / `fzgl` | Browse GitHub pull requests or GitLab merge requests. |

In the interactive pickers, the on-screen legend shows available shortcuts. In gscode, press Ctrl-L for the full shortcut guide.

## Compiled tools (experimental)

The Rust implementation in [compiled/](compiled/) supports ten commands with a shared terminal UI, native Git reads, cached asynchronous previews and syntax-highlighted diffs.

Build it with Rust 1.95 or newer and the platform linker. The Git and syntax-highlighting dependencies are pure Rust. Build it after sourcing `source_all`.

```sh
cargo build --release --locked --manifest-path "$DOTFILES_DIR/compiled/Cargo.toml"
```

The executable is built at `compiled/target/release/fz`. Add the following line **after** the `source_all` line in your shell configuration.

```sh
export PATH="$DOTFILES_DIR/compiled/target/release:$PATH"
```

You can then use the new tools as subcommands alongside the original commands.

```sh
fz gscode
fz gscode -s -c main..HEAD
fz gbscode
fz fze --ref main
fz gtree
fz gsadd
```

### Use the original command names for the compiled tools

If you want to invoke the compiled versions directly as `gscode`, `gbs`, etc., create symlinks to the single executable in a generated directory. Run this once after building.

```sh
mkdir -p "$DOTFILES_DIR/compiled/target/bin"
for cmd in gscode gbs gbscode fze gdn fzcommits restack-cmds gsadd gtree gtreec; do
  ln -sf ../release/fz "$DOTFILES_DIR/compiled/target/bin/$cmd"
done
```

Add this line to your shell configuration after sourcing `source_all`.

```sh
export PATH="$DOTFILES_DIR/compiled/target/bin:$DOTFILES_DIR/compiled/target/release:$PATH"
```

The generated command directory takes precedence over the regular scripts for those ten names. The other commands remain available through `source_all`. Use `command -v gscode` to check which version your shell will run.

Rebuild with the same Cargo command after updating the repository. The symlinks will point at the updated binary. If you run `cargo clean`, recreate them after rebuilding.

The compiled tools' Git reads, fuzzy selection and preview rendering are in-process. Gitoxide provides Git access, and Syntactic provides TextMate highlighting. Git mutations use the Git executable, editor and clipboard actions use `code` and `pbcopy`, and GitLab MR actions use `glab`.

See the [compiled tool README](compiled/README.md) for the complete command list, keyboard shortcuts, architecture, and current compatibility details.
