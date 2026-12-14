//! Read-only reference for the native Glaze shortcuts.

use glaze_wm::keybindings::{Binding, Key};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One chord.
    Single,
    /// A modifier prefix applied to the digits 1..=9.
    Family,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Action {
    pub entry_id: &'static str,
    pub title: &'static str,
    pub keywords: &'static str,
    pub default: &'static str,
    pub kind: Kind,
}

const fn a(
    entry_id: &'static str,
    title: &'static str,
    keywords: &'static str,
    default: &'static str,
    kind: Kind,
) -> Action {
    Action {
        entry_id,
        title,
        keywords,
        default,
        kind,
    }
}

use Kind::{Family, Single};

pub const ACTIONS: [Action; 24] = [
    a(
        "keys.snap-layouts",
        "Snap layouts",
        "shortcut snap assist split",
        "super+z",
        Single,
    ),
    a(
        "keys.task-view",
        "Task View",
        "shortcut mission control overview three finger swipe desktops",
        "super+ctrl+space",
        Single,
    ),
    a(
        "keys.close-window",
        "Close window",
        "shortcut quit kill",
        "super+shift+q",
        Single,
    ),
    a(
        "keys.close-window-alt",
        "Close window (alternate)",
        "shortcut quit kill alt f4",
        "alt+f4",
        Single,
    ),
    a(
        "keys.toggle-maximize",
        "Maximise or restore",
        "shortcut maximize zoom",
        "super+up",
        Single,
    ),
    a(
        "keys.snap-left",
        "Snap to left half",
        "shortcut snap half tile",
        "super+left",
        Single,
    ),
    a(
        "keys.snap-right",
        "Snap to right half",
        "shortcut snap half tile",
        "super+right",
        Single,
    ),
    a(
        "keys.restore-or-minimize",
        "Restore or minimise window",
        "shortcut unsnap hide",
        "super+down",
        Single,
    ),
    a(
        "keys.snap-top-left",
        "Snap to top-left quarter",
        "shortcut snap tile",
        "super+shift+left",
        Single,
    ),
    a(
        "keys.snap-top-right",
        "Snap to top-right quarter",
        "shortcut snap tile",
        "super+shift+right",
        Single,
    ),
    a(
        "keys.snap-bottom",
        "Snap to bottom half",
        "shortcut snap tile",
        "super+shift+down",
        Single,
    ),
    a(
        "keys.toggle-tiling",
        "Toggle tiling (workspace)",
        "shortcut tile float stacking",
        "super+t",
        Single,
    ),
    a(
        "keys.toggle-tiling-global",
        "Toggle tiling (everywhere)",
        "shortcut tile float global",
        "super+shift+t",
        Single,
    ),
    a(
        "keys.minimize",
        "Minimise window",
        "shortcut minimize hide",
        "super+h",
        Single,
    ),
    a(
        "keys.cycle-windows",
        "Switch windows",
        "shortcut alt tab cycle",
        "alt+tab",
        Single,
    ),
    a(
        "keys.cycle-windows-back",
        "Switch windows backwards",
        "shortcut alt shift tab cycle",
        "alt+shift+tab",
        Single,
    ),
    a(
        "keys.launcher",
        "Open the launcher",
        "shortcut launcher search apps",
        "super+space",
        Single,
    ),
    a(
        "keys.next-workspace",
        "Next workspace",
        "shortcut desktop virtual",
        "super+tab",
        Single,
    ),
    a(
        "keys.prev-workspace",
        "Previous workspace",
        "shortcut desktop virtual",
        "super+shift+tab",
        Single,
    ),
    a(
        "keys.switch-workspace",
        "Go to workspace 1-9",
        "shortcut desktop virtual number",
        "super",
        Family,
    ),
    a(
        "keys.move-to-workspace",
        "Move window to workspace 1-9",
        "shortcut send desktop number",
        "super+shift",
        Family,
    ),
    a(
        "keys.terminal",
        "Open terminal",
        "shortcut console foot",
        "super+return",
        Single,
    ),
    a(
        "keys.fullscreen",
        "Toggle fullscreen",
        "shortcut full screen",
        "super+f",
        Single,
    ),
    a(
        "keys.exit-session",
        "Exit session",
        "shortcut log out quit compositor",
        "ctrl+alt+backspace",
        Single,
    ),
];

impl Action {
    fn binding(self) -> Binding {
        let chord = match self.kind {
            Single => Binding::parse(self.default),
            Family => Binding::parse(&format!("{}+1", self.default)),
        };
        chord.expect("default shortcut parses")
    }

    pub fn display(self) -> String {
        let binding = self.binding();
        let mods = binding.mods;
        let mut parts = Vec::new();
        for (active, label) in [
            (mods.ctrl, "Ctrl"),
            (mods.alt, "Alt"),
            (mods.super_, "Super"),
            (mods.shift, "Shift"),
        ] {
            if active {
                parts.push(label);
            }
        }
        let key = match (self.kind, binding.key) {
            (Family, _) => "1…9".to_string(),
            (_, Key::Char(c)) => c.to_ascii_uppercase().to_string(),
            (_, Key::Enter) => "Return".into(),
            (_, Key::PageUp) => "Page Up".into(),
            (_, Key::PageDown) => "Page Down".into(),
            (_, Key::Function(n)) => format!("F{n}"),
            (_, key) => format!("{key:?}"),
        };
        parts.push(&key);
        parts.join("+")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn reference_covers_the_wm_keymap_without_duplicate_chords() {
        let mut chords = HashSet::new();
        for action in ACTIONS {
            let binding = action.binding();
            match action.kind {
                Single => assert!(chords.insert(binding)),
                Family => {
                    for digit in '1'..='9' {
                        assert!(chords.insert(Binding::new(binding.mods, Key::Char(digit))));
                    }
                }
            }
        }
        let keymap = glaze_wm::keybindings::Keymap::default_glaze();
        for (binding, _) in keymap.iter() {
            assert!(chords.contains(binding), "missing shortcut {binding:?}");
        }
    }
}
