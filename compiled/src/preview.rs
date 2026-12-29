use crate::{
    highlight::{self, CodeLine, Highlighter},
    repo::{Comparison, Repo, Source},
    theme,
    view::wrap_spans,
};
use anyhow::Result;
use ratatui::text::{Line, Span};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Preview {
    Text(String),
    File {
        path: PathBuf,
        source: Source,
        directory: bool,
    },
    Diff {
        path: PathBuf,
        comparison: Comparison,
        staged: Option<Comparison>,
    },
    Branch {
        comparisons: Vec<(String, Comparison)>,
    },
}

impl Preview {
    pub fn immutable(&self) -> bool {
        let immutable = |source: &Source| matches!(source, Source::Commit(_) | Source::Empty);
        match self {
            Self::File { source, .. } => immutable(source),
            Self::Diff {
                comparison, staged, ..
            } => staged.is_none() && immutable(&comparison.left) && immutable(&comparison.right),
            Self::Branch { comparisons } => comparisons
                .iter()
                .all(|(_, comparison)| immutable(&comparison.left) && immutable(&comparison.right)),
            Self::Text(_) => true,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Row {
    Text(String),
    ChangeSummary {
        status: char,
        path: String,
        stats: Option<(usize, usize)>,
    },
    Source(usize, CodeLine),
    Hunk {
        line: usize,
        label: String,
    },
    Added {
        number: usize,
        code: CodeLine,
    },
    Removed {
        number: usize,
        code: CodeLine,
    },
    Pair {
        left_number: usize,
        left: CodeLine,
        right_number: usize,
        right: CodeLine,
    },
}

pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c == '\t' {
                ' '
            } else if c.is_control() {
                '�'
            } else {
                c
            }
        })
        .collect()
}

fn file_lines(highlighter: &Highlighter, path: &std::path::Path, bytes: Vec<u8>) -> Vec<Row> {
    if bytes.contains(&0) {
        return vec![Row::Text(format!("Binary file ({} bytes)", bytes.len()))];
    }
    highlighter
        .lines(path, &String::from_utf8_lossy(&bytes), usize::MAX)
        .into_iter()
        .enumerate()
        .map(|(i, line)| Row::Source(i + 1, line))
        .collect()
}

fn diff_lines(
    highlighter: &Highlighter,
    repo: &Repo,
    path: &std::path::Path,
    comparison: &Comparison,
) -> Result<Vec<Row>> {
    let (old, new) = repo.diff_blobs(comparison, path)?;
    let Some(diff) = crate::text_diff::TextDiff::new(&old, &new) else {
        return Ok(vec![Row::Text("Binary file".into())]);
    };
    let groups = diff.groups();
    let old_ranges = groups
        .iter()
        .map(|(_, a, _)| a.start + 1..a.end + 1)
        .collect();
    let new_ranges = groups
        .iter()
        .map(|(_, _, b)| b.start + 1..b.end + 1)
        .collect();
    let old_styles = highlighter.hunks(path, &String::from_utf8_lossy(&old), old_ranges);
    let new_styles = highlighter.hunks(path, &String::from_utf8_lossy(&new), new_ranges);
    let styled = |styles: &HashMap<u32, CodeLine>, source: &[&[u8]], index: u32| {
        styles.get(&(index + 1)).cloned().unwrap_or_else(|| {
            highlight::plain(
                String::from_utf8_lossy(source[index as usize]).trim_end_matches(['\r', '\n']),
            )
        })
    };
    let mut rows = Vec::new();
    for (edits, old_range, new_range) in groups {
        let start = if new_range.is_empty() {
            old_range.start
        } else {
            new_range.start
        };
        rows.push(Row::Hunk {
            line: start as usize + 1,
            label: clean(&diff.hunk_label(old_range.start)),
        });
        let (mut a, mut b) = (old_range.start, new_range.start);
        for edit in &diff.changes[edits] {
            while a < edit.before.start && b < edit.after.start {
                rows.push(Row::Pair {
                    left_number: a as usize + 1,
                    left: styled(&old_styles, &diff.old, a),
                    right_number: b as usize + 1,
                    right: styled(&new_styles, &diff.new, b),
                });
                a += 1;
                b += 1;
            }
            let mut removed: Vec<_> = edit
                .before
                .clone()
                .map(|i| styled(&old_styles, &diff.old, i))
                .collect();
            let mut added: Vec<_> = edit
                .after
                .clone()
                .map(|i| styled(&new_styles, &diff.new, i))
                .collect();
            for (left, right) in removed.iter_mut().zip(&mut added) {
                crate::text_diff::highlight_inline(left, right);
            }
            rows.extend(
                edit.before
                    .clone()
                    .zip(removed)
                    .map(|(i, code)| Row::Removed {
                        number: i as usize + 1,
                        code,
                    }),
            );
            rows.extend(edit.after.clone().zip(added).map(|(i, code)| Row::Added {
                number: i as usize + 1,
                code,
            }));
            a = edit.before.end;
            b = edit.after.end;
        }
        while a < old_range.end && b < new_range.end {
            rows.push(Row::Pair {
                left_number: a as usize + 1,
                left: styled(&old_styles, &diff.old, a),
                right_number: b as usize + 1,
                right: styled(&new_styles, &diff.new, b),
            });
            a += 1;
            b += 1;
        }
        if old_range.end as usize == diff.old.len() && !old.is_empty() && !old.ends_with(b"\n") {
            rows.push(Row::Text("\\ No newline at end of old file".into()));
        }
        if new_range.end as usize == diff.new.len() && !new.is_empty() && !new.ends_with(b"\n") {
            rows.push(Row::Text("\\ No newline at end of new file".into()));
        }
    }
    if rows.is_empty() {
        rows.push(Row::Text("(no textual changes)".into()));
    }
    Ok(rows)
}

pub fn load(
    highlighter: &mut Option<Highlighter>,
    repo: Option<&Repo>,
    preview: &Preview,
) -> Result<Vec<Row>> {
    let repo = || repo.ok_or_else(|| anyhow::anyhow!("repository required"));
    match preview {
        Preview::Text(text) => Ok(text.lines().map(|s| Row::Text(clean(s))).collect()),
        Preview::File {
            path,
            source: Source::Worktree,
            directory,
        } => {
            if *directory {
                let mut names = std::fs::read_dir(path)?
                    .filter_map(|e| e.ok())
                    .map(|e| {
                        format!(
                            "{}{}",
                            clean(&e.file_name().to_string_lossy()),
                            if e.file_type().is_ok_and(|t| t.is_dir()) {
                                "/"
                            } else {
                                ""
                            }
                        )
                    })
                    .collect::<Vec<_>>();
                names.sort();
                Ok(names.into_iter().map(Row::Text).collect())
            } else {
                Ok(file_lines(
                    highlighter.get_or_insert_with(Highlighter::new),
                    path,
                    std::fs::read(path)?,
                ))
            }
        }
        Preview::File {
            path,
            source,
            directory,
        } => {
            let repo = repo()?;
            if *directory {
                Ok(repo
                    .tree_entries(source, path.strip_prefix(&repo.root)?, false)?
                    .into_iter()
                    .map(|(path, directory)| {
                        Row::Text(format!(
                            "{}{}",
                            clean(&path.to_string_lossy()),
                            if directory { "/" } else { "" }
                        ))
                    })
                    .collect())
            } else {
                Ok(file_lines(
                    highlighter.get_or_insert_with(Highlighter::new),
                    path,
                    repo.blob(source, path.strip_prefix(&repo.root)?)?
                        .unwrap_or_default(),
                ))
            }
        }
        Preview::Diff {
            path,
            comparison,
            staged,
        } => {
            let repo = repo()?;
            let highlighter = highlighter.get_or_insert_with(Highlighter::new);
            let mut rows = Vec::new();
            if let Some(staged) = staged {
                rows.push(Row::Text("Staged".into()));
                rows.extend(diff_lines(highlighter, repo, path, staged)?);
                rows.push(Row::Text("Working tree".into()));
            }
            rows.extend(diff_lines(highlighter, repo, path, comparison)?);
            Ok(rows)
        }
        Preview::Branch { comparisons } => {
            let repo = repo()?;
            let mut rows = Vec::new();
            for (name, comparison) in comparisons {
                rows.push(Row::Text(name.clone()));
                let changes = repo.changes_with_stats(comparison, true)?;
                for change in &changes {
                    rows.push(Row::ChangeSummary {
                        status: change.status,
                        path: clean(&change.path.to_string_lossy()),
                        stats: change.stats,
                    });
                }
                let (added, deleted) = changes
                    .iter()
                    .filter_map(|change| change.stats)
                    .fold((0, 0), |(a, d), (added, deleted)| (a + added, d + deleted));
                rows.push(Row::Text(format!(
                    "{} files changed, +{added} -{deleted}",
                    changes.len()
                )));
            }
            Ok(rows)
        }
    }
}

pub struct Worker {
    pub send: Sender<(u64, Vec<Preview>)>,
    pub receive: Receiver<(u64, Preview, Vec<Row>)>,
}
impl Worker {
    pub fn new(repo: Option<Repo>) -> Self {
        let (send, requests) = mpsc::channel::<(u64, Vec<Preview>)>();
        let (results, receive) = mpsc::channel();
        thread::spawn(move || {
            let mut pending = None;
            let mut highlighter = None;
            while let Some(mut request) = pending.take().or_else(|| requests.recv().ok()) {
                while let Ok(newer) = requests.try_recv() {
                    request = newer;
                }
                let (generation, previews) = request;
                for preview in previews {
                    if let Ok(newer) = requests.try_recv() {
                        pending = Some(newer);
                        break;
                    }
                    let rows = load(&mut highlighter, repo.as_ref(), &preview)
                        .unwrap_or_else(|e| vec![Row::Text(format!("Error: {e:#}"))]);
                    if results.send((generation, preview, rows)).is_err() {
                        return;
                    }
                }
            }
        });
        Self { send, receive }
    }
}

/// The source line numbers associated with a physical preview row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineLocation {
    pub left: Option<usize>,
    pub right: Option<usize>,
}

/// The preview that was actually drawn, and its current source position.
#[derive(Clone, Copy)]
pub struct Anchor<'a> {
    pub preview: &'a Preview,
    pub location: LineLocation,
}

impl Anchor<'_> {
    pub fn line_for(self, repo: Option<&Repo>, target: &Source) -> Option<usize> {
        let (path, source, line) = match self.preview {
            Preview::File { path, source, .. } => (path, source, self.location.right?),
            Preview::Diff {
                path, comparison, ..
            } => {
                if target == &comparison.left {
                    if let Some(line) = self.location.left {
                        return Some(line);
                    }
                }
                if let Some(line) = self.location.right {
                    (path, &comparison.right, line)
                } else {
                    (path, &comparison.left, self.location.left?)
                }
            }
            _ => return None,
        };
        if source == target {
            return Some(line);
        }
        // A committed preview can differ from the working-tree file that
        // Enter opens, and the default diff editor uses HEAD vs the worktree.
        let mapped = repo.and_then(|repo| {
            let path = if path.is_absolute() {
                path.strip_prefix(&repo.root).ok()?
            } else {
                path.as_path()
            };
            let comparison = Comparison {
                left: source.clone(),
                right: target.clone(),
            };
            let (old, new) = repo.diff_blobs(&comparison, path).ok()?;
            crate::text_diff::map_line(&old, &new, line)
        });
        Some(mapped.unwrap_or(line))
    }
}

pub struct RenderedPreview {
    pub lines: Vec<Line<'static>>,
    locations: Vec<LineLocation>,
}

impl RenderedPreview {
    /// Anchor at the first source row at the top of the viewport. If that
    /// row is a deletion/addition, find an adjacent line on the other side.
    pub fn location_at(&self, scroll: usize) -> Option<LineLocation> {
        let (index, mut location) = self
            .locations
            .iter()
            .copied()
            .enumerate()
            .skip(scroll)
            .find(|(_, location)| *location != LineLocation::default())
            .or_else(|| {
                self.locations
                    .iter()
                    .copied()
                    .enumerate()
                    .take(scroll)
                    .rev()
                    .find(|(_, location)| *location != LineLocation::default())
            })?;
        let nearby = || {
            self.locations[index..]
                .iter()
                .chain(self.locations[..index].iter().rev())
        };
        if location.left.is_none() {
            location.left = nearby().find_map(|location| location.left);
        }
        if location.right.is_none() {
            location.right = nearby().find_map(|location| location.right);
        }
        Some(location)
    }
}

pub fn render(rows: &[Row], side: bool, width: usize) -> RenderedPreview {
    let side = side
        && width >= 20
        && (rows.iter().any(|row| matches!(row, Row::Pair { .. }))
            || (rows.iter().any(|row| matches!(row, Row::Added { .. }))
                && rows.iter().any(|row| matches!(row, Row::Removed { .. }))));
    let mut lines = Vec::new();
    let mut i = 0;
    let numbers = number_width(rows);
    let half = (width.saturating_sub(3) / 2).max(1);
    let both = |left, right| LineLocation { left, right };
    while i < rows.len() {
        match &rows[i] {
            Row::Text(text) => lines.push((
                Line::styled(text.clone(), theme::muted()),
                LineLocation::default(),
            )),
            Row::Hunk { line, label } => lines.extend(
                hunk_header(*line, label, width.max(1))
                    .into_iter()
                    .map(|line| (line, LineLocation::default())),
            ),
            Row::ChangeSummary {
                status,
                path,
                stats,
            } => lines.push((
                Line::from(theme::change_spans(*status, path, *stats, true)),
                LineLocation::default(),
            )),
            Row::Source(number, code) => {
                let mut spans = vec![Span::styled(format!("{number:>5}  "), theme::muted())];
                spans.extend(code.clone());
                lines.push((Line::from(spans), both(None, Some(*number))));
            }
            Row::Pair {
                left_number,
                left,
                right_number,
                right,
            } => {
                let location = both(Some(*left_number), Some(*right_number));
                if side {
                    lines.extend(
                        columns(
                            Some((*left_number, left, None)),
                            Some((*right_number, right, None)),
                            half,
                            numbers,
                        )
                        .into_iter()
                        .map(|line| (line, location)),
                    );
                } else {
                    lines.push((numbered(*right_number, " ", right, None, numbers), location));
                }
            }
            Row::Added { .. } | Row::Removed { .. } => {
                let mut removed = Vec::new();
                let mut added = Vec::new();
                while i < rows.len() {
                    match &rows[i] {
                        Row::Added { number, code } => added.push((*number, code)),
                        Row::Removed { number, code } => removed.push((*number, code)),
                        _ => break,
                    }
                    i += 1;
                }
                if side {
                    for n in 0..removed.len().max(added.len()) {
                        let left = removed.get(n).copied();
                        let right = added.get(n).copied();
                        let location = both(
                            left.map(|(number, _)| number),
                            right.map(|(number, _)| number),
                        );
                        lines.extend(
                            columns(
                                left.map(|(number, code)| (number, code, Some(false))),
                                right.map(|(number, code)| (number, code, Some(true))),
                                half,
                                numbers,
                            )
                            .into_iter()
                            .map(|line| (line, location)),
                        );
                    }
                } else {
                    // Preserve unified diff order, while retaining the
                    // corresponding replacement line on the other side.
                    for (n, (number, code)) in removed.iter().enumerate() {
                        let location = both(Some(*number), added.get(n).map(|(number, _)| *number));
                        lines.push((numbered(*number, "-", code, Some(false), numbers), location));
                    }
                    for (n, (number, code)) in added.iter().enumerate() {
                        let location =
                            both(removed.get(n).map(|(number, _)| *number), Some(*number));
                        lines.push((numbered(*number, "+", code, Some(true), numbers), location));
                    }
                }
                continue;
            }
        }
        i += 1;
    }
    // Each wrapped display row inherits its logical source line numbers.
    let (lines, locations) = lines
        .into_iter()
        .flat_map(|(line, location)| {
            let base = line.style;
            wrap_spans(line.spans, width.max(1), base, 0, base.bg.is_some())
                .into_iter()
                .map(move |spans| (Line::from(spans).style(base), location))
        })
        .unzip();
    RenderedPreview { lines, locations }
}

fn number_width(rows: &[Row]) -> usize {
    rows.iter()
        .filter_map(|row| match row {
            Row::Source(number, _)
            | Row::Added { number, .. }
            | Row::Removed { number, .. }
            | Row::Hunk { line: number, .. } => Some(*number),
            Row::Pair {
                left_number,
                right_number,
                ..
            } => Some((*left_number).max(*right_number)),
            _ => None,
        })
        .max()
        .unwrap_or(1)
        .to_string()
        .len()
        .max(2)
}

fn hunk_header(line: usize, label: &str, width: usize) -> Vec<Line<'static>> {
    use unicode_width::UnicodeWidthStr;
    let title = if label.is_empty() {
        format!("{line}:")
    } else {
        format!("{line}: {label}")
    };
    let title = if title.width() + 3 > width {
        let mut clipped = String::new();
        for grapheme in unicode_segmentation::UnicodeSegmentation::graphemes(title.as_str(), true) {
            if clipped.width() + grapheme.width() + 3 > width {
                break;
            }
            clipped.push_str(grapheme);
        }
        clipped
    } else {
        title
    };
    let inner = title.width() + 1;
    let rule = "─".repeat(inner);
    vec![
        Line::styled(format!("{rule}┐"), theme::accent()),
        Line::styled(format!("{title} │"), theme::accent()),
        Line::styled(format!("{rule}┘"), theme::accent()),
    ]
}

fn numbered(
    number: usize,
    marker: &str,
    code: &CodeLine,
    changed: Option<bool>,
    width: usize,
) -> Line<'static> {
    numbered_side(Some(number), marker, Some(code), changed, width)
}

fn numbered_side(
    number: Option<usize>,
    marker: &str,
    code: Option<&CodeLine>,
    changed: Option<bool>,
    width: usize,
) -> Line<'static> {
    let base = changed.map(theme::diff_background).unwrap_or_default();
    let gutter = match number {
        Some(number) => format!("{number:>width$} │ "),
        None => format!("{} │ ", " ".repeat(width)),
    };
    let mut spans = vec![Span::styled(
        gutter,
        if changed.is_some() {
            base.patch(theme::muted())
        } else {
            theme::muted()
        },
    )];
    if !marker.is_empty() && marker != " " {
        spans.push(Span::styled(
            marker.to_owned(),
            changed.map(theme::diff_marker).unwrap_or_else(theme::muted),
        ));
    }
    if let Some(code) = code {
        spans.extend(
            code.iter()
                .map(|span| Span::styled(span.content.clone(), base.patch(span.style))),
        );
    }
    Line::from(spans).style(base)
}

fn columns(
    left: Option<(usize, &CodeLine, Option<bool>)>,
    right: Option<(usize, &CodeLine, Option<bool>)>,
    width: usize,
    numbers: usize,
) -> Vec<Line<'static>> {
    fn wrap(
        column: Option<(usize, &CodeLine, Option<bool>)>,
        width: usize,
        numbers: usize,
    ) -> Vec<CodeLine> {
        let Some((number, code, changed)) = column else {
            return vec![vec![Span::raw(" ".repeat(width))]];
        };
        let line = numbered_side(Some(number), "", Some(code), changed, numbers);
        wrap_spans(line.spans, width, line.style, numbers + 3, true)
    }
    let left = wrap(left, width, numbers);
    let right = wrap(right, width, numbers);
    (0..left.len().max(right.len()))
        .map(|i| {
            let mut spans = left
                .get(i)
                .cloned()
                .unwrap_or_else(|| vec![Span::raw(" ".repeat(width))]);
            spans.push(Span::styled(" │ ", theme::border()));
            spans.extend(
                right
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| vec![Span::raw(" ".repeat(width))]),
            );
            Line::from(spans)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line<'static>]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn preview_locations_follow_wrapping_and_replacement_pairs() {
        let rows = vec![
            Row::Hunk {
                line: 51,
                label: "context".into(),
            },
            Row::Removed {
                number: 20,
                code: highlight::plain(
                    "a very long removed line with multiple words and extra text",
                ),
            },
            Row::Added {
                number: 51,
                code: highlight::plain("a very long added line with multiple words and extra text"),
            },
            Row::Pair {
                left_number: 21,
                left: highlight::plain("next"),
                right_number: 52,
                right: highlight::plain("next"),
            },
        ];
        for side in [false, true] {
            let preview = render(&rows, side, 32);
            let changed = LineLocation {
                left: Some(20),
                right: Some(51),
            };
            assert_eq!(preview.location_at(0), Some(changed));
            assert_eq!(preview.location_at(4), Some(changed));
            assert_eq!(
                preview.location_at(preview.lines.len() - 1),
                Some(LineLocation {
                    left: Some(21),
                    right: Some(52)
                })
            );
        }
    }

    #[test]
    fn side_by_side_uses_delta_like_hunks_and_line_numbers() {
        let rows = vec![
            Row::Hunk {
                line: 19,
                label: "line 18 unchanged context".into(),
            },
            Row::Pair {
                left_number: 19,
                left: highlight::plain("line 19 unchanged context"),
                right_number: 19,
                right: highlight::plain("line 19 unchanged context"),
            },
            Row::Removed {
                number: 22,
                code: highlight::plain("    return \"old\""),
            },
            Row::Added {
                number: 22,
                code: highlight::plain("    return \"new\""),
            },
        ];
        let rendered = text(&render(&rows, true, 88).lines);
        assert!(rendered.iter().any(|line| line.contains('┐')));
        assert!(rendered
            .iter()
            .any(|line| line.contains("19: line 18 unchanged context")));
        assert!(rendered.iter().any(|line| line.contains('┘')));
        let change = rendered
            .iter()
            .find(|line| line.contains("return \"old\""))
            .unwrap();
        assert!(change.contains("return \"new\""));
        assert!(change.contains("22"));
        assert!(!rendered.iter().any(|line| line.contains("@@")));
        assert!(!rendered.iter().any(|line| line.contains("line 01")));
    }

    #[test]
    fn side_by_side_keeps_trailing_context_on_both_sides() {
        let rows = vec![
            Row::Hunk {
                line: 19,
                label: "line 18 unchanged context".into(),
            },
            Row::Pair {
                left_number: 24,
                left: highlight::plain("tail 01"),
                right_number: 24,
                right: highlight::plain("tail 01"),
            },
            Row::Pair {
                left_number: 25,
                left: highlight::plain("tail 02"),
                right_number: 25,
                right: highlight::plain("tail 02"),
            },
        ];
        let rendered = text(&render(&rows, true, 100).lines);
        let last = rendered
            .iter()
            .find(|line| line.contains("tail 02"))
            .unwrap();
        assert_eq!(last.matches("tail 02").count(), 2, "{rendered:?}");
    }

    #[test]
    fn loaded_replacement_keeps_trailing_context_on_both_sides() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(root)
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.com",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        let old = (1..=20)
            .map(|i| format!("line {i:02} unchanged context\n"))
            .collect::<String>()
            + "def example():\n    return \"old\"\nafter\n"
            + &(1..=15)
                .map(|i| format!("tail {i:02}\n"))
                .collect::<String>();
        std::fs::write(root.join("example.py"), &old).unwrap();
        git(&["add", "example.py"]);
        git(&["commit", "-qm", "init"]);
        std::fs::write(
            root.join("example.py"),
            old.replace("return \"old\"", "return \"new\""),
        )
        .unwrap();
        let repo = Repo::discover(root).unwrap();
        let mut highlighter = None;
        let rows = load(
            &mut highlighter,
            Some(&repo),
            &Preview::Diff {
                path: PathBuf::from("example.py"),
                comparison: Comparison {
                    left: Source::Index,
                    right: Source::Worktree,
                },
                staged: None,
            },
        )
        .unwrap();
        let kinds = rows
            .iter()
            .map(|row| match row {
                Row::Hunk { line, label } => format!("hunk {line} {label}"),
                Row::Pair {
                    left_number,
                    right_number,
                    ..
                } => format!("pair {left_number}/{right_number}"),
                Row::Removed { number, .. } => format!("removed {number}"),
                Row::Added { number, .. } => format!("added {number}"),
                Row::Text(text) => format!("text {text}"),
                _ => "other".into(),
            })
            .collect::<Vec<_>>();
        let rendered = text(&render(&rows, true, 100).lines);
        let last = rendered
            .iter()
            .find(|line| line.contains("tail 02"))
            .unwrap_or_else(|| panic!("{kinds:?}\n{rendered:?}"));
        assert_eq!(
            last.matches("tail 02").count(),
            2,
            "{kinds:?}\n{rendered:?}"
        );
    }
}
