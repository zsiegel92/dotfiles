//! Line-oriented diff shared by statistics and preview rendering.
use imara_diff::{Algorithm, Diff, Hunk, InternedInput};
use std::ops::Range;

pub struct TextDiff<'a> {
    pub old: Vec<&'a [u8]>,
    pub new: Vec<&'a [u8]>,
    pub changes: Vec<Hunk>,
}

pub fn stats(old: &[u8], new: &[u8]) -> Option<(usize, usize)> {
    if binary(old) || binary(new) {
        return None;
    }
    let input = InternedInput::new(old, new);
    let diff = Diff::compute(Algorithm::Myers, &input);
    Some((
        diff.count_additions() as usize,
        diff.count_removals() as usize,
    ))
}

fn binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|&b| b == 0)
}

impl<'a> TextDiff<'a> {
    pub fn new(old: &'a [u8], new: &'a [u8]) -> Option<Self> {
        if binary(old) || binary(new) {
            return None;
        }
        let input = InternedInput::new(old, new);
        let mut diff = Diff::compute(Algorithm::Myers, &input);
        diff.postprocess_lines(&input);
        Some(Self {
            old: old.split_inclusive(|&b| b == b'\n').collect(),
            new: new.split_inclusive(|&b| b == b'\n').collect(),
            changes: diff.hunks().collect(),
        })
    }

    /// Group edits whose three context lines overlap, matching unified diff semantics.
    pub fn groups(&self) -> Vec<(Range<usize>, Range<u32>, Range<u32>)> {
        let mut groups = Vec::new();
        let mut first = 0;
        while first < self.changes.len() {
            let mut last = first;
            while last + 1 < self.changes.len()
                && self.changes[last + 1]
                    .before
                    .start
                    .saturating_sub(self.changes[last].before.end)
                    <= 6
            {
                last += 1;
            }
            let a = &self.changes[first];
            let b = &self.changes[last];
            groups.push((
                first..last + 1,
                a.before.start.saturating_sub(3)..(b.before.end + 3).min(self.old.len() as u32),
                a.after.start.saturating_sub(3)..(b.after.end + 3).min(self.new.len() as u32),
            ));
            first = last + 1;
        }
        groups
    }
}
