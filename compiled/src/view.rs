//! Layout and drawing for the shared picker, separate from the event loop.
use crate::{
    fuzzy::Engine,
    screens::{Entry, Item, Mode, Placement, Screen},
    theme,
};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};
use unicode_width::UnicodeWidthStr;

struct Panels {
    selector: Rect,
    preview: Rect,
    footer: Rect,
    preview_border: Borders,
}

fn panels(area: Rect, screen: &Screen, status_visible: bool) -> Panels {
    let footer_height = u16::from(status_visible && area.height > 1);
    let outer =
        Layout::vertical([Constraint::Min(1), Constraint::Length(footer_height)]).split(area);
    let body = outer[0];
    if matches!(screen.mode, Mode::Pager) {
        return Panels {
            selector: Rect::default(),
            preview: body,
            footer: outer[1],
            preview_border: Borders::NONE,
        };
    }
    let placement = screen.placement(body.width);
    let (selector, preview, preview_border) = match placement {
        Placement::Top => {
            // Fit small filtered lists, reserving the rest for the preview.
            let legend = if screen.hide_legend {
                0
            } else {
                legend_lines(&screen.header(), body.width).len() as u16
            };
            let overhead = legend.saturating_add(2);
            let desired =
                overhead.saturating_add(screen.matches.len().min(u16::MAX as usize) as u16);
            let max = ((u32::from(body.height) * u32::from(screen.selector) / 100) as u16)
                .max(overhead.saturating_add(1));
            let height = desired
                .max(overhead.saturating_add(1))
                .min(max)
                .min(body.height.saturating_sub(3));
            let split =
                Layout::vertical([Constraint::Length(height), Constraint::Min(0)]).split(body);
            (split[0], split[1], Borders::TOP)
        }
        _ => {
            let split = Layout::horizontal([
                Constraint::Percentage(screen.selector),
                Constraint::Percentage(100 - screen.selector),
            ])
            .split(body);
            (split[0], split[1], Borders::LEFT)
        }
    };
    Panels {
        selector,
        preview,
        footer: outer[1],
        preview_border,
    }
}

fn title(screen: &Screen) -> String {
    match &screen.mode {
        Mode::Explorer {
            current,
            recursive,
            sort,
            ..
        } => format!(
            "{} · {} · {}",
            if *recursive { "recursive" } else { "shallow" },
            ["name", "modified", "added"][*sort],
            current.display()
        ),
        Mode::Changes { filter, .. } => {
            let (added, deleted) = screen
                .entries
                .iter()
                .filter_map(|entry| match &entry.item {
                    Item::Change(change) => change.stats,
                    _ => None,
                })
                .fold((0, 0), |(a, d), (added, deleted)| (a + added, d + deleted));
            format!(
                "{} · {} · +{} -{} ({})",
                screen.title,
                ["all changes", "added", "deleted", "modified"][*filter],
                added,
                deleted,
                added + deleted
            )
        }
        _ => screen.title.clone(),
    }
}

fn prompt(screen: &Screen) -> &'static str {
    match screen.mode {
        Mode::Changes {
            content_mode: true, ..
        } => "content> ",
        Mode::Changes { .. }
        | Mode::Explorer { .. }
        | Mode::Stage { .. }
        | Mode::Comments { .. } => "files> ",
        Mode::Branches { .. } => "branches> ",
        Mode::History { .. } => "commits> ",
        Mode::Detach { .. } => "worktrees> ",
        Mode::PullRequests { .. } => "prs> ",
        Mode::Help => "shortcuts> ",
        Mode::Pager => "files> ",
    }
}

fn panel(title: Line<'static>, borders: Borders) -> Block<'static> {
    Block::default()
        .borders(borders)
        .border_style(theme::border())
        .title(title)
}

fn legend_lines(header: &str, width: u16) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut spans = Vec::new();
    let mut used = 0;
    let width = width.max(1) as usize;
    for shortcut in header.split(" · ") {
        let (key, action) = shortcut.split_once(": ").unwrap_or((shortcut, ""));
        let size = shortcut.width();
        if used > 0 && used + size + 3 > width {
            lines.push(Line::from(std::mem::take(&mut spans)));
            used = 0;
        }
        if used > 0 {
            spans.push(Span::styled(" · ", theme::muted()));
            used += 3;
        }
        spans.push(Span::styled(key.to_owned(), theme::accent()));
        if !action.is_empty() {
            spans.push(Span::styled(format!(": {action}"), theme::muted()));
        }
        used += size;
    }
    if !spans.is_empty() {
        lines.push(Line::from(spans));
    }
    lines
}

fn entry_line(entry: &Entry, mode: &Mode, indices: &[u32]) -> Line<'static> {
    let mut spans = match &entry.item {
        Item::Change(change) => theme::change_spans(
            change.status,
            &entry.search,
            change.stats,
            matches!(mode, Mode::Changes { .. }),
        ),
        Item::File(_, true) => vec![Span::styled(entry.label.clone(), theme::accent())],
        Item::Branch(_) if entry.label.contains("× ") => {
            vec![Span::styled(entry.label.clone(), theme::status('M'))]
        }
        Item::Branch(_) if entry.label.contains("* ") => {
            vec![Span::styled(entry.label.clone(), theme::accent())]
        }
        Item::DirtyWorktree => vec![Span::styled(entry.label.clone(), theme::status('M'))],
        Item::Worktree(_) if entry.search.starts_with("detached") => {
            vec![Span::styled(entry.label.clone(), theme::muted())]
        }
        Item::Worktree(_) => vec![Span::styled(entry.label.clone(), theme::status('A'))],
        _ => vec![Span::raw(entry.label.clone())],
    };
    if let (Mode::Stage { selected, .. }, Item::Change(change)) = (mode, &entry.item) {
        spans.splice(
            0..0,
            [
                Span::styled(
                    if selected.contains(&change.path) {
                        "● "
                    } else {
                        "○ "
                    },
                    theme::accent(),
                ),
                Span::styled(
                    if change.staged {
                        "staged "
                    } else {
                        "unstaged "
                    },
                    if change.staged {
                        theme::status('A')
                    } else {
                        theme::muted()
                    },
                ),
            ],
        );
    }
    if let (
        Mode::Detach {
            selected,
            worktrees,
        },
        Item::Worktree(i),
    ) = (mode, &entry.item)
    {
        let path = &worktrees[*i].path;
        spans.splice(
            0..0,
            [Span::styled(
                if selected.contains(path) {
                    "● "
                } else {
                    "○ "
                },
                theme::accent(),
            )],
        );
    }
    highlight_matches(Line::from(spans), &entry.search, indices)
}

fn highlight_matches(line: Line<'static>, search: &str, indices: &[u32]) -> Line<'static> {
    if indices.is_empty() || search.is_empty() {
        return line;
    }
    let text = line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>();
    let Some(start) = text.find(search) else {
        return line;
    };
    let start_chars = text[..start].chars().count();
    let marked = indices
        .iter()
        .map(|index| start_chars + *index as usize)
        .collect::<std::collections::HashSet<_>>();
    let mut spans = Vec::new();
    let mut char_index = 0;
    for span in line.spans {
        let mut current = String::new();
        let mut current_mark = None;
        for ch in span.content.chars() {
            let mark = marked.contains(&char_index);
            if current_mark.is_some_and(|prev| prev != mark) {
                spans.push(Span::styled(
                    std::mem::take(&mut current),
                    if current_mark == Some(true) {
                        span.style.patch(theme::matched())
                    } else {
                        span.style
                    },
                ));
            }
            current_mark = Some(mark);
            current.push(ch);
            char_index += 1;
        }
        if !current.is_empty() {
            spans.push(Span::styled(
                current,
                if current_mark == Some(true) {
                    span.style.patch(theme::matched())
                } else {
                    span.style
                },
            ));
        }
    }
    Line::from(spans)
}

fn draw_selector(frame: &mut Frame, screen: &Screen, area: Rect) {
    if area.is_empty() {
        return;
    }
    let block = panel(
        Line::from(vec![
            Span::styled(
                if screen.hide_breadcrumbs || area.width < 36 {
                    String::new()
                } else {
                    screen.trail.clone()
                },
                theme::muted(),
            ),
            Span::styled(format!("{} ", title(screen)), theme::accent()),
            Span::styled(
                format!(" {}/{} ", screen.matches.len(), screen.entries.len()),
                theme::muted(),
            ),
        ]),
        Borders::NONE,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.is_empty() {
        return;
    }
    let legend = if screen.hide_legend {
        vec![]
    } else {
        legend_lines(&screen.header(), inner.width)
    };
    let header_height = (legend.len() as u16).min(inner.height.saturating_sub(2));
    let parts = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(header_height),
        Constraint::Min(0),
    ])
    .split(inner);
    let label = prompt(screen);
    let prompt_line = Line::from(vec![
        Span::styled(label, theme::accent()),
        Span::raw(screen.query.clone()),
    ]);
    let desired_width = label.width() + screen.query.width();
    let offset = desired_width.saturating_sub(parts[0].width.saturating_sub(1) as usize) as u16;
    frame.render_widget(Paragraph::new(prompt_line).scroll((0, offset)), parts[0]);
    if !parts[1].is_empty() {
        frame.render_widget(Paragraph::new(legend).wrap(Wrap { trim: true }), parts[1]);
    }
    let visible = parts[2].height as usize;
    if visible != 0 {
        let offset = screen.cursor.saturating_sub(visible.saturating_sub(1));
        let mut engine = Engine::default();
        let query = screen.match_query();
        let list = screen
            .matches
            .iter()
            .skip(offset)
            .take(visible)
            .map(|&i| {
                let entry = &screen.entries[i];
                let indices = engine.indices(&entry.search, query).unwrap_or_default();
                ListItem::new(entry_line(entry, &screen.mode, &indices))
            })
            .collect::<Vec<_>>();
        let mut state = ListState::default().with_selected(
            (!screen.matches.is_empty()).then_some(screen.cursor.saturating_sub(offset)),
        );
        frame.render_stateful_widget(
            List::new(list)
                .highlight_symbol("› ")
                .highlight_style(theme::selection()),
            parts[2],
            &mut state,
        );
    }
    // Use the user's terminal cursor rather than painting an imitation.
    if parts[0].width > 0 {
        frame.set_cursor_position((
            parts[0].x
                + (desired_width
                    .saturating_sub(offset as usize)
                    .min(parts[0].width.saturating_sub(1) as usize) as u16),
            parts[0].y,
        ));
    }
}

pub fn preview_width(area: Rect, screen: &Screen, status_visible: bool) -> usize {
    let regions = panels(area, screen, status_visible);
    regions
        .preview
        .width
        .saturating_sub(u16::from(regions.preview_border.contains(Borders::LEFT))) as usize
}

pub fn draw(
    frame: &mut Frame,
    screen: &mut Screen,
    lines: Option<&[Line<'static>]>,
    loading: bool,
    spinner: &str,
    status: &str,
) {
    let regions = panels(frame.area(), screen, !status.is_empty());
    draw_selector(frame, screen, regions.selector);
    let file_view = matches!(
        screen.mode,
        Mode::Changes {
            file_preview: true,
            ..
        }
    );
    let heading = if file_view {
        "file"
    } else if screen.shows_diff() && screen.diff_side_by_side(frame.area().width) {
        "side-by-side"
    } else {
        "preview"
    };
    let mut heading = vec![Span::styled(format!("{heading} "), theme::accent())];
    if let Some(entry) = screen.current() {
        heading.push(Span::styled(format!("· {} ", entry.search), theme::muted()));
    }
    let block = panel(Line::from(heading), regions.preview_border);
    let visible = block.inner(regions.preview).height as usize;
    let display = if let Some(lines) = lines {
        screen.scroll = screen
            .scroll
            .min(lines.len().saturating_sub(visible.max(1)));
        lines
            .iter()
            .skip(screen.scroll)
            .take(visible)
            .cloned()
            .collect::<Vec<_>>()
    } else if loading {
        vec![Line::styled(format!("{spinner} Loading…"), theme::accent())]
    } else {
        vec![]
    };
    frame.render_widget(Paragraph::new(display).block(block), regions.preview);
    if !regions.footer.is_empty() {
        frame.render_widget(
            Paragraph::new(status).style(theme::status('M')),
            regions.footer,
        );
    }
}

/// Wrap styled preview text into physical rows, preferring whitespace breaks.
/// Continuation indentation and the marker are shared by both diff layouts.
pub fn wrap_spans(
    spans: crate::highlight::CodeLine,
    width: usize,
    base: ratatui::style::Style,
    gutter: usize,
    pad: bool,
) -> Vec<crate::highlight::CodeLine> {
    use unicode_segmentation::UnicodeSegmentation;
    let width = width.max(1);
    let len = spans.iter().map(|span| span.content.width()).sum::<usize>();
    if len <= width {
        let mut spans = spans;
        if pad && len < width {
            spans.push(Span::styled(" ".repeat(width - len), base));
        }
        return vec![spans];
    }
    let glyphs: Vec<_> = spans
        .iter()
        .flat_map(|span| {
            span.content
                .graphemes(true)
                .map(move |glyph| (glyph, span.style, glyph.width()))
        })
        .collect();
    let indent = if width > 5 {
        (gutter + 2).min(width - 4)
    } else {
        0
    };
    let marker = "↵";
    let marker_width = marker.width();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut remaining = len;
    while start < glyphs.len() {
        let prefix_width = if start > 0 { indent } else { 0 };
        let mut used = prefix_width;
        // Reserve a column for the marker only if the remaining text wraps.
        let limit = if remaining + prefix_width > width && width > marker_width {
            width - marker_width
        } else {
            width
        };
        let mut end = start;
        let mut checkpoint = None;
        while end < glyphs.len() {
            let (glyph, _, size) = glyphs[end];
            if used + size > limit && end > start {
                break;
            }
            used += size;
            end += 1;
            if glyph.chars().all(char::is_whitespace) {
                checkpoint = Some((end, used));
            }
        }
        if end < glyphs.len() {
            if let Some((boundary, boundary_width)) = checkpoint {
                // Avoid creating a mostly empty row when an identifier exceeds the panel width.
                if boundary_width >= width / 2 {
                    end = boundary;
                    used = boundary_width;
                }
            }
        }
        let mut line = Vec::<Span<'static>>::new();
        if prefix_width > 0 {
            line.push(Span::styled(" ".repeat(prefix_width), base));
        }
        for &(glyph, style, _) in &glyphs[start..end] {
            if let Some(last) = line.last_mut().filter(|s| s.style == style) {
                last.content.to_mut().push_str(glyph);
            } else {
                line.push(Span::styled(glyph.to_owned(), style));
            }
        }
        remaining -= used - prefix_width;
        let wraps = end < glyphs.len() && used + marker_width <= width;
        if wraps {
            let padding = width - used - marker_width;
            if padding > 0 {
                line.push(Span::styled(" ".repeat(padding), base));
            }
            line.push(Span::styled(
                marker,
                base.patch(theme::muted())
                    .add_modifier(ratatui::style::Modifier::DIM),
            ));
        } else if pad && used < width {
            line.push(Span::styled(" ".repeat(width - used), base));
        }
        lines.push(line);
        start = end;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panels_fill_terminal_and_share_divider() {
        let mut screen = Screen::new(Mode::Help, "Help".into(), String::new(), false);
        let area = Rect::new(0, 0, 120, 40);
        for placement in [Placement::Left, Placement::Top] {
            screen.placement = placement;
            let regions = panels(area, &screen, false);
            assert!(regions.footer.is_empty());
            assert_eq!(regions.preview.right(), area.right());
            assert_eq!(regions.preview.bottom(), area.bottom());
            if placement == Placement::Left {
                assert_eq!(regions.selector.right(), regions.preview.x);
                assert_eq!(regions.preview_border, Borders::LEFT);
            } else {
                assert_eq!(regions.selector.bottom(), regions.preview.y);
                assert_eq!(regions.preview_border, Borders::TOP);
            }
            let regions = panels(area, &screen, true);
            assert_eq!(regions.footer.height, 1);
            assert_eq!(regions.preview.bottom(), regions.footer.y);
        }
    }

    #[test]
    fn wrap_marks_continuations_and_preserves_text_styles() {
        let style = theme::status('A');
        let rows = wrap_spans(
            vec![Span::styled("alpha beta gamma", style)],
            10,
            Default::default(),
            0,
            false,
        );
        assert!(rows.len() > 1);
        for row in &rows[..rows.len() - 1] {
            assert_eq!(row.last().unwrap().content, "↵");
            assert_eq!(
                row.iter().map(|span| span.content.width()).sum::<usize>(),
                10
            );
        }
        assert_eq!(rows[1][0].content, "  ");
        assert!(!rows
            .last()
            .unwrap()
            .iter()
            .any(|span| span.content.contains('↵')));
        assert!(rows
            .iter()
            .all(|row| row.iter().map(|span| span.content.width()).sum::<usize>() <= 10));
        assert!(rows[1].iter().any(|span| span.style == style));
    }
}
