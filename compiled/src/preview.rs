use crate::repo::{Comparison, Repo, Source};
use anyhow::Result;
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};
use std::{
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
    Added(String),
    Removed(String),
    Pair(String, String),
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

fn file_lines(bytes: Vec<u8>) -> Vec<Row> {
    if bytes.contains(&0) {
        return vec![Row::Text(format!("Binary file ({} bytes)", bytes.len()))];
    }
    String::from_utf8_lossy(&bytes)
        .lines()
        .enumerate()
        .map(|(i, line)| Row::Text(format!("{:>5}  {}", i + 1, clean(line))))
        .collect()
}

fn diff_lines(repo: &Repo, path: &std::path::Path, comparison: &Comparison) -> Result<Vec<Row>> {
    let diff = repo.diff(comparison, Some(path))?;
    let mut rows = Vec::new();
    for i in 0..diff.deltas().len() {
        let Some(patch) = git2::Patch::from_diff(&diff, i)? else {
            rows.push(Row::Text("Binary or mode change".into()));
            continue;
        };
        for h in 0..patch.num_hunks() {
            let (hunk, count) = patch.hunk(h)?;
            rows.push(Row::Text(clean(
                String::from_utf8_lossy(hunk.header()).trim_end(),
            )));
            for n in 0..count {
                let line = patch.line_in_hunk(h, n)?;
                let text = clean(String::from_utf8_lossy(line.content()).trim_end_matches('\n'));
                rows.push(match line.origin() {
                    '+' => Row::Added(text),
                    '-' => Row::Removed(text),
                    ' ' => Row::Pair(text.clone(), text),
                    _ => Row::Text(text),
                });
            }
        }
    }
    if rows.is_empty() {
        rows.push(Row::Text("(no textual changes)".into()));
    }
    Ok(rows)
}

pub fn load(repo: Option<&Repo>, preview: &Preview) -> Result<Vec<Row>> {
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
                Ok(file_lines(std::fs::read(path)?))
            }
        }
        Preview::File {
            path,
            source,
            directory,
        } => {
            let repo = repo()?;
            if *directory {
                let tree = repo.tree(source)?.unwrap();
                let rel = path.strip_prefix(&repo.root)?;
                let tree = if rel.as_os_str().is_empty() {
                    tree
                } else {
                    tree.get_path(rel)?.to_object(&repo.git)?.peel_to_tree()?
                };
                Ok(tree
                    .iter()
                    .map(|entry| {
                        Row::Text(format!(
                            "{}{}",
                            clean(&String::from_utf8_lossy(entry.name_bytes())),
                            if entry.kind() == Some(git2::ObjectType::Tree) {
                                "/"
                            } else {
                                ""
                            }
                        ))
                    })
                    .collect())
            } else {
                Ok(file_lines(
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
            let mut rows = Vec::new();
            if let Some(staged) = staged {
                rows.push(Row::Text("Staged".into()));
                rows.extend(diff_lines(repo, path, staged)?);
                rows.push(Row::Text("Working tree".into()));
            }
            rows.extend(diff_lines(repo, path, comparison)?);
            Ok(rows)
        }
        Preview::Branch { comparisons } => {
            let repo = repo()?;
            let mut rows = Vec::new();
            for (name, comparison) in comparisons {
                rows.push(Row::Text(name.clone()));
                let changes = repo.changes_with_stats(comparison, true)?;
                for change in &changes {
                    rows.push(Row::Text(format!(
                        "{}  {} {}",
                        change.status,
                        clean(&change.path.to_string_lossy()),
                        change
                            .stats
                            .map(|(a, d)| format!("(+{a} -{d})"))
                            .unwrap_or_else(|| "(+? -?)".into())
                    )));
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
                    let rows = load(repo.as_ref(), &preview)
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
    let green = Style::default().fg(Color::Green);
    let red = Style::default().fg(Color::LightRed);
    let mut lines = Vec::new();
    let mut i = 0;
    let half = (width.saturating_sub(3) / 2).max(1);
    while i < rows.len() {
        match &rows[i] {
            Row::Text(text) => lines.push(Line::raw(text.clone())),
            Row::Pair(left, right) if side => lines.extend(columns(
                left,
                right,
                half,
                Style::default(),
                Style::default(),
            )),
            Row::Pair(_, right) => lines.push(Line::raw(format!(" {right}"))),
            Row::Added(_) | Row::Removed(_) if side => {
                let mut removed = Vec::new();
                let mut added = Vec::new();
                while i < rows.len() {
                    match &rows[i] {
                        Row::Added(s) => added.push(s.as_str()),
                        Row::Removed(s) => removed.push(s.as_str()),
                        _ => break,
                    }
                    i += 1;
                }
                for n in 0..removed.len().max(added.len()) {
                    lines.extend(columns(
                        removed.get(n).copied().unwrap_or(""),
                        added.get(n).copied().unwrap_or(""),
                        half,
                        red,
                        green,
                    ));
                }
                continue;
            }
            Row::Added(text) => lines.push(Line::styled(format!("+{text}"), green)),
            Row::Removed(text) => lines.push(Line::styled(format!("-{text}"), red)),
        }
        i += 1;
    }
    lines
}

fn columns(
    left: &str,
    right: &str,
    width: usize,
    left_style: Style,
    right_style: Style,
) -> Vec<Line<'static>> {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    fn wrap(text: &str, width: usize) -> Vec<String> {
        let mut lines = vec![String::new()];
        let mut used = 0;
        for ch in text.chars() {
            let size = ch.width().unwrap_or(0);
            if used + size > width && used > 0 {
                lines.push(String::new());
                used = 0;
            }
            lines.last_mut().unwrap().push(ch);
            used += size;
        }
        lines
    }
    let left = wrap(left, width);
    let right = wrap(right, width);
    (0..left.len().max(right.len()))
        .map(|i| {
            let mut a = left.get(i).cloned().unwrap_or_default();
            a.push_str(&" ".repeat(width.saturating_sub(a.width())));
            Line::from(vec![
                Span::styled(a, left_style),
                Span::raw(" │ "),
                Span::styled(right.get(i).cloned().unwrap_or_default(), right_style),
            ])
        })
        .collect()
}
