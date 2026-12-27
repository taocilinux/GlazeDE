//! Embedded artwork: ink glyphs (Glaze ink set plus settings-only glyphs in
//! the same 24 px / 1.5 px style), Material page icons and the Taoci logo.
//! Embedding keeps the binary self-contained when it is copied to
//! `~/.local/bin`.
//!
//! Glyphs are plain SVG with `currentColor`; [`colored`] substitutes a token
//! colour before the SVG is rasterised (GTK symbolic recolouring breaks the
//! ink strokes).

/// (name, svg) for every glyph.
pub const ICONS: &[(&str, &str)] = &[
    // Google Material Icons, rounded (Apache 2.0, see material/LICENSE).
    (
        "material/wifi",
        include_str!("../resources/icons/material/wifi.svg"),
    ),
    (
        "material/format-paint",
        include_str!("../resources/icons/material/format-paint.svg"),
    ),
    (
        "material/palette",
        include_str!("../resources/icons/material/palette.svg"),
    ),
    (
        "material/wallpaper",
        include_str!("../resources/icons/material/wallpaper.svg"),
    ),
    (
        "material/lock",
        include_str!("../resources/icons/material/lock.svg"),
    ),
    (
        "material/login",
        include_str!("../resources/icons/material/login.svg"),
    ),
    (
        "material/animation",
        include_str!("../resources/icons/material/animation.svg"),
    ),
    (
        "material/call-to-action",
        include_str!("../resources/icons/material/call-to-action.svg"),
    ),
    (
        "material/apps",
        include_str!("../resources/icons/material/apps.svg"),
    ),
    (
        "material/space-dashboard",
        include_str!("../resources/icons/material/space-dashboard.svg"),
    ),
    (
        "material/monitor",
        include_str!("../resources/icons/material/monitor.svg"),
    ),
    (
        "material/keyboard",
        include_str!("../resources/icons/material/keyboard.svg"),
    ),
    (
        "material/volume-up",
        include_str!("../resources/icons/material/volume-up.svg"),
    ),
    (
        "material/lan",
        include_str!("../resources/icons/material/lan.svg"),
    ),
    (
        "material/bluetooth",
        include_str!("../resources/icons/material/bluetooth.svg"),
    ),
    (
        "material/bolt",
        include_str!("../resources/icons/material/bolt.svg"),
    ),
    (
        "material/widgets",
        include_str!("../resources/icons/material/widgets.svg"),
    ),
    (
        "material/info",
        include_str!("../resources/icons/material/info.svg"),
    ),
    (
        "wallpaper",
        include_str!("../resources/icons/wallpaper.svg"),
    ),
    ("display", include_str!("../resources/icons/display.svg")),
    ("undo", include_str!("../resources/icons/undo.svg")),
    ("import", include_str!("../resources/icons/import.svg")),
    ("export", include_str!("../resources/icons/export.svg")),
    ("reset", include_str!("../resources/icons/reset.svg")),
    ("warning", include_str!("../resources/icons/warning.svg")),
    ("grip", include_str!("../resources/icons/grip.svg")),
    ("plus", include_str!("../resources/icons/plus.svg")),
    ("check", include_str!("../resources/icons/check.svg")),
    ("close", include_str!("../resources/icons/close.svg")),
    ("arrow-up", include_str!("../resources/icons/arrow-up.svg")),
    (
        "arrow-down",
        include_str!("../resources/icons/arrow-down.svg"),
    ),
    ("sun", include_str!("../resources/icons/sun.svg")),
    ("moon", include_str!("../resources/icons/moon.svg")),
    (
        "layout-float",
        include_str!("../../../assets/icons/ink/stroke-1.5/layout-float.svg"),
    ),
    (
        "volume-mute",
        include_str!("../../../assets/icons/ink/stroke-1.5/volume-mute.svg"),
    ),
    (
        "network-wifi",
        include_str!("../../../assets/icons/ink/stroke-1.5/network-wifi.svg"),
    ),
    (
        "network-off",
        include_str!("../../../assets/icons/ink/stroke-1.5/network-off.svg"),
    ),
    (
        "power",
        include_str!("../../../assets/icons/ink/stroke-1.5/power.svg"),
    ),
    (
        "search",
        include_str!("../../../assets/icons/ink/stroke-1.5/search.svg"),
    ),
    (
        "settings",
        include_str!("../../../assets/icons/ink/stroke-1.5/settings.svg"),
    ),
    (
        "battery-full",
        include_str!("../../../assets/icons/ink/stroke-1.5/battery-full.svg"),
    ),
    (
        "battery-charging",
        include_str!("../../../assets/icons/ink/stroke-1.5/battery-charging.svg"),
    ),
    (
        "battery-empty",
        include_str!("../../../assets/icons/ink/stroke-1.5/battery-empty.svg"),
    ),
    (
        "folder",
        include_str!("../../../assets/icons/ink/stroke-1.5/folder.svg"),
    ),
    (
        "terminal",
        include_str!("../../../assets/icons/ink/stroke-1.5/terminal.svg"),
    ),
    (
        "browser",
        include_str!("../../../assets/icons/ink/stroke-1.5/browser.svg"),
    ),
    (
        "pin",
        include_str!("../../../assets/icons/ink/stroke-1.5/pin.svg"),
    ),
    (
        "clock",
        include_str!("../../../assets/icons/ink/stroke-1.5/clock.svg"),
    ),
    (
        "chevron-right",
        include_str!("../../../assets/icons/ink/stroke-1.5/chevron-right.svg"),
    ),
    (
        "bell",
        include_str!("../../../assets/icons/ink/stroke-1.5/bell.svg"),
    ),
];

/// The SVG source of a glyph.
pub fn icon(name: &str) -> Option<&'static str> {
    ICONS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

/// Substitute the stroke colour (`#rrggbb`) for `currentColor`.
pub fn colored(svg: &str, hex: &str) -> String {
    svg.replace("currentColor", hex)
}

/// Taoci logo variants (copied from the approved brand kit, concept C).
pub const TAOCI_LOCKUP_FULL: &str = include_str!("../resources/brand/taoci-lockup-full.svg");
pub const TAOCI_LOCKUP_FULL_ON_DARK: &str =
    include_str!("../resources/brand/taoci-lockup-full-on-dark.svg");

/// Neutral Glaze symbol (jade tile, 24 px nominal size) for non-Taoci systems.
pub const GLAZE_SYMBOL: &str = include_str!("../resources/brand/glaze-symbol.svg");
pub const GLAZE_SYMBOL_ON_DARK: &str = include_str!("../resources/brand/glaze-symbol-on-dark.svg");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_icon_exists_and_uses_current_color() {
        for p in crate::catalog::Page::ALL {
            let svg = icon(p.icon()).unwrap_or_else(|| panic!("missing icon {}", p.icon()));
            assert!(svg.contains("currentColor"));
            assert!(colored(svg, "#123456").contains("#123456"));
            assert!(!colored(svg, "#123456").contains("currentColor"));
        }
        assert!(TAOCI_LOCKUP_FULL.contains("Taoci GNU/Linux"));
        // about.rs rescales the symbol by replacing this exact size.
        for svg in [GLAZE_SYMBOL, GLAZE_SYMBOL_ON_DARK] {
            assert!(svg.contains("width=\"24\" height=\"24\""));
        }
        // about.rs rescales the lockup by replacing this exact size.
        for svg in [TAOCI_LOCKUP_FULL, TAOCI_LOCKUP_FULL_ON_DARK] {
            assert!(svg.contains("width=\"1016\" height=\"256\""));
        }
    }
}
