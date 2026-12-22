//! Shared picker commands and their keyboard, CLI and help metadata.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Refresh,
    Shortcuts,
    HideLegend,
    Shrink,
    Grow,
}

pub struct Shortcut {
    pub command: Command,
    pub key: char,
    pub flag: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

pub const GLOBAL: &[Shortcut] = &[
    Shortcut {
        command: Command::Refresh,
        key: 'e',
        flag: "--refresh",
        label: "refresh",
        description: "Reload the picker data and previews from their source.",
    },
    Shortcut {
        command: Command::Shortcuts,
        key: 'l',
        flag: "--shortcuts",
        label: "shortcuts",
        description: "Open the searchable shortcut guide. Ctrl-L or Esc returns.",
    },
    Shortcut {
        command: Command::HideLegend,
        key: 'v',
        flag: "--hide-legend",
        label: "legend",
        description: "Toggle the compact shortcut legend.",
    },
    Shortcut {
        command: Command::Shrink,
        key: 'j',
        flag: "--shrink-selector",
        label: "shrink",
        description: "Decrease the space allocated to the selector by 5%.",
    },
    Shortcut {
        command: Command::Grow,
        key: 'k',
        flag: "--grow-selector",
        label: "grow",
        description: "Increase the space allocated to the selector by 5%.",
    },
];

pub fn keyboard(key: KeyEvent) -> Option<Command> {
    GLOBAL
        .iter()
        .find(|s| key.code == KeyCode::Char(s.key) && key.modifiers.contains(KeyModifiers::CONTROL))
        .map(|s| s.command)
}

pub fn flag(arg: &str) -> Option<Command> {
    GLOBAL.iter().find(|s| s.flag == arg).map(|s| s.command)
}
