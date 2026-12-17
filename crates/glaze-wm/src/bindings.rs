//! The compositor key table and the drag-to-edge snap decision, shared by
//! glaze-compositor and glaze-x11 so both sessions use the same keys and zones.

use crate::keybindings::{Key, Mods};
use crate::{detect_zone, Rect};

/// Compositor bindings that mirror the Sway session's keys (sway.conf and
/// `glaze-snap`), checked before the `glaze-wm` keymap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompAction {
    Snap(crate::SnapZone),
    RestoreOrMinimize,
    Minimize,
    RestoreLastMinimized,
    ToggleFullscreen,
    SnapLayouts,
    ToggleOverview,
    ToggleFloating,
    Terminal,
    Exit,
    Lock,
}

/// The Glaze/Sway key table (Super = Mod4).
pub fn comp_binding(m: Mods, key: &Key) -> Option<CompAction> {
    use crate::SnapZone::*;
    let only_super = m.super_ && !m.ctrl && !m.alt && !m.shift;
    let super_shift = m.super_ && m.shift && !m.ctrl && !m.alt;
    let super_ctrl = m.super_ && m.ctrl && !m.shift && !m.alt;
    Some(match key {
        Key::Char('z') if only_super => CompAction::SnapLayouts,
        Key::Space if super_ctrl => CompAction::ToggleOverview,
        Key::Down if only_super => CompAction::RestoreOrMinimize,
        Key::Left if super_shift => CompAction::Snap(TopLeft),
        Key::Right if super_shift => CompAction::Snap(TopRight),
        Key::Left if super_ctrl => CompAction::Snap(BottomLeft),
        Key::Right if super_ctrl => CompAction::Snap(BottomRight),
        Key::Up if super_shift => CompAction::Snap(TopHalf),
        Key::Down if super_shift => CompAction::Snap(BottomHalf),
        Key::Char('c') if only_super => CompAction::Snap(Center),
        Key::Char('m') if only_super => CompAction::Minimize,
        Key::Char('m') if super_shift => CompAction::RestoreLastMinimized,
        Key::Char('f') if only_super => CompAction::ToggleFullscreen,
        Key::Space if super_shift => CompAction::ToggleFloating,
        Key::Enter if only_super => CompAction::Terminal,
        Key::Char('t') if m.ctrl && m.alt && !m.super_ && !m.shift => CompAction::Terminal,
        Key::Char('e') if super_shift => CompAction::Exit,
        Key::Char('l') if only_super => CompAction::Lock,
        _ => return None,
    })
}

/// Snap zone for a drag drop: halves left/right, quarters in the corners,
/// top edge = maximise. The bottom edge (the taskbar) does not snap.
pub fn drag_zone(p: (i32, i32), work_area: Rect) -> Option<crate::SnapZone> {
    use crate::SnapZone;
    match detect_zone(p, work_area)? {
        SnapZone::TopHalf => Some(SnapZone::Maximize),
        SnapZone::BottomHalf => None,
        z => Some(z),
    }
}

