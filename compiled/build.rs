//! Package upstream TextMate definitions as independently compressed assets.
use std::{collections::HashSet, env, fmt::Write, fs, path::PathBuf};
use syntactic_grammars::{Format, BUNDLED};
use zlib_rs::{compress_bound, compress_slice, DeflateConfig, ReturnCode};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut data = Vec::new();
    let mut index = String::from("const ASSETS: &[Asset] = &[\n");
    for grammar in BUNDLED {
        let bytes = grammar.source.as_bytes();
        let mut compressed = vec![0; compress_bound(bytes.len())];
        let (compressed, result) =
            compress_slice(&mut compressed, bytes, DeflateConfig::best_speed());
        assert_eq!(result, ReturnCode::Ok);
        let start = data.len();
        data.extend_from_slice(compressed);
        let includes = grammar_includes(grammar);
        let dependencies = BUNDLED
            .iter()
            .enumerate()
            .filter(|(_, other)| {
                other.scope != grammar.scope
                    && (includes.contains(other.scope) || other.inject_to.contains(&grammar.scope))
            })
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        writeln!(index, "Asset {{ scope: {:?}, json: {}, start: {start}, end: {}, raw_len: {}, inject_to: &{:?}, dependencies: &{:?} }},",
            grammar.scope, matches!(grammar.format, Format::Json), data.len(), bytes.len(), grammar.inject_to, dependencies).unwrap();
    }
    index.push_str("];");
    fs::write(dir.join("grammar_data.zlib"), data).unwrap();
    fs::write(dir.join("grammar_index.rs"), index).unwrap();
}

fn grammar_includes(grammar: &syntactic_grammars::Bundled) -> HashSet<String> {
    fn json_includes(value: &serde_json::Value, includes: &mut HashSet<String>) {
        match value {
            serde_json::Value::Object(fields) => {
                if let Some(include) = fields.get("include").and_then(serde_json::Value::as_str) {
                    includes.insert(include.split('#').next().unwrap().to_owned());
                }
                for value in fields.values() {
                    json_includes(value, includes);
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    json_includes(value, includes);
                }
            }
            _ => {}
        }
    }
    let mut includes = HashSet::new();
    match grammar.format {
        Format::Json => json_includes(
            &serde_json::from_str(grammar.source).expect("valid grammar JSON"),
            &mut includes,
        ),
        Format::Plist => {
            // Bundled plist dictionaries represent an include as a key and
            // an adjacent string; scope identifiers contain no XML escapes.
            for rest in grammar.source.split("<key>include</key>").skip(1) {
                if let Some(value) = rest
                    .trim_start()
                    .strip_prefix("<string>")
                    .and_then(|text| text.split("</string>").next())
                {
                    includes.insert(value.split('#').next().unwrap().to_owned());
                }
            }
        }
    }
    includes
}
