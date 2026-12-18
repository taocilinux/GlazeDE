//! Keyboard: keysym to [`glaze_wm::Key`], modifier state, and which key
//! combinations glaze-x11 grabs.

use glaze_wm::{Key, Mods};
use x11rb::connection::RequestConnection;
use x11rb::protocol::xkb::{self, BoolCtrl, ConnectionExt, PerClientFlag};
use x11rb::protocol::xproto::{KeyButMask, ModMask};

/// Keep held keys from generating synthetic releases on our connection.
pub fn enable_detectable_repeat(conn: &impl RequestConnection) -> crate::state::Res<()> {
    if conn
        .extension_information(xkb::X11_EXTENSION_NAME)?
        .is_some()
        && conn.xkb_use_extension(1, 0)?.reply()?.supported
    {
        let flag = PerClientFlag::DETECTABLE_AUTO_REPEAT;
        let none = BoolCtrl::from(0u32);
        conn.xkb_per_client_flags(xkb::ID::USE_CORE_KBD.into(), flag, flag, none, none, none)?
            .reply()?;
    }
    Ok(())
}

/// Keysyms glaze-x11 cares about.
pub mod sym {
    pub const TAB: u32 = 0xff09;
    pub const ISO_LEFT_TAB: u32 = 0xfe20;
    pub const RETURN: u32 = 0xff0d;
    pub const KP_ENTER: u32 = 0xff8d;
    pub const ESCAPE: u32 = 0xff1b;
    pub const SPACE: u32 = 0x20;
    pub const LEFT: u32 = 0xff51;
    pub const UP: u32 = 0xff52;
    pub const RIGHT: u32 = 0xff53;
    pub const DOWN: u32 = 0xff54;
    pub const HOME: u32 = 0xff50;
    pub const END: u32 = 0xff57;
    pub const PRIOR: u32 = 0xff55;
    pub const NEXT: u32 = 0xff56;
    pub const DELETE: u32 = 0xffff;
    pub const BACKSPACE: u32 = 0xff08;
    pub const F1: u32 = 0xffbe;
    pub const F12: u32 = 0xffc9;
    pub const F4: u32 = 0xffc1;
    pub const SUPER_L: u32 = 0xffeb;
    pub const SUPER_R: u32 = 0xffec;
    pub const ALT_L: u32 = 0xffe9;
    pub const ALT_R: u32 = 0xffea;
    pub const T: u32 = 0x74;
}

pub fn is_super(keysym: u32) -> bool {
    matches!(keysym, sym::SUPER_L | sym::SUPER_R)
}

/// Map a keysym to a [`Key`]. Letters are lower-cased like the keymap expects.
pub fn key_of(keysym: u32) -> Option<Key> {
    Some(match keysym {
        sym::TAB | sym::ISO_LEFT_TAB => Key::Tab,
        sym::ESCAPE => Key::Escape,
        sym::RETURN | sym::KP_ENTER => Key::Enter,
        sym::SPACE => Key::Space,
        sym::LEFT => Key::Left,
        sym::RIGHT => Key::Right,
        sym::UP => Key::Up,
        sym::DOWN => Key::Down,
        sym::HOME => Key::Home,
        sym::END => Key::End,
        sym::PRIOR => Key::PageUp,
        sym::NEXT => Key::PageDown,
        sym::DELETE => Key::Delete,
        sym::BACKSPACE => Key::Backspace,
        s if (sym::F1..=sym::F12).contains(&s) => Key::Function((s - sym::F1 + 1) as u8),
        s @ 0x21..=0x7e => Key::Char((s as u8 as char).to_ascii_lowercase()),
        _ => return None,
    })
}

/// Glaze modifiers from an X event state.
pub fn mods_of(state: KeyButMask) -> Mods {
    Mods {
        ctrl: state.contains(KeyButMask::CONTROL),
        alt: state.contains(KeyButMask::MOD1),
        shift: state.contains(KeyButMask::SHIFT),
        super_: state.contains(KeyButMask::MOD4),
    }
}

/// Lock modifiers a grab must ignore (Caps Lock, Num Lock on Mod2).
pub fn lock_variants() -> [ModMask; 4] {
    [
        ModMask::from(0u16),
        ModMask::LOCK,
        ModMask::M2,
        ModMask::LOCK | ModMask::M2,
    ]
}

/// Modifier sets under which every key is grabbed: Super belongs to Glaze, so
/// any Super combination goes to the window manager, as on Wayland.
pub fn super_grab_mods() -> Vec<ModMask> {
    let s = ModMask::M4;
    vec![
        s,
        s | ModMask::SHIFT,
        s | ModMask::CONTROL,
        s | ModMask::SHIFT | ModMask::CONTROL,
        s | ModMask::M1,
    ]
}

/// Non-Super combinations that are grabbed per key: (keysym, modifiers).
pub fn extra_grabs() -> Vec<(u32, ModMask)> {
    vec![
        (sym::SUPER_L, ModMask::from(0u16)),
        (sym::SUPER_R, ModMask::from(0u16)),
        (sym::TAB, ModMask::M1),
        (sym::TAB, ModMask::M1 | ModMask::SHIFT),
        (sym::F4, ModMask::M1),
        (sym::T, ModMask::CONTROL | ModMask::M1),
    ]
}

/// A keyboard mapping snapshot (`GetKeyboardMapping`).
#[derive(Debug, Default, Clone)]
pub struct KeyMap {
    pub min_keycode: u8,
    pub per_keycode: u8,
    pub syms: Vec<u32>,
}

impl KeyMap {
    /// First keysym of a keycode (the unshifted level).
    pub fn keysym(&self, keycode: u8) -> u32 {
        if keycode < self.min_keycode || self.per_keycode == 0 {
            return 0;
        }
        let i = (keycode - self.min_keycode) as usize * self.per_keycode as usize;
        self.syms.get(i).copied().unwrap_or(0)
    }

    /// Keycodes that produce `keysym` on any level.
    pub fn keycodes(&self, keysym: u32) -> Vec<u8> {
        if self.per_keycode == 0 {
            return Vec::new();
        }
        self.syms
            .chunks(self.per_keycode as usize)
            .enumerate()
            .filter(|(_, c)| c.contains(&keysym))
            .map(|(i, _)| self.min_keycode + i as u8)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_are_lowercased_and_digits_kept() {
        assert_eq!(key_of(0x41), Some(Key::Char('a')));
        assert_eq!(key_of(0x7a), Some(Key::Char('z')));
        assert_eq!(key_of(0x31), Some(Key::Char('1')));
        assert_eq!(key_of(sym::ISO_LEFT_TAB), Some(Key::Tab));
        assert_eq!(key_of(sym::F4), Some(Key::Function(4)));
        assert_eq!(key_of(sym::ALT_L), None);
    }

    #[test]
    fn super_shift_state_maps() {
        let m = mods_of(KeyButMask::MOD4 | KeyButMask::SHIFT | KeyButMask::MOD2);
        assert!(m.super_ && m.shift && !m.ctrl && !m.alt);
    }

    #[test]
    fn keymap_lookup() {
        let km = KeyMap {
            min_keycode: 8,
            per_keycode: 2,
            syms: vec![0, 0, 0x61, 0x41, sym::TAB, sym::ISO_LEFT_TAB],
        };
        assert_eq!(km.keysym(9), 0x61);
        assert_eq!(km.keycodes(sym::ISO_LEFT_TAB), vec![10]);
        assert_eq!(km.keysym(3), 0);
    }
}
