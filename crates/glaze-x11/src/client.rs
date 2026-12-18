//! A managed X client and the properties read from it.

use glaze_wm::frame::{Insets, TitleState};
use glaze_wm::Rect;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};

use crate::atoms::Atoms;

/// What kind of window this is, from `_NET_WM_WINDOW_TYPE` and friends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Normal,
    Dialog,
    Utility,
    Splash,
    /// Docks, panels and `_GLAZE_LAYER` surfaces: placed by their own rules,
    /// never framed, never in the window list.
    Dock,
    Desktop,
    Notification,
}

impl Kind {
    pub fn managed(self) -> bool {
        matches!(
            self,
            Kind::Normal | Kind::Dialog | Kind::Utility | Kind::Splash
        )
    }
}

/// Size hints from `WM_NORMAL_HINTS` (only what the WM uses).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SizeHints {
    pub min: Option<(i32, i32)>,
    pub max: Option<(i32, i32)>,
    pub user_position: bool,
}

impl SizeHints {
    pub fn fixed(&self) -> bool {
        matches!((self.min, self.max), (Some(a), Some(b)) if a == b && a.0 > 0)
    }
}

/// Everything read from a client when it maps.
#[derive(Debug, Clone)]
pub struct Props {
    pub title: String,
    pub app_id: Option<String>,
    pub kind: Kind,
    pub transient_for: Option<Window>,
    /// `_MOTIF_WM_HINTS` asks for no decorations (GTK4 and other CSD apps).
    pub undecorated: bool,
    pub delete: bool,
    pub take_focus: bool,
    pub ping: bool,
    /// `WM_HINTS` input field (true when absent).
    pub input: bool,
    pub hints: SizeHints,
    pub fullscreen: bool,
    pub maximized: bool,
}

/// One managed top-level.
#[derive(Debug)]
pub struct Client {
    /// The id in `glaze_wm::wm::WindowManager`.
    pub id: String,
    pub win: Window,
    pub frame: Window,
    /// Input-only window under the frame: the invisible resize band.
    pub handle: Window,
    pub props: Props,
    /// Draws a Glaze frame (title bar and border).
    pub framed: bool,
    /// `_GTK_FRAME_EXTENTS` (left, right, top, bottom): the client-side shadow
    /// a CSD window draws around itself.
    pub extents: [i32; 4],
    /// Frame window geometry on screen, the grab band included.
    pub frame_rect: Option<Rect>,
    /// Last client size told to the client.
    pub client_rect: Option<Rect>,
    pub mapped: bool,
    /// Has been on screen at least once (the next show is not an open).
    pub shown_once: bool,
    /// Left the screen by minimising (the next show is a restore).
    pub minimized: bool,
    /// Unmap notifications we caused (reparenting a mapped window).
    pub ignore_unmaps: u32,
    /// Last painted title bar, so it is repainted only on change.
    pub painted: Option<TitleState>,
    /// Last `_NET_WM_STATE` written.
    pub net_state: Vec<u32>,
}

/// Insets between the window manager's outer rect and the client window.
/// Glaze frames add a title bar and border; client-side decorated windows
/// subtract their own shadow, so snapping lines up their visible edges.
pub fn insets_for(framed: bool, fullscreen: bool, extents: [i32; 4]) -> Insets {
    if fullscreen {
        Insets::NONE
    } else if framed {
        Insets::FRAMED
    } else {
        let [l, r, t, b] = extents;
        Insets {
            top: -t,
            bottom: -b,
            left: -l,
            right: -r,
        }
    }
}

/// `_GTK_FRAME_EXTENTS` of a window, or zeros.
pub fn read_extents<C: Connection>(conn: &C, atoms: &Atoms, win: Window) -> [i32; 4] {
    let v = prop32(
        conn,
        win,
        atoms._GTK_FRAME_EXTENTS,
        AtomEnum::CARDINAL.into(),
    );
    if v.len() < 4 {
        return [0; 4];
    }
    let c = |x: u32| (x as i32).clamp(0, 200);
    [c(v[0]), c(v[1]), c(v[2]), c(v[3])]
}

/// Width of the invisible resize band around a frame (0 when it cannot be
/// resized from the edges).
pub fn grab_band(framed: bool, resizable: bool, maximized: bool, fullscreen: bool) -> i32 {
    if framed && resizable && !maximized && !fullscreen {
        glaze_wm::frame::RESIZE_GRAB
    } else {
        0
    }
}

fn prop<C: Connection>(conn: &C, win: Window, atom: u32, ty: u32, len: u32) -> Option<Vec<u8>> {
    let r = conn
        .get_property(false, win, atom, ty, 0, len)
        .ok()?
        .reply()
        .ok()?;
    (r.format != 0).then_some(r.value)
}

fn prop32<C: Connection>(conn: &C, win: Window, atom: u32, ty: u32) -> Vec<u32> {
    let r = conn
        .get_property(false, win, atom, ty, 0, 64)
        .ok()
        .and_then(|c| c.reply().ok());
    match r {
        Some(r) if r.format == 32 => r.value32().map(|v| v.collect()).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The window title: `_NET_WM_NAME` (UTF-8), else `WM_NAME` (Latin-1).
pub fn read_title<C: Connection>(conn: &C, atoms: &Atoms, win: Window) -> String {
    if let Some(v) = prop(conn, win, atoms._NET_WM_NAME, atoms.UTF8_STRING, 256) {
        return String::from_utf8_lossy(&v).into_owned();
    }
    prop(
        conn,
        win,
        AtomEnum::WM_NAME.into(),
        AtomEnum::ANY.into(),
        256,
    )
    .map(|v| v.iter().map(|&b| b as char).collect())
    .unwrap_or_default()
}

fn read_class<C: Connection>(conn: &C, atoms: &Atoms, win: Window) -> Option<String> {
    let v = prop(conn, win, atoms.WM_CLASS, AtomEnum::STRING.into(), 64)?;
    // "instance\0Class\0": the class names the app.
    let parts: Vec<&[u8]> = v.split(|b| *b == 0).filter(|p| !p.is_empty()).collect();
    parts
        .get(1)
        .or(parts.first())
        .map(|p| String::from_utf8_lossy(p).into_owned())
}

pub fn read_kind<C: Connection>(conn: &C, atoms: &Atoms, win: Window) -> Kind {
    if prop(conn, win, atoms._GLAZE_LAYER, AtomEnum::ANY.into(), 1).is_some() {
        return Kind::Dock;
    }
    for t in prop32(conn, win, atoms._NET_WM_WINDOW_TYPE, AtomEnum::ATOM.into()) {
        let k = match t {
            t if t == atoms._NET_WM_WINDOW_TYPE_NORMAL => Kind::Normal,
            t if t == atoms._NET_WM_WINDOW_TYPE_DIALOG => Kind::Dialog,
            t if t == atoms._NET_WM_WINDOW_TYPE_UTILITY
                || t == atoms._NET_WM_WINDOW_TYPE_TOOLBAR =>
            {
                Kind::Utility
            }
            t if t == atoms._NET_WM_WINDOW_TYPE_SPLASH => Kind::Splash,
            t if t == atoms._NET_WM_WINDOW_TYPE_DOCK => Kind::Dock,
            t if t == atoms._NET_WM_WINDOW_TYPE_DESKTOP => Kind::Desktop,
            t if t == atoms._NET_WM_WINDOW_TYPE_NOTIFICATION => Kind::Notification,
            _ => continue,
        };
        return k;
    }
    Kind::Normal
}

/// Read a client's properties once, when it maps.
pub fn read_props<C: Connection>(conn: &C, atoms: &Atoms, win: Window) -> Props {
    let mut kind = read_kind(conn, atoms, win);
    let transient_for = prop32(
        conn,
        win,
        AtomEnum::WM_TRANSIENT_FOR.into(),
        AtomEnum::WINDOW.into(),
    )
    .first()
    .copied()
    .filter(|w| *w != 0);
    if transient_for.is_some() && kind == Kind::Normal {
        kind = Kind::Dialog;
    }
    // _MOTIF_WM_HINTS: flags, functions, decorations, input_mode, status.
    let motif = prop32(conn, win, atoms._MOTIF_WM_HINTS, atoms._MOTIF_WM_HINTS);
    let undecorated = motif.len() >= 3 && motif[0] & 2 != 0 && motif[2] == 0;
    let protocols = prop32(conn, win, atoms.WM_PROTOCOLS, AtomEnum::ATOM.into());
    // WM_HINTS: flags, input, ...
    let wm_hints = prop32(
        conn,
        win,
        AtomEnum::WM_HINTS.into(),
        AtomEnum::WM_HINTS.into(),
    );
    let input = !(wm_hints.len() >= 2 && wm_hints[0] & 1 != 0 && wm_hints[1] == 0);
    let hints = read_size_hints(conn, win);
    let state = prop32(conn, win, atoms._NET_WM_STATE, AtomEnum::ATOM.into());
    Props {
        title: read_title(conn, atoms, win),
        app_id: read_class(conn, atoms, win),
        kind,
        transient_for,
        undecorated,
        delete: protocols.contains(&atoms.WM_DELETE_WINDOW),
        take_focus: protocols.contains(&atoms.WM_TAKE_FOCUS),
        ping: protocols.contains(&atoms._NET_WM_PING),
        input,
        hints,
        fullscreen: state.contains(&atoms._NET_WM_STATE_FULLSCREEN),
        maximized: state.contains(&atoms._NET_WM_STATE_MAXIMIZED_VERT)
            && state.contains(&atoms._NET_WM_STATE_MAXIMIZED_HORZ),
    }
}

/// `WM_NORMAL_HINTS` (XSizeHints: flags, x, y, w, h, min_w, min_h, max_w, max_h, ...).
pub fn read_size_hints<C: Connection>(conn: &C, win: Window) -> SizeHints {
    let v = prop32(
        conn,
        win,
        AtomEnum::WM_NORMAL_HINTS.into(),
        AtomEnum::WM_SIZE_HINTS.into(),
    );
    let mut h = SizeHints::default();
    if v.len() < 9 {
        return h;
    }
    let flags = v[0];
    h.user_position = flags & 1 != 0;
    if flags & 16 != 0 {
        h.min = Some((v[5] as i32, v[6] as i32));
    }
    if flags & 32 != 0 {
        h.max = Some((v[7] as i32, v[8] as i32));
    }
    h
}

/// Clamp a client size to its hints.
pub fn clamp_size(hints: &SizeHints, w: i32, h: i32) -> (i32, i32) {
    let (mut w, mut h) = (w.max(1), h.max(1));
    if let Some((mw, mh)) = hints.min {
        w = w.max(mw);
        h = h.max(mh);
    }
    if let Some((xw, xh)) = hints.max {
        if xw > 0 {
            w = w.min(xw);
        }
        if xh > 0 {
            h = h.min(xh);
        }
    }
    (w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_size_hints() {
        let h = SizeHints {
            min: Some((300, 200)),
            max: Some((300, 200)),
            user_position: false,
        };
        assert!(h.fixed());
        assert_eq!(clamp_size(&h, 800, 600), (300, 200));
        assert!(!SizeHints::default().fixed());
    }

    #[test]
    fn csd_shadow_is_outside_the_outer_rect() {
        let i = insets_for(false, false, [20, 20, 10, 30]);
        let client = i.client(Rect::new(100, 100, 400, 300));
        assert_eq!(client, Rect::new(80, 90, 440, 340));
        assert_eq!(insets_for(true, true, [0; 4]), Insets::NONE);
    }

    #[test]
    fn band_only_on_resizable_floating_frames() {
        assert_eq!(
            grab_band(true, true, false, false),
            glaze_wm::frame::RESIZE_GRAB
        );
        assert_eq!(grab_band(true, true, true, false), 0);
        assert_eq!(grab_band(false, true, false, false), 0);
        assert_eq!(grab_band(true, false, false, false), 0);
    }
}
