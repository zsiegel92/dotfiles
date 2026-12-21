//! Load only the selected language and its transitive grammar dependencies.
use std::{collections::HashSet, sync::Arc};
use syntactic::{Grammar, Registry};
use zlib_rs::{decompress_slice, InflateConfig, ReturnCode};

struct Asset {
    scope: &'static str,
    json: bool,
    start: usize,
    end: usize,
    raw_len: usize,
    inject_to: &'static [&'static str],
    dependencies: &'static [usize],
}
include!(concat!(env!("OUT_DIR"), "/grammar_index.rs"));
const DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/grammar_data.zlib"));

pub struct GrammarPack {
    registry: Registry,
    loaded: HashSet<usize>,
}

impl Default for GrammarPack {
    fn default() -> Self {
        let mut registry = Registry::new();
        // Match the upstream injection registration order, regardless of the
        // order users visit languages in the preview.
        for asset in ASSETS {
            for target in asset.inject_to {
                registry.inject(asset.scope, target);
            }
        }
        Self {
            registry,
            loaded: HashSet::new(),
        }
    }
}

impl GrammarPack {
    pub fn grammar(&mut self, scope: &str) -> Option<Arc<Grammar>> {
        let index = ASSETS.iter().position(|asset| asset.scope == scope)?;
        self.load(index).ok()?;
        self.registry.grammar(scope).ok()
    }

    fn load(&mut self, index: usize) -> anyhow::Result<()> {
        if !self.loaded.insert(index) {
            return Ok(());
        }
        let asset = &ASSETS[index];
        let mut bytes = vec![0; asset.raw_len];
        let (source, result) = decompress_slice(
            &mut bytes,
            &DATA[asset.start..asset.end],
            InflateConfig::default(),
        );
        anyhow::ensure!(
            result == ReturnCode::Ok && source.len() == asset.raw_len,
            "invalid bundled grammar"
        );
        let source = std::str::from_utf8(source)?;
        if asset.json {
            self.registry.add_json(source)?;
        } else {
            self.registry.add_plist(source)?;
        }
        for &dependency in asset.dependencies {
            self.load(dependency)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syntactic::Tokenizer;

    // Compare the exact scopes produced by lazy-loaded grammars against
    // the upstream full registry, including injections and nested languages.
    #[test]
    fn lazy_grammars_match_bundled_registry() {
        let full = Registry::bundled();
        let cases = [
            ("source.rust", "fn main() { let s = \"hello\"; println!(\"{}\", s); }"),
            ("source.ts", "/** Explanation with `code` */\nconst x: number = 4;\nconst q = gql`query { user { id } }`;"),
            ("source.tsx", "export const App = () => <div className=\"card\">{value}</div>;"),
            ("source.python", "def example():\n    return f\"item {42}\""),
            ("source.shell", "for name in \"$@\"; do\n  printf '%s\\n' \"$name\"\ndone"),
            ("source.toml", "[package]\nname = \"fz\"\nversion = \"1.0\""),
            ("text.html.markdown", "# Heading\n\n```rust\nlet x = 42;\n```"),
            ("text.html.basic", "<script>const x = \"hello\";</script>"),
        ];
        for (scope, source) in cases {
            let mut lazy = Tokenizer::new(GrammarPack::default().grammar(scope).expect(scope));
            let mut eager = Tokenizer::new(full.grammar(scope).expect(scope));
            let (mut a, mut b) = (None, None);
            for line in source.lines() {
                let expected = eager.tokenize_line(line, b.as_ref());
                let actual = lazy.tokenize_line(line, a.as_ref());
                assert_eq!(actual.tokens, expected.tokens, "grammar {scope}: {line}");
                a = Some(actual.state);
                b = Some(expected.state);
            }
        }
    }
}
