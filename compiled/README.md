# fz V0

An experimental native implementation of the dotfiles Git, filesystem, worktree, and pull-request pickers. The commands share one executable and one terminal UI. The shell versions in `bin/` are the reference implementation.

## Try it

Build with Rust 1.95 or newer and the platform linker. Gitoxide, Imara Diff, Syntactic and the compression backend are pure Rust. On macOS the system linker and SDK come with Xcode Command Line Tools.

```sh
make build
./compiled/target/release/fz gbscode
./compiled/target/release/fz gscode -s -c main..HEAD
./compiled/target/release/fz fze --ref main
```

The executable also recognizes the original command names when invoked through symlinks. After building, `source_all` still provides the Unix-style tools under those names. Source the override after `source_all` to keep the same names and run the compiled implementation instead:

```sh
source "$PWD/source_all"
source "$PWD/source_compiled_dotfiles_overrides"
```

Comment out the override line and open a new shell to return to the Unix-style commands. See the [root README](../README.md) for the same setup and for the `profile_pickers` comparison tool.

## Workflows

| Command | V0 functionality |
| --- | --- |
| `gscode [-s] [--layout auto/top/left] [--diff-style inline/side-by-side] [-b REF \| -g \| -c A..B] [query]` | Working-tree, branch, nearest-parent, and explicit two- or three-dot comparisons. Filename/content queries, status filters, unified and side-by-side previews, editor actions, directory drill-down, diff pager, and keyboard help. |
| `gbs [-s] [-g \| -f \| -h \| -y] [-a] [query]` | Local branch picker, nearest-parent tree, DAG and commit-graph layouts, switch-and-stay, copy branch/range, layout toggle, and pull-request action. |
| `gbscode [gbs options] [--diff-style inline/side-by-side] [query]` | Branch picker with nested side-by-side changed-file view. A dirty worktree row opens unstaged changes. Returning restores the previous branch selection and query. |
| `fze [--ref REF] [--start DIR] [root-or-file]` | Filesystem or committed tree explorer. A file path starts with that file selected. Esc goes up even past the starting folder. Directory navigation, recursion, filename/date sorting, file and directory previews, copy and editor actions. |
| `gdn` | Changed paths in main..HEAD. |
| `fzcommits [FILE] [--checkout] [-s] [--diff-style inline/side-by-side]` | File history, unified/side-by-side previews, open committed snapshots, parent diff, optional guarded restore. |
| `restack-cmds [--no-push]` | Print the inferred descendant tree and restack commands. |
| `gtree` / `gtreec` | Print the same local branch tree as gbs -g, or copy it to the clipboard. |
| `gsadd [query]` | Stage picker with staged files preselected, Tab toggling and Ctrl-A selection. Apply or cancel with the original keys. |
| `detach_worktree [query]` | Worktree picker with Tab multi-select. Enter detaches every selected attached worktree. Attached and detached rows are colored differently. |
| `fzpr [-s] [-g] [query]` | Current-repository pull requests in list or stacked-tree view. Open in a browser, check out, copy the source branch, drill into branch-vs-parent changes, and inspect files with comments. Detects GitHub and GitLab from origin and falls back to Stash. |

Run `fzcommits` without a path to search commits reachable from HEAD. Enter opens the selected commit against its first parent (an empty tree for the initial commit). From any change list, Ctrl-F follows the selected path back from the comparison’s right side or HEAD for local changes. Ctrl-G in file history opens the entire highlighted commit. Esc returns one layer after resetting any layout overrides. Ctrl-N toggles the nested trail. Use `--no-breadcrumbs` to start with it hidden.

The pickers share Ctrl-letter shortcuts. Alt-Enter works for open/switch-and-stay, as does Ctrl-Enter when the terminal sends a distinct modified Enter event. Ctrl-J and Ctrl-K resize the selector in every picker. Arrow and modified-arrow navigation, Esc and Ctrl-C work within the nested screens.

## Layout and colors

In gscode, the picker sits to the left of the preview by default, and diffs are inline so the two panes stay readable. `-s` / Ctrl-S stacks the picker above the preview; that layout defaults to side-by-side diffs. Narrow terminals use the stacked layout automatically. `gbs`, `gbscode`, and `fzpr` use the same `-s` / Ctrl-S layout toggle. On those screens Ctrl-R still moves the picker between top and left.

- Ctrl-S toggles whether the picker is beside the preview or stacked above it. Diff style follows the default pairing unless it has been inverted.
- Ctrl-R toggles inline vs side-by-side diffs on gscode, fzcommits, and comment views. After that, Ctrl-S keeps the opposite pairing from the default.
- Ctrl-J and Ctrl-K resize the picker.
- `--layout auto|top|left` selects the initial placement.
- `--diff-style inline|side-by-side` selects the initial diff style for the starting layout.

The shared terminal palette in `src/theme.rs` defines prompt, legend, status, line-count, border, selection, match-highlight and diff styles. The high-contrast syntax scope palette is configured in the same module. Interactive output explicitly enables ANSI colors, like the original forced-color previews. The terminal still controls the font.

Typing in the search bar highlights the matched characters in the picker list. `gscode` and `fzcommits` rank matches by Nucleo's fzf-compatible score. Branch, explorer, and staging lists keep their original order, matching the `--no-sort` behavior of those tools.

Syntactic uses bundled VS Code-compatible TextMate grammars selected from the filename, extension or first line (including env-based shebangs such as `uv run --script`). Closely related grammars cover extensions such as TypeScript and Mojo when a dedicated grammar is unavailable. Both sides of a diff use syntax context from their own file version, including lines before the visible hunks. Unified and side-by-side modes share the same token colors. Diffs show each changed block with a short heading, line numbers, and a few surrounding context lines. Additions and removals get distinct background colors while preserving the token colors.

## Architecture

Rust gives us ownership of the repository data, the terminal event loop, and the preview display. Gitoxide provides object storage, index and worktree reads, revision resolution and tree walking; Imara Diff computes line changes. Ratatui and Crossterm provide terminal rendering and input. Nucleo supplies fzf-compatible fuzzy matching, ranking, and the character indices used to highlight matches in the picker list. Syntactic supplies line-by-line TextMate parsing, with Rexty for regular expressions. A build script compresses the upstream grammar collection and generates its dependency index for lazy loading.

```
cli.rs                     command flags and initial screen construction
repo.rs                    typed Git sources, comparisons, ancestry and history
fuzzy.rs                   fzf-style query parsing, scoring and match indices
screens.rs                 typed entries, screen modes, filtering and navigation data
actions.rs                 keyboard handlers and external app integration
preview.rs                 background preview worker, styled diff rows and wrapping
highlight.rs               language inference and syntax parsing
grammar_pack.rs            lazy decompression and grammar dependency loading
text_diff.rs               native line diff and context grouping
bench.rs                   headless performance harness
theme.rs                   shared semantic palette and syntax theme
view.rs                    picker layout and themed rendering
ui.rs                      terminal loop, screen stack and preview cache
```

The central abstraction is a comparison of typed sources (commit OID, index, worktree, or empty tree). A file change, branch parent preview, and file-history entry can all use the same comparison and preview APIs without serializing records to shell commands. Paths remain PathBuf values throughout the picker.

A branch ancestry scan caches decoded commit parent lists across all branches. Branch views and restack planning use the same inferred parents. File history compares cached tree-entry identities before requesting a patch. The explorer caches commit-history dates by OID, and filename/content filtering retains file contents for subsequent keystrokes.

The UI owns a screen stack, so drill-down and help require neither a new terminal process nor reconstructing the parent's picker state. The preview worker owns its own Gitoxide handle and shares an immutable comparison-summary cache with the UI repository handle. It processes the focused item first and opportunistically preloads neighboring items. New requests supersede queued work. A bounded LRU stores preview rows, and generation numbers prevent stale worktree results from being applied after a refresh. Committed previews survive view refreshes. Syntax parsing is performed by the worker, and only visible hunk source lines become owned syntax spans. The UI caches the current reflowed preview by width and diff mode, and draws only the visible physical rows during scrolling.

There is no fzf, jq, bat, delta, Hunk, Python, or shell process in the read/preview pipeline. The release binary includes the compressed grammar collection and links to OS-provided libraries.

Dirty-file listing always uses Gitoxide's in-process status scan, regardless of `core.fsmonitor`, `core.untrackedCache`, `FZ_FSMONITOR`, or `FZ_UNTRACKED_CACHE`. The Unix-style pickers support Git's status caches separately.

## Current boundaries

- Git mutations (checkout, stage/reset, restore, and detach) use the existing Git executable. This deliberately retains Git's handling of checkout safety, index locking, clean filters, hooks, and unusual worktrees. Staging multiple operations still has the same separate reset/add failure boundary as the legacy tool.
- Worktree listing uses Gitoxide. Clipboard writes use the OS clipboard from the Rust binary. Pull-request listing, comments, and branch lookup use the published GitHub, GitLab, and Bitbucket Server REST APIs through one host interface.
- VS Code and the browser remain external application launches. Snapshots written for editors have unique temporary directories and are retained because VS Code can read them after the picker exits.
- Preview rendering has syntax highlighting, diff backgrounds, side-by-side pairing, hunk headings, line numbers, context-only diffs, and physical-row wrapping. Richer changeset navigation and custom fzf options remain future work. Query matching supports fzf's common operators (`'`, `^`, `$`, `!`, and `|`) and highlights matched characters. The branch graph renderer uses native commit lanes and branch tips, with simplified connector rendering.
- Initial list generation, large history/date scans and the first content search still execute synchronously. Previews run asynchronously with a loading indicator and adjacent-item prefetch. Large repositories need further profiling, bounded preview memory by byte size, cancellable list loading, and more granular cache invalidation.
- Gitoxide is a separate Git implementation. Test additional repository formats, shallow/partial repositories, worktree changes during a session, renames, binary files, submodules, and special filenames before retiring the existing commands.

## Verification

```sh
make check
```

Run verification from the repository root. Use `make fmt` to format Rust code, `make fmt-check` to check formatting, and `make lint` to run Clippy. `make test` runs all three test suites, also available individually as `make test-rust`, `make test-smoke`, and `make test-shell`. The Unix PTY runner runs isolated test groups concurrently. Run `uv run --script compiled/tests/profile.py` separately to profile the pickers.

The smoke test uses a throwaway repository and a real PTY with a terminal parser. It exercises the compiled commands, verifies returning from a nested picker, stages an untracked file, switches branches, and checks that restoring a dirty file is blocked. It verifies the gtree output and clipboard payload through a test clipboard file, checks actual PTY screen coordinates for layout changes, inspects ANSI foreground and background colors for syntax and diff rendering, and checks that typed query characters are highlighted in the picker list.

A small warm-process benchmark on the development Mac used this repository. Each command was run seven times after one warm-up. Both output pairs matched exactly.

| Command | Legacy median | Compiled median |
| --- | ---: | ---: |
| gdn | 8.52 ms | 3.76 ms |
| restack-cmds --no-push | 82.63 ms | 4.93 ms |

These numbers include process startup and are specific to this repository. To compare the Unix-style and compiled tools on another checkout, including a large multi-branch repository, run the profiler from the repository root. It invokes both implementations by absolute path, so a sourced override does not change the comparison:

```sh
uv run --script ../profile_pickers --repo /path/to/repo --json /tmp/picker-profile.json
```

See [BENCHMARKS.md](BENCHMARKS.md) for the measured backend and release-profile experiments.

### Shared picker controls

| Key | CLI flag | Action |
| --- | --- | --- |
| Ctrl-E | `--refresh` | Reload the source and preview, preserving the selected item when available. |
| Ctrl-L | `--shortcuts` | Open the searchable shortcut guide. |
| Ctrl-V | `--hide-legend` | Cycle through hidden legend, compact legend and searchable commands. |
| Ctrl-S | `-s` | Toggle picker layout. In fze, Ctrl-R cycles sort order. |
| Ctrl-X | | Copy the focused branch, path, commit ID or command. Ctrl-B copies the comparison range in gbs and gbscode. |
| Ctrl-J | `--shrink-selector` | Decrease selector size by 5%. |
| Ctrl-K | `--grow-selector` | Increase selector size by 5%. |

Ctrl-U clears the query. In gscode, Option-Up jumps to the first match and Option-Down jumps to the last. Shift-Up/Down scrolls the preview. The initial file order is descending diff size, and a filename query ranks fuzzy matches. Branch rows use `*` for the current checkout and `×` for another worktree's checkout.

Global shortcut metadata lives in `src/shortcuts.rs`. The shared styled wrapping renderer is `view::wrap_spans`, and the inline diff palette is defined in `theme::inline_diff`. The thresholds in `text_diff.rs` limit intra-line highlighting to pairs with at least 65% shared non-whitespace graphemes and at most two contiguous edit groups.

Ctrl-W in gbs and gbscode opens the selected branch's pull request. Set `FZ_PR_PROVIDER` to `github`, `gitlab`, or `stash` (Bitbucket Server/Data Center). By default, `fzpr` detects GitHub and GitLab from origin and falls back to Stash. For Ctrl-W, the default infers the provider from the origin host and otherwise uses GitLab. GitHub, GitLab, and Stash reads use each host's published REST API. GitHub authenticates with `GH_TOKEN` or `GITHUB_TOKEN`, then `gh auth token` if those are unset. GitLab authenticates with `GITLAB_TOKEN` or `GITLAB_ACCESS_TOKEN`. Stash optionally authenticates with `FZ_STASH_TOKEN`. PR file comparisons use the merge base of the declared target and the source branch, preferring fetched `origin` refs and falling back to local branches. Browser-based branch-filtered lists are available as a fallback. For self-hosted instances use `FZ_GITHUB_URL`, `FZ_GITLAB_URL`, or `FZ_STASH_URL` (the web server base URL including any context path). For Stash, `FZ_STASH_PROJECT` and `FZ_STASH_REPO` override the project key and repository slug inferred from origin.

### Open VS Code at the preview location

Enter and Alt-Enter pass the first visible source line to VS Code's
`--goto` option. This also handles wrapped preview rows, side-by-side diffs,
and file history. When a committed preview differs from the working tree,
fz translates the line to the target version on a best-effort basis.

Ctrl-D passes the corresponding source locations on both sides using
`code --diff --goto`. VS Code may discard those selections when constructing
the diff editor, so this is best-effort.
