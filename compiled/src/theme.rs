//! Shared terminal palette and semantic styles for pickers and previews.
//! Leave the terminal background and normal foreground inherited.
use ratatui::style::{Color, Modifier, Style};

pub const ACCENT: Color = Color::Rgb(127, 181, 206);
pub const MUTED: Color = Color::Rgb(138, 153, 170);
pub const BORDER: Color = Color::Rgb(82, 98, 115);
pub const SELECTION: Color = Color::Rgb(45, 58, 73);
pub const ADDED: Color = Color::Rgb(143, 199, 151);
pub const REMOVED: Color = Color::Rgb(235, 142, 147);
pub const MODIFIED: Color = Color::Rgb(222, 187, 125);
pub const ADD_BACKGROUND: Color = Color::Rgb(31, 47, 40);
pub const REMOVE_BACKGROUND: Color = Color::Rgb(54, 37, 45);
pub const DIFF_TEXT: Color = Color::Rgb(213, 224, 231);
pub const MATCH: Color = Color::Rgb(255, 214, 102);

pub fn accent() -> Style {
    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
}
pub fn muted() -> Style {
    Style::default().fg(MUTED)
}
pub fn border() -> Style {
    Style::default().fg(BORDER)
}
pub fn selection() -> Style {
    Style::default().bg(SELECTION).add_modifier(Modifier::BOLD)
}
pub fn matched() -> Style {
    Style::default().fg(MATCH).add_modifier(Modifier::BOLD)
}
pub fn status(status: char) -> Style {
    Style::default().fg(match status {
        'A' | '?' => ADDED,
        'D' => REMOVED,
        'M' | 'T' => MODIFIED,
        'U' => REMOVED,
        _ => ACCENT,
    })
}
pub fn diff_background(added: bool) -> Style {
    Style::default().fg(DIFF_TEXT).bg(if added {
        ADD_BACKGROUND
    } else {
        REMOVE_BACKGROUND
    })
}
pub fn inline_diff(added: bool) -> Style {
    Style::default().bg(if added {
        Color::Rgb(48, 77, 56)
    } else {
        Color::Rgb(91, 48, 57)
    })
}
pub fn diff_marker(added: bool) -> Style {
    diff_background(added).fg(if added { ADDED } else { REMOVED })
}
/// Scope-based syntax colors shared by ordinary files and both diff layouts.
/// Warm strings and cool identifiers retain their contrast on red/green fills.
pub fn syntax(name: &str) -> Style {
    let base = name.split('.').next().unwrap_or(name);
    let color = match base {
        "comment" => Color::Rgb(155, 177, 154),
        "string" => Color::Rgb(255, 190, 146),
        "constant" | "number" | "boolean" => Color::Rgb(177, 226, 161),
        "keyword" => Color::Rgb(219, 169, 255),
        "operator" => Color::Rgb(145, 205, 242),
        "type" | "constructor" => Color::Rgb(112, 222, 206),
        "function" | "attribute" => Color::Rgb(255, 224, 147),
        "variable" | "property" => Color::Rgb(156, 212, 255),
        "punctuation" => Color::Rgb(159, 181, 198),
        "tag" | "namespace" => Color::Rgb(145, 205, 242),
        "invalid" | "error" => Color::Rgb(255, 129, 143),
        _ => return Style::default(),
    };
    let style = Style::default().fg(color);
    if base == "comment" {
        style.add_modifier(Modifier::ITALIC)
    } else {
        style
    }
}

/// A change's status and line counts use the same colors in any picker or
/// branch summary. The path inherits the terminal foreground.
pub fn change_spans(
    status_code: char,
    path: &str,
    stats: Option<(usize, usize)>,
    show_stats: bool,
) -> Vec<ratatui::text::Span<'static>> {
    use ratatui::text::Span;
    let mut spans = vec![Span::styled(
        format!("({status_code}) "),
        status(status_code),
    )];
    if let Some((directory, filename)) = path.rsplit_once('/') {
        spans.push(Span::styled(format!("{directory}/"), muted()));
        spans.push(Span::raw(filename.to_owned()));
    } else {
        spans.push(Span::raw(path.to_owned()));
    }
    if show_stats {
        let (added, removed) = stats
            .map(|(a, d)| (a.to_string(), d.to_string()))
            .unwrap_or_else(|| ("?".into(), "?".into()));
        spans.extend([
            Span::styled("  (", muted()),
            Span::styled(format!("+{added}"), status('A')),
            Span::raw(" "),
            Span::styled(format!("-{removed}"), status('D')),
            Span::styled(")", muted()),
        ]);
    }
    spans
}
