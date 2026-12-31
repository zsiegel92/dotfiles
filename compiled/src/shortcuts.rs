//! Shared picker commands and their keyboard, CLI and help metadata.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Breadcrumbs,
    Refresh,
    Shortcuts,
    CycleLegend,
    Shrink,
    Grow,
    Layout,
    Copy,
}

pub struct Shortcut {
    pub command: Command,
    pub key: char,
    pub flag: Option<&'static str>,
    pub label: &'static str,
    pub description: &'static str,
}

pub const GLOBAL: &[Shortcut] = &[
    Shortcut {
        command: Command::Breadcrumbs,
        key: 'n',
        flag: Some("--no-breadcrumbs"),
        label: "breadcrumbs",
        description: "Toggle the parent trail in nested views.",
    },
    Shortcut {
        command: Command::Refresh,
        key: 'e',
        flag: Some("--refresh"),
        label: "refresh",
        description: "Reload the picker data and previews from their source.",
    },
    Shortcut {
        command: Command::Shortcuts,
        key: 'l',
        flag: Some("--shortcuts"),
        label: "shortcuts",
        description: "Open the searchable shortcut guide. Ctrl-L or Esc returns.",
    },
    Shortcut {
        command: Command::CycleLegend,
        key: 'v',
        flag: Some("--hide-legend"),
        label: "legend",
        description: "Cycle through hidden legend, compact legend and searchable commands.",
    },
    Shortcut {
        command: Command::Shrink,
        key: 'j',
        flag: Some("--shrink-selector"),
        label: "shrink",
        description: "Decrease the space allocated to the selector by 5%.",
    },
    Shortcut {
        command: Command::Grow,
        key: 'k',
        flag: Some("--grow-selector"),
        label: "grow",
        description: "Increase the space allocated to the selector by 5%.",
    },
    Shortcut {
        command: Command::Layout,
        key: 's',
        flag: Some("--side-by-side"),
        label: "layout",
        description: "Toggle the picker between beside and above the preview.",
    },
    Shortcut {
        command: Command::Copy,
        key: 'x',
        flag: None,
        label: "copy",
        description: "Copy the focused branch, path, commit ID or command.",
    },
];

pub fn keyboard(key: KeyEvent) -> Option<Command> {
    GLOBAL
        .iter()
        .find(|s| key.code == KeyCode::Char(s.key) && key.modifiers.contains(KeyModifiers::CONTROL))
        .map(|s| s.command)
}

pub fn flag(arg: &str) -> Option<Command> {
    GLOBAL
        .iter()
        .find(|s| s.flag == Some(arg))
        .map(|s| s.command)
}
