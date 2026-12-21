use crate::{
    highlight::{self, CodeLine, Highlighter},
    repo::{Comparison, Repo, Source},
    theme,
};
use anyhow::Result;
use ratatui::{
    style::Style,
    text::{Line, Span},
};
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
            Self::Branch { .. } | Self::Text(_) => true,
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
    Added(CodeLine),
    Removed(CodeLine),
    Pair(CodeLine, CodeLine),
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
        rows.push(Row::Text(format!(
            "@@ -{},{} +{},{} @@",
            old_range.start + u32::from(!old_range.is_empty()),
            old_range.len(),
            new_range.start + u32::from(!new_range.is_empty()),
            new_range.len()
        )));
        let (mut a, mut b) = (old_range.start, new_range.start);
        for edit in &diff.changes[edits] {
            while a < edit.before.start && b < edit.after.start {
                rows.push(Row::Pair(
                    styled(&old_styles, &diff.old, a),
                    styled(&new_styles, &diff.new, b),
                ));
                a += 1;
                b += 1;
            }
            for i in edit.before.clone() {
                rows.push(Row::Removed(styled(&old_styles, &diff.old, i)));
            }
            for i in edit.after.clone() {
                rows.push(Row::Added(styled(&new_styles, &diff.new, i)));
            }
            a = edit.before.end;
            b = edit.after.end;
        }
        while a < old_range.end && b < new_range.end {
            rows.push(Row::Pair(
                styled(&old_styles, &diff.old, a),
                styled(&new_styles, &diff.new, b),
            ));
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

pub fn render(rows: &[Row], side: bool, width: usize) -> Vec<Line<'static>> {
    let side = side
        && width >= 20
        && (rows.iter().any(|row| matches!(row, Row::Pair(..)))
            || (rows.iter().any(|row| matches!(row, Row::Added(_)))
                && rows.iter().any(|row| matches!(row, Row::Removed(_)))));
    let mut lines = Vec::new();
    let mut i = 0;
    let half = (width.saturating_sub(3) / 2).max(1);
    while i < rows.len() {
        match &rows[i] {
            Row::Text(text) => lines.push(Line::styled(
                text.clone(),
                if text.starts_with("@@") {
                    theme::accent()
                } else {
                    theme::muted()
                },
            )),
            Row::ChangeSummary {
                status,
                path,
                stats,
            } => lines.push(Line::from(theme::change_spans(*status, path, *stats, true))),
            Row::Source(number, code) => {
                let mut spans = vec![Span::styled(format!("{number:>5}  "), theme::muted())];
                spans.extend(code.clone());
                lines.push(Line::from(spans));
            }
            Row::Pair(left, right) if side => {
                lines.extend(columns(Some((left, None)), Some((right, None)), half))
            }
            Row::Pair(_, right) => lines.push(prefixed(" ", right, None)),
            Row::Added(_) | Row::Removed(_) if side => {
                let mut removed = Vec::new();
                let mut added = Vec::new();
                while i < rows.len() {
                    match &rows[i] {
                        Row::Added(s) => added.push(s),
                        Row::Removed(s) => removed.push(s),
                        _ => break,
                    }
                    i += 1;
                }
                for n in 0..removed.len().max(added.len()) {
                    lines.extend(columns(
                        removed.get(n).map(|s| (*s, Some(false))),
                        added.get(n).map(|s| (*s, Some(true))),
                        half,
                    ));
                }
                continue;
            }
            Row::Added(text) => lines.push(prefixed("+", text, Some(true))),
            Row::Removed(text) => lines.push(prefixed("-", text, Some(false))),
        }
        i += 1;
    }
    // Physical display rows make page scrolling and hunk jumps accurate,
    // including long source lines. Fill diff backgrounds to the panel edge.
    lines
        .into_iter()
        .flat_map(|line| {
            let base = line.style;
            wrap_spans(line.spans, width.max(1), base, false, base.bg.is_some())
                .into_iter()
                .map(move |spans| Line::from(spans).style(base))
        })
        .collect()
}

fn prefixed(marker: &str, code: &CodeLine, changed: Option<bool>) -> Line<'static> {
    let base = changed.map(theme::diff_background).unwrap_or_default();
    let mut spans = vec![Span::styled(
        marker.to_owned(),
        changed.map(theme::diff_marker).unwrap_or_else(theme::muted),
    )];
    spans.extend(
        code.iter()
            .map(|span| Span::styled(span.content.clone(), base.patch(span.style))),
    );
    Line::from(spans).style(base)
}

fn columns(
    left: Option<(&CodeLine, Option<bool>)>,
    right: Option<(&CodeLine, Option<bool>)>,
    width: usize,
) -> Vec<Line<'static>> {
    fn wrap(column: Option<(&CodeLine, Option<bool>)>, width: usize) -> Vec<CodeLine> {
        let Some((code, changed)) = column else {
            return vec![vec![Span::raw(" ".repeat(width))]];
        };
        let marker = match changed {
            Some(true) => "+",
            Some(false) => "-",
            None => " ",
        };
        let line = prefixed(marker, code, changed);
        wrap_spans(line.spans, width, line.style, true, true)
    }
    let left = wrap(left, width);
    let right = wrap(right, width);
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

// Wrap styled text once into physical rows. Both side-by-side and unified
// previews use this helper, so resizing never destroys token colors.
fn wrap_spans(
    spans: CodeLine,
    width: usize,
    base: Style,
    indent: bool,
    pad: bool,
) -> Vec<CodeLine> {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    // Ordinary short lines need no per-character work.
    let len = spans.iter().map(|span| span.content.width()).sum::<usize>();
    if len <= width {
        let mut spans = spans;
        if pad && len < width {
            spans.push(Span::styled(" ".repeat(width - len), base));
        }
        return vec![spans];
    }
    let mut lines = vec![Vec::new()];
    let mut used = 0;
    for span in spans {
        let style = span.style;
        let mut text = String::new();
        for grapheme in span.content.graphemes(true) {
            let size = grapheme.width();
            if used + size > width && used > usize::from(indent) {
                if !text.is_empty() {
                    lines
                        .last_mut()
                        .unwrap()
                        .push(Span::styled(std::mem::take(&mut text), style));
                }
                if pad {
                    lines
                        .last_mut()
                        .unwrap()
                        .push(Span::styled(" ".repeat(width.saturating_sub(used)), base));
                }
                lines.push(if indent {
                    vec![Span::styled(" ", base)]
                } else {
                    vec![]
                });
                used = usize::from(indent);
            }
            text.push_str(grapheme);
            used += size;
        }
        if !text.is_empty() {
            lines.last_mut().unwrap().push(Span::styled(text, style));
        }
    }
    if pad {
        lines
            .last_mut()
            .unwrap()
            .push(Span::styled(" ".repeat(width.saturating_sub(used)), base));
    }
    lines
}
