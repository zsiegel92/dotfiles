//! fzf-compatible query matching, scoring, and highlight indices.
use nucleo_matcher::{
    pattern::{Atom, CaseMatching, Normalization},
    Matcher, Utf32Str,
};

#[derive(Default)]
pub struct Engine {
    matcher: Matcher,
    haystack: Vec<char>,
}

impl Engine {
    pub fn score(&mut self, text: &str, query: &str) -> Option<u16> {
        self.evaluate(text, query, false).map(|(score, _)| score)
    }

    pub fn indices(&mut self, text: &str, query: &str) -> Option<Vec<u32>> {
        self.evaluate(text, query, true).map(|(_, indices)| indices)
    }

    fn evaluate(&mut self, text: &str, query: &str, want_indices: bool) -> Option<(u16, Vec<u32>)> {
        let groups = parse_query(query);
        if groups.is_empty() {
            return Some((0, Vec::new()));
        }
        let haystack = Utf32Str::new(text, &mut self.haystack);
        let mut total = 0u16;
        let mut indices = Vec::new();
        for group in groups {
            let mut group_score = None;
            let mut group_indices = Vec::new();
            for atom in group {
                let mut atom_indices = Vec::new();
                let matched = if want_indices {
                    atom.indices(haystack, &mut self.matcher, &mut atom_indices)
                } else {
                    atom.score(haystack, &mut self.matcher)
                };
                if let Some(score) = matched {
                    group_score = Some(score);
                    group_indices = atom_indices;
                    break;
                }
            }
            total = total.saturating_add(group_score?);
            indices.extend(group_indices);
        }
        indices.sort_unstable();
        indices.dedup();
        Some((total, indices))
    }
}

fn parse_query(query: &str) -> Vec<Vec<Atom>> {
    let mut groups = Vec::<Vec<Atom>>::new();
    let mut alternative = false;
    for term in query.split_whitespace() {
        if term == "|" {
            alternative = true;
            continue;
        }
        let atom = Atom::parse(term, CaseMatching::Smart, Normalization::Smart);
        if alternative && !groups.is_empty() {
            groups.last_mut().unwrap().push(atom);
            alternative = false;
        } else {
            groups.push(vec![atom]);
            alternative = false;
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_and_highlights_fzf_queries() {
        let mut engine = Engine::default();
        assert!(engine.score("compiled/src/screens.rs", "scr").is_some());
        assert!(engine.score("compiled/src/screens.rs", "zzz").is_none());
        assert!(
            engine.score("sample.py", "sample").unwrap()
                > engine.score("some_ample.py", "sample").unwrap()
        );
        assert_eq!(engine.indices("sample.py", "smp").unwrap(), vec![0, 2, 3]);
        assert!(engine.score("feature-a", "^feat").is_some());
        assert!(engine.score("feature-a", "^a").is_none());
        assert!(engine.score("sample.py", "'samp").is_some());
        assert!(engine.score("sample.py", "!zzz").is_some());
        assert!(engine.score("sample.py", "!sam").is_none());
        assert!(engine.score("alpha", "alp | bet").is_some());
        assert!(engine.score("beta", "alp | bet").is_some());
        assert!(engine.score("gamma", "alp | bet").is_none());
    }
}
