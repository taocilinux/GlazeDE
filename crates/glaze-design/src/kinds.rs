//! Theme family and colour scheme selectors.
//!
//! Moved from `glaze-common::config` in design system v2; `glaze-common`
//! re-exports both so existing `glaze_common::config::{ThemeKind, ColorScheme}`
//! paths keep working.

use serde::{Deserialize, Serialize};

/// Visual theme family (`GLAZE.md` §3.2, `docs/decisions.md` Q7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeKind {
    /// Flat cut paper with hairline ink strokes. The default.
    #[default]
    Clay,
    /// Heritage Windows-2000-inspired token set on the same layout.
    Classic,
    /// Celadon glaze on near-black: Glaze's own look, the default on every
    /// distribution except Taoci. Dark only for now.
    Celadon,
}

impl ThemeKind {
    /// Stable slug used in config and CLI flags.
    pub const fn slug(self) -> &'static str {
        match self {
            ThemeKind::Clay => "clay",
            ThemeKind::Classic => "classic",
            ThemeKind::Celadon => "celadon",
        }
    }

    /// Human display label.
    pub const fn label(self) -> &'static str {
        match self {
            ThemeKind::Clay => "Glaze Clay",
            ThemeKind::Classic => "Glaze Classic",
            ThemeKind::Celadon => "Glaze Celadon",
        }
    }

    /// Parse from a slug (`clay` / `classic` / `celadon`), case-insensitively.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "clay" | "glaze-clay" | "glaze_clay" => Some(ThemeKind::Clay),
            "classic" | "glaze-classic" | "glaze_classic" => Some(ThemeKind::Classic),
            "celadon" | "glaze-celadon" | "glaze_celadon" => Some(ThemeKind::Celadon),
            _ => None,
        }
    }

    /// Flat surfaces with hairline edges (everything but the bevelled Classic).
    pub const fn is_flat(self) -> bool {
        !matches!(self, ThemeKind::Classic)
    }

    /// Every theme, in preference order.
    pub const ALL: [ThemeKind; 3] = [ThemeKind::Clay, ThemeKind::Classic, ThemeKind::Celadon];
}

/// Light/dark colour scheme. Dark is a deliberate palette, not an inversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ColorScheme {
    #[default]
    Light,
    Dark,
}

impl ColorScheme {
    pub const fn slug(self) -> &'static str {
        match self {
            ColorScheme::Light => "light",
            ColorScheme::Dark => "dark",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            ColorScheme::Light => "Light",
            ColorScheme::Dark => "Dark",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "light" => Some(ColorScheme::Light),
            "dark" => Some(ColorScheme::Dark),
            _ => None,
        }
    }

    pub const ALL: [ColorScheme; 2] = [ColorScheme::Light, ColorScheme::Dark];
}
