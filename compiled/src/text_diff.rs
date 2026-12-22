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

    /// Git's default hunk heading: the nearest preceding line that does not
    /// start with whitespace, searched backward from the first displayed line.
    pub fn hunk_label(&self, hunk_start: u32) -> String {
        let mut index = hunk_start as usize;
        while index > 0 {
            index -= 1;
            let line = String::from_utf8_lossy(self.old[index]);
            let line = line.trim_end_matches(['\r', '\n']);
            if !line.is_empty() && !line.starts_with([' ', '\t']) {
                return line.to_owned();
            }
        }
        String::new()
    }
}

/// Mark changed graphemes within an aligned replacement pair, retaining syntax colors.
/// Bounded to ordinary source lines so generated/minified files remain cheap.
pub fn highlight_inline(
    old: &mut crate::highlight::CodeLine,
    new: &mut crate::highlight::CodeLine,
) {
    use unicode_segmentation::UnicodeSegmentation;
    let text = |line: &crate::highlight::CodeLine| {
        line.iter()
            .map(|span| span.content.as_ref())
            .collect::<String>()
    };
    let before = text(old);
    let after = text(new);
    if before.len() + after.len() > 8192 || before.is_empty() || after.is_empty() {
        return;
    }
    let mut input = InternedInput::default();
    input.update_before(before.graphemes(true));
    input.update_after(after.graphemes(true));
    let diff = Diff::compute(Algorithm::Myers, &input);
    let mut left = vec![false; input.before.len()];
    let mut right = vec![false; input.after.len()];
    for hunk in diff.hunks() {
        left[hunk.before.start as usize..hunk.before.end as usize].fill(true);
        right[hunk.after.start as usize..hunk.after.end as usize].fill(true);
    }
    // Completely unrelated lines already have the appropriate whole-line color.
    if left.iter().all(|v| *v) || right.iter().all(|v| *v) {
        return;
    }
    fn apply(line: &mut crate::highlight::CodeLine, marks: &[bool], added: bool) {
        use ratatui::text::Span;
        let mut index = 0;
        let mut result = Vec::<Span<'static>>::new();
        for span in std::mem::take(line) {
            for glyph in span.content.graphemes(true) {
                let style = if marks.get(index).copied().unwrap_or(false) {
                    span.style.patch(crate::theme::inline_diff(added))
                } else {
                    span.style
                };
                if let Some(last) = result.last_mut().filter(|s| s.style == style) {
                    last.content.to_mut().push_str(glyph);
                } else {
                    result.push(Span::styled(glyph.to_owned(), style));
                }
                index += 1;
            }
        }
        *line = result;
    }
    apply(old, &left, false);
    apply(new, &right, true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_replacement_preserves_unmodified_syntax() {
        let style = crate::theme::syntax("keyword");
        let mut old = vec![ratatui::text::Span::styled("return old", style)];
        let mut new = vec![ratatui::text::Span::styled("return new", style)];
        highlight_inline(&mut old, &mut new);
        assert_eq!(old[0].content, "return ");
        assert_eq!(old[0].style, style);
        assert_eq!(old[1].content, "old");
        assert_eq!(new[1].content, "new");
        assert_eq!(new[1].style.fg, style.fg);
        assert_eq!(new[1].style.bg, crate::theme::inline_diff(true).bg);
    }

    #[test]
    fn hunks_keep_three_context_lines_and_a_heading() {
        let old = (1..=20)
            .map(|i| format!("line {i:02} unchanged context\n"))
            .collect::<String>()
            + "def example():\n    return \"old\"\nafter\n";
        let new = old.replace("return \"old\"", "return \"new\"");
        let diff = TextDiff::new(old.as_bytes(), new.as_bytes()).unwrap();
        let groups = diff.groups();
        assert_eq!(groups.len(), 1);
        let (_, old_range, _) = &groups[0];
        assert_eq!(old_range.start, 18);
        assert_eq!(
            diff.hunk_label(old_range.start),
            "line 18 unchanged context"
        );
        assert!(old_range.end < 24);
    }

    #[test]
    fn replacement_hunk_ranges_stay_aligned() {
        let old = (1..=20)
            .map(|i| format!("line {i:02} unchanged context\n"))
            .collect::<String>()
            + "def example():\n    return \"old\"\nafter\n"
            + &(1..=15)
                .map(|i| format!("tail {i:02}\n"))
                .collect::<String>();
        let new = old.replace("return \"old\"", "return \"new\"");
        let diff = TextDiff::new(old.as_bytes(), new.as_bytes()).unwrap();
        let groups = diff.groups();
        assert_eq!(groups.len(), 1);
        let (edits, old_range, new_range) = &groups[0];
        assert_eq!(old_range, new_range);
        assert_eq!(diff.changes[edits.clone()].len(), 1);
        let change = &diff.changes[edits.start];
        assert_eq!(change.before.len(), 1);
        assert_eq!(change.after.len(), 1);
        assert_eq!(old_range.end - old_range.start, 7);
    }
}
