//! Syntax parsing runs in the preview worker, retaining actual source context
//! for either side of a diff. Only requested source lines become owned spans.
use crate::{preview::clean, theme};
use ratatui::text::Span;
use std::{collections::HashMap, ops::Range, path::Path};
use syntect::{
    easy::HighlightLines,
    highlighting::{Color, Theme},
    parsing::SyntaxSet,
    util::LinesWithEndings,
};

pub type CodeLine = Vec<Span<'static>>;

pub fn clean_code(text: &str) -> String {
    clean(&text.replace('\t', "    "))
}

pub fn plain(text: &str) -> CodeLine {
    vec![Span::raw(clean_code(text))]
}

pub struct Highlighter {
    syntaxes: SyntaxSet,
    theme: Theme,
}

impl Highlighter {
    pub fn new() -> Self {
        Self {
            syntaxes: SyntaxSet::load_defaults_newlines(),
            theme: theme::syntax_theme(),
        }
    }

    /// Infer from a filename or extension, falling back to the actual first
    /// line (including shebangs). Never open a path to infer a committed file.
    fn scan(
        &self,
        path: &Path,
        source: &str,
        selected: impl Iterator<Item = usize>,
    ) -> Vec<(usize, CodeLine)> {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let ext = path.extension().and_then(|n| n.to_str()).unwrap_or("");
        let syntax = self
            .syntaxes
            .find_syntax_by_extension(name)
            .or_else(|| self.syntaxes.find_syntax_by_extension(ext))
            .or_else(|| {
                // Use the closest bundled grammar where an ecosystem-specific
                // extension doesn't have its own grammar.
                let related = match ext {
                    "ts" | "tsx" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => "js",
                    "mojo" => "py",
                    "zsh" => "sh",
                    "jsonc" => "json",
                    "mdx" => "md",
                    _ => return None,
                };
                self.syntaxes.find_syntax_by_extension(related)
            })
            .or_else(|| {
                let first = source.lines().next().unwrap_or("");
                shebang_extension(first)
                    .and_then(|extension| self.syntaxes.find_syntax_by_extension(extension))
                    .or_else(|| self.syntaxes.find_syntax_by_first_line(first))
            });
        let mut highlighter = syntax.map(|syntax| HighlightLines::new(syntax, &self.theme));
        let default = self.theme.settings.foreground.unwrap_or(Color::WHITE);
        let mut wanted = selected.peekable();
        let mut result = Vec::new();
        for (i, line) in LinesWithEndings::from(source).enumerate() {
            // Git uses one-based source line numbers.
            let number = i + 1;
            while wanted.peek().is_some_and(|&next| next < number) {
                wanted.next();
            }
            let Some(&next) = wanted.peek() else {
                break;
            };
            // Advance the syntax parser through unchanged lines for context,
            // but avoid allocating owned spans for them.
            let regions = highlighter
                .as_mut()
                .and_then(|highlighter| highlighter.highlight_line(line, &self.syntaxes).ok());
            if next != number {
                continue;
            }
            wanted.next();
            let spans = regions
                .map(|regions| {
                    regions
                        .into_iter()
                        .filter_map(|(style, text)| {
                            let text = text.trim_end_matches(['\r', '\n']);
                            (!text.is_empty()).then(|| {
                                Span::styled(clean_code(text), theme::syntax(style, default))
                            })
                        })
                        .collect()
                })
                .unwrap_or_else(|| plain(line.trim_end_matches(['\r', '\n'])));
            result.push((number, spans));
        }
        result
    }

    pub fn lines(&self, path: &Path, source: &str, last_line: usize) -> Vec<CodeLine> {
        self.scan(path, source, 1..=last_line)
            .into_iter()
            .map(|(_, spans)| spans)
            .collect()
    }

    pub fn hunks(
        &self,
        path: &Path,
        source: &str,
        ranges: Vec<Range<u32>>,
    ) -> HashMap<u32, CodeLine> {
        self.scan(
            path,
            source,
            ranges.into_iter().flatten().map(|number| number as usize),
        )
        .into_iter()
        .map(|(number, spans)| (number as u32, spans))
        .collect()
    }
}

// Grammar first-line patterns don't recognize every env-based interpreter
// invocation. Resolve common wrappers from the snapshot's actual shebang.
fn shebang_extension(first: &str) -> Option<&'static str> {
    let script = first.strip_prefix("#!")?;
    let mut words = script
        .split_whitespace()
        .map(|word| word.rsplit('/').next().unwrap_or(word));
    let interpreter = words.next()?;
    let interpreter = if interpreter == "env" {
        words.find(|word| !word.starts_with('-') && !word.contains('='))?
    } else {
        interpreter
    };
    match interpreter {
        "uv" if words.any(|word| word == "--script") => Some("py"),
        name if name.starts_with("python") || name.starts_with("pypy") => Some("py"),
        "sh" | "bash" | "zsh" | "dash" | "ksh" => Some("sh"),
        "node" | "nodejs" | "bun" | "deno" => Some("js"),
        "ruby" => Some("rb"),
        "perl" => Some("pl"),
        "lua" => Some("lua"),
        _ => None,
    }
}
