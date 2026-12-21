# Compiled backend and profile measurements

These numbers were measured on the development Mac after the pure-Rust rewrite. Unless noted otherwise, they are warm-cache medians from five runs of `compiled/tests/bench.py`.

## Chosen stack

| Concern | Choice | Why |
| --- | --- | --- |
| Git reads | Gitoxide (`gix`) | In-process, pure Rust, and faster than the previous libgit2 path on the large repository. |
| Diff | `gix-imara-diff` | Pure Rust line diffs shared by statistics and previews. |
| Highlighting | Syntactic + Rexty | VS Code-compatible TextMate grammars, incremental line parsing, and much faster previews than Syntect's pure-Rust regex backend. |
| Fuzzy matching | `nucleo-matcher` | Same scoring family as fzf, Unicode-aware, and returns the character indices used for match highlighting. |
| Release profile | `opt-level = 1`, with Syntactic, Rexty and Nucleo at `opt-level = 3` | Runtime on the measured workloads matched higher optimization levels, while cold and incremental builds stayed cheaper. |

The release binary is about 10 MB, including the compressed grammar pack, and links only to macOS libraries (`libiconv`, `libSystem`). Cargo no longer builds libgit2 or Oniguruma.

## Highlighting and Git backends

`compiled/tests/bench.py` times branch listing, a `HEAD~10..HEAD` path/stat scan, dirty status, and syntax-highlighted previews for up to six changed source files.

| Repository | Backend | Dirty status | Diff previews | File previews | Total |
| --- | --- | ---: | ---: | ---: | ---: |
| this repo | libgit2 + Syntect/Oniguruma | 0.82 ms | 30.1 ms | 28.0 ms | 70.4 ms |
| this repo | Gitoxide + Syntect fancy-regex | 0.82 ms | 180.8 ms | 97.0 ms | 292.3 ms |
| this repo | Gitoxide + Syntactic | 0.81 ms | 40.8 ms | 7.9 ms | 61.0 ms |
| `../current-ai` | libgit2 + Syntect/Oniguruma | 37.1 ms | 42.5 ms | 106.2 ms | 274.1 ms |
| `../current-ai` | Gitoxide + Syntect fancy-regex | 20.7 ms | 705.0 ms | 1213.8 ms | 2014.3 ms |
| `../current-ai` | Gitoxide + Syntactic | 21.5 ms | 54.6 ms | 71.6 ms | 207.6 ms |
| `../groupthere` | libgit2 + Syntect/Oniguruma | 2.48 ms | 3.13 ms | 0.60 ms | 32.4 ms |
| `../groupthere` | Gitoxide + Syntect fancy-regex | 1.78 ms | 37.7 ms | 1.76 ms | 59.1 ms |
| `../groupthere` | Gitoxide + Syntactic | 1.85 ms | 27.4 ms | 0.20 ms | 49.4 ms |

On `../current-ai`, a warm `git status --porcelain=v1 -uall` took about 35 ms. The first uncached status scan of that repository is slower for every backend: Gitoxide was previously measured around 100 ms, and libgit2 around 500 ms.

Syntactic's first preview of a language pays grammar decompression and regex compilation. Later previews reuse the loaded tokenizer. Grammar assets are stored compressed and only the selected language plus its dependencies are loaded.

Syntect with Oniguruma can still win on some smaller preview sets, as `../groupthere` shows, but it needs a C compiler. Among the pure-Rust highlighters, Syntactic was consistently faster than Syntect's fancy-regex backend and produced the TextMate highlighting used by the smoke tests.

## Compile profiles

Cold release builds used a fresh target directory. Incremental builds changed one palette constant. The runtime column is a three-run `../current-ai` total taken immediately after those builds.

| Profile | Cold build | Incremental rebuild | Binary | `../current-ai` total |
| --- | ---: | ---: | ---: | ---: |
| `opt-level = 1` plus selected packages at 3 | 11.3 s | 0.92 s | 10 MB | 293 ms |
| `opt-level = 2` | 13.8 s | 1.15 s | 9.5 MB | 290 ms |
| `opt-level = 3` | 14.5 s | 1.01 s | 9.6 MB | 288 ms |

Raising the global optimization level did not materially improve the measured repository workloads, so the cheaper `opt-level = 1` profile remains the default. Disabling optimization entirely was previously measured to make Git status dramatically slower, so some optimization is still required.

The previous libgit2/Syntect release build was smaller and slightly faster to compile from scratch, but it needed a C compiler.

## Command latency

Warm medians on this repository, seven runs after one warm-up. Outputs matched the legacy scripts.

| Command | Legacy | Compiled |
| --- | ---: | ---: |
| `gdn` | 8.52 ms | 3.76 ms |
| `restack-cmds --no-push` | 82.63 ms | 4.93 ms |
