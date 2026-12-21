//! Parse source lines with bundled TextMate grammars, retaining hunk context.
use crate::grammar_pack::GrammarPack;
use crate::{preview::clean, theme};
use ratatui::text::Span;
use std::{cell::RefCell, collections::HashMap, ops::Range, path::Path};
use syntactic::{Languages, Tokenizer, HIGHLIGHT_NAMES};

pub type CodeLine = Vec<Span<'static>>;

pub fn clean_code(text: &str) -> String {
    clean(&text.replace('\t', "    "))
}
pub fn plain(text: &str) -> CodeLine {
    vec![Span::raw(clean_code(text))]
}

pub struct Highlighter {
    registry: RefCell<GrammarPack>,
    languages: Languages,
    styles: syntactic::Highlighter,
    tokenizers: RefCell<HashMap<String, Tokenizer>>,
}

impl Highlighter {
    pub fn new() -> Self {
        Self {
            registry: RefCell::new(GrammarPack::default()),
            languages: Languages::builtin(),
            styles: syntactic::Highlighter::new(HIGHLIGHT_NAMES),
            tokenizers: RefCell::new(HashMap::new()),
        }
    }

    fn scan(
        &self,
        path: &Path,
        source: &str,
        selected: impl Iterator<Item = usize>,
    ) -> Vec<(usize, CodeLine)> {
        let first = source.lines().next().unwrap_or("");
        let language = self.languages.detect(path, first).or_else(|| {
            let extension =
                shebang_extension(first).or_else(|| match path.extension()?.to_str()? {
                    "mojo" => Some("py"),
                    "zsh" => Some("sh"),
                    _ => None,
                })?;
            self.languages.detect(format!("file.{extension}"), first)
        });
        let mut tokenizers = self.tokenizers.borrow_mut();
        let mut tokenizer = language
            .and_then(|lang| lang.scope.as_deref())
            .and_then(|scope| match tokenizers.entry(scope.to_owned()) {
                std::collections::hash_map::Entry::Occupied(entry) => Some(entry.into_mut()),
                std::collections::hash_map::Entry::Vacant(entry) => self
                    .registry
                    .borrow_mut()
                    .grammar(scope)
                    .map(|grammar| entry.insert(Tokenizer::new(grammar))),
            });
        let mut state = None;
        let mut wanted = selected.peekable();
        let mut result = Vec::new();
        for (i, line) in source.lines().enumerate() {
            let number = i + 1;
            while wanted.peek().is_some_and(|&next| next < number) {
                wanted.next();
            }
            let Some(&next) = wanted.peek() else {
                break;
            };
            if next != number {
                if let Some(tokenizer) = tokenizer.as_mut() {
                    state = Some(tokenizer.advance_line(line, state.as_ref()));
                }
                continue;
            }
            wanted.next();
            let tokens = tokenizer.as_mut().map(|tokenizer| {
                let tokenized = tokenizer.tokenize_line(line, state.as_ref());
                state = Some(tokenized.state);
                tokenized.tokens
            });
            let spans = match tokens {
                Some(tokens) => {
                    let mut spans = Vec::new();
                    let mut offset = 0;
                    for token in tokens {
                        if token.start > offset {
                            spans.push(Span::raw(clean_code(&line[offset..token.start])));
                        }
                        let style = self
                            .styles
                            .highlight(&token.scopes)
                            .map(|index| theme::syntax(HIGHLIGHT_NAMES[index]))
                            .unwrap_or_default();
                        if let Some(text) = line.get(token.start..token.end) {
                            spans.push(Span::styled(clean_code(text), style));
                        }
                        offset = token.end;
                    }
                    if offset < line.len() {
                        spans.push(Span::raw(clean_code(&line[offset..])));
                    }
                    spans
                }
                None => plain(line),
            };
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
