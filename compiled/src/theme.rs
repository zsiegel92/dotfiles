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
pub fn diff_marker(added: bool) -> Style {
    diff_background(added).fg(if added { ADDED } else { REMOVED })
}
/// Scope-based syntax colors shared by ordinary files and both diff layouts.
/// Warm strings and cool identifiers retain their contrast on red/green fills.
pub fn syntax_theme() -> syntect::highlighting::Theme {
    use syntect::highlighting::{Color, FontStyle, StyleModifier, Theme, ThemeItem, ThemeSettings};

    let rgb = |(r, g, b)| Color { r, g, b, a: 255 };
    let rules = [
        (
            "comment, punctuation.definition.comment",
            (155, 177, 154),
            FontStyle::ITALIC,
        ),
        (
            "string, punctuation.definition.string",
            (255, 190, 146),
            FontStyle::empty(),
        ),
        (
            "constant.numeric, constant.language, constant.character, constant.other",
            (177, 226, 161),
            FontStyle::empty(),
        ),
        ("keyword, storage", (219, 169, 255), FontStyle::empty()),
        ("keyword.operator", (145, 205, 242), FontStyle::empty()),
        (
            "storage.type, entity.name.type, entity.name.class, support.type, support.class",
            (112, 222, 206),
            FontStyle::empty(),
        ),
        (
            "entity.name.function, support.function, variable.function",
            (255, 224, 147),
            FontStyle::empty(),
        ),
        (
            "variable, meta.function.parameters",
            (156, 212, 255),
            FontStyle::empty(),
        ),
        (
            "variable.language, support.constant",
            (145, 205, 242),
            FontStyle::empty(),
        ),
        ("punctuation", (159, 181, 198), FontStyle::empty()),
        ("entity.name.tag", (145, 205, 242), FontStyle::empty()),
        (
            "entity.other.attribute-name",
            (255, 224, 147),
            FontStyle::empty(),
        ),
        ("markup.heading", (145, 205, 242), FontStyle::BOLD),
        ("markup.bold", (255, 224, 147), FontStyle::BOLD),
        ("invalid", (255, 129, 143), FontStyle::UNDERLINE),
    ];

    Theme {
        name: Some("fz".into()),
        settings: ThemeSettings {
            foreground: Some(rgb((213, 224, 231))),
            ..ThemeSettings::default()
        },
        scopes: rules
            .into_iter()
            .map(|(scope, color, font_style)| ThemeItem {
                scope: scope.parse().expect("valid bundled syntax scope"),
                style: StyleModifier {
                    foreground: Some(rgb(color)),
                    font_style: Some(font_style),
                    background: None,
                },
            })
            .collect(),
        ..Theme::default()
    }
}

pub fn syntax(style: syntect::highlighting::Style, default: syntect::highlighting::Color) -> Style {
    use syntect::highlighting::FontStyle;
    let mut result = Style::default();
    // Inherit the terminal's foreground for ordinary code.
    if style.foreground != default {
        let c = style.foreground;
        result = result.fg(Color::Rgb(c.r, c.g, c.b));
    }
    if style.font_style.contains(FontStyle::BOLD) {
        result = result.add_modifier(Modifier::BOLD);
    }
    if style.font_style.contains(FontStyle::ITALIC) {
        result = result.add_modifier(Modifier::ITALIC);
    }
    if style.font_style.contains(FontStyle::UNDERLINE) {
        result = result.add_modifier(Modifier::UNDERLINED);
    }
    result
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
