# fz V0

An experimental native implementation of the dotfiles Git and filesystem pickers. All eight commands share one executable and one terminal UI. The shell versions in `bin/` are the reference implementation.

## Try it

Build with Rust 1.88 or newer and a C compiler (libgit2 is built with the executable).

```sh
cargo build --release --manifest-path compiled/Cargo.toml
./compiled/target/release/fz gbscode
./compiled/target/release/fz gscode -s -c main..HEAD
./compiled/target/release/fz fze --ref main
```

The executable also recognizes the original command names when invoked through symlinks. To opt into the compiled versions for a shell session, create a directory of symlinks and put it first on PATH.

```sh
mkdir -p /tmp/fz-v0-bin
for cmd in gscode gbs gbscode fze gdn fzcommits restack-cmds gsadd; do
  ln -sf "$PWD/compiled/target/release/fz" "/tmp/fz-v0-bin/$cmd"
done
export PATH="/tmp/fz-v0-bin:$PATH"
```

## Workflows

| Command | V0 functionality |
| --- | --- |
| `gscode [-s] [-b REF \| -g \| -c A..B] [query]` | Working-tree, branch, nearest-parent, and explicit two- or three-dot comparisons. Filename/content queries, status filters, unified and side-by-side previews, editor actions, directory drill-down, diff pager, and keyboard help. |
| `gbs [-g \| -f \| -h \| -y] [-a] [query]` | Local branch picker, nearest-parent tree, DAG and commit-graph layouts, switch-and-stay, copy branch/range, and GitLab MR action. |
| `gbscode [gbs options] [query]` | Branch picker with nested side-by-side changed-file view. Returning restores the previous branch selection and query. |
| `fze [--ref REF] [--start DIR] [root]` | Filesystem or committed tree explorer. Directory navigation, recursion, filename/date sorting, file and directory previews, copy and editor actions. |
| `gdn` | Changed paths in main..HEAD. |
| `fzcommits FILE [--checkout] [-s]` | File history, unified/side-by-side previews, open committed snapshots, parent diff, optional guarded restore. |
| `restack-cmds [--no-push]` | Print the inferred descendant tree and restack commands. |
| `gsadd [query]` | Stage picker with staged files preselected, Tab toggling and Ctrl-A selection. Apply or cancel with the original keys. |

The pickers use the original Ctrl-letter shortcuts. Alt-Enter works for open/switch-and-stay, as does Ctrl-Enter when the terminal sends a distinct modified Enter event. Ctrl-J is the branch switch-and-stay fallback. Arrow and modified-arrow navigation, Esc and Ctrl-C work within the nested screens.

## Architecture

Rust gives us ownership of the repository data, the terminal event loop, and the preview display. Libgit2 provides object storage, index and worktree reads, revision resolution, tree walking, and diff construction. Ratatui and Crossterm provide terminal rendering and input. SkimMatcher supplies fuzzy matching, with a small implementation of common fzf query operators.

```
cli.rs                     command flags and initial screen construction
repo.rs                    typed Git sources, comparisons, ancestry and history
screens.rs                 typed entries, screen modes, filtering and navigation data
actions.rs                 keyboard handlers and external app integration
preview.rs                 background preview worker, diff rows and rendering
ui.rs                      terminal loop, screen stack and preview cache
```

The central abstraction is a comparison of typed sources (commit OID, index, worktree, or empty tree). A file change, branch parent preview, and file-history entry can all use the same comparison and preview APIs without serializing records to shell commands. Paths remain PathBuf values throughout the picker.

A branch ancestry scan caches decoded commit parent lists across all branches. Branch views and restack planning use the same inferred parents. File history compares cached tree-entry identities before requesting a patch. The explorer caches commit-history dates by OID, and filename/content filtering retains file contents for subsequent keystrokes.

The UI owns a screen stack, so drill-down and help require neither a new terminal process nor reconstructing the parent's picker state. The preview worker owns its own libgit2 handle and shares an immutable comparison-summary cache with the UI repository handle. It processes the focused item first and opportunistically preloads neighboring items. New requests supersede queued work. A bounded LRU stores preview rows, and generation numbers prevent stale worktree results from being applied after a refresh. Committed previews survive view refreshes.

There is no fzf, jq, bat, delta, Hunk, Python, or shell process in the read/preview pipeline. The release binary on the development Mac is approximately 2.3 MB and links to OS-provided libraries.

## Current boundaries

- Git mutations (checkout, stage/reset, and restore) use the existing Git executable. This deliberately retains Git's handling of checkout safety, index locking, clean filters, hooks, and unusual worktrees while the native read path is exercised. Replacing these calls safely is a remaining part of full integration. Staging multiple operations still has the same separate reset/add failure boundary as the legacy tool.
- VS Code, pbcopy, and glab remain external application integrations. Snapshots written for editors have unique temporary directories and are retained because VS Code can read them after the picker exits.
- Preview rendering has basic diff colors, side-by-side pairing, line-numbered file previews, and wrapping. Syntax highlighting, exact delta/Hunk rendering, richer changeset navigation, fzf's full extended-query grammar and custom fzf options are future parity work. The branch graph renderer uses native commit lanes and branch tips, with simplified connector rendering.
- Initial list generation, large history/date scans and the first content search still execute synchronously. Previews run asynchronously with a loading indicator and adjacent-item prefetch. Large repositories need further profiling, bounded preview memory by byte size, cancellable list loading, and more granular cache invalidation.
- Libgit2 is a separate Git implementation. Test additional repository formats, shallow/partial repositories, worktree changes during a session, renames, binary files, submodules, and special filenames before retiring the existing commands.

## Verification

```sh
cargo fmt --manifest-path compiled/Cargo.toml --check
cargo clippy --manifest-path compiled/Cargo.toml -- -D warnings
cargo build --release --manifest-path compiled/Cargo.toml
uv run --script compiled/tests/smoke.py compiled/target/release/fz
```

The smoke test uses a throwaway repository and a real PTY with a terminal parser. It exercises all eight commands, verifies returning from a nested picker, stages an untracked file, switches branches, and checks that restoring a dirty file is blocked.

A small warm-process benchmark on the development Mac used a fixture with 21 commits and 20 stacked branches. Each command was run seven times after one warm-up. Both output pairs matched exactly.

| Command | Legacy median | Compiled median |
| --- | ---: | ---: |
| gdn | 8.44 ms | 5.59 ms |
| restack-cmds --no-push | 83.41 ms | 5.13 ms |

These numbers include process startup and are specific to this fixture. Interactive preview latency and memory use on large repositories remain to be measured.
