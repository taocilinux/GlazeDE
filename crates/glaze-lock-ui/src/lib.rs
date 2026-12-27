//! The Glaze lock screen without its Wayland and PAM parts: the password
//! entry and the drawing. Portable, so both are tested on every host.
//!
//! The look follows the login theme in `data/login`: its paper hills, one
//! sheet with a hard offset shadow and terracotta for the one action.

use std::path::{Path, PathBuf};

use glaze_core_shell::draw::{self, Painter, Rgba};
use glaze_core_shell::wallpaper;
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

const CANVAS: Rgba = Rgba::hex(0x1F1E1C, 255);
const SHEET: Rgba = Rgba::hex(0x2F2C29, 255);
const SUNKEN: Rgba = Rgba::hex(0x24221F, 255);
const BORDER: Rgba = Rgba::hex(0x4A4640, 255);
const TEXT: Rgba = Rgba::hex(0xF3EFE6, 255);
const TEXT2: Rgba = Rgba::hex(0xB3AC9F, 255);
const ACCENT: Rgba = Rgba::hex(0xD97757, 255);
const ACCENT_BUSY: Rgba = Rgba::hex(0x8F5642, 255);
const ACCENT_TEXT: Rgba = Rgba::hex(0x1C1B19, 255);
const DANGER: Rgba = Rgba::hex(0xEE8A7C, 255);
const SHADOW: Rgba = Rgba::hex(0x0E0B08, 115);
/// Laid over a wallpaper the user picked, so the clock reads on any picture.
const SCRIM: Rgba = Rgba::hex(0x0E0B08, 115);

const SERIF: [&str; 3] = ["Source Serif 4", "Noto Serif", "DejaVu Serif"];
const SANS: [&str; 4] = ["Inter", "Noto Sans", "Cantarell", "DejaVu Sans"];

/// Longest password kept, in bytes (PAM's own limit is 512 with the NUL).
const MAX_PASSWORD: usize = 511;

/// The typed password. The buffer never reallocates and is wiped when it is
/// cleared or dropped.
pub struct Password(Vec<u8>);

impl Default for Password {
    fn default() -> Self {
        Password(Vec::with_capacity(MAX_PASSWORD))
    }
}

impl Password {
    /// Append typed text. Control characters and text that no longer fits are ignored.
    pub fn push(&mut self, text: &str) -> bool {
        if text.is_empty()
            || text.chars().any(char::is_control)
            || self.0.len() + text.len() > MAX_PASSWORD
        {
            return false;
        }
        self.0.extend_from_slice(text.as_bytes());
        true
    }

    /// Remove the last character.
    pub fn pop(&mut self) {
        while let Some(last) = self.0.last_mut() {
            let byte = std::mem::take(last);
            self.0.pop();
            // Stop after the first byte of the character.
            if byte & 0b1100_0000 != 0b1000_0000 {
                break;
            }
        }
    }

    pub fn clear(&mut self) {
        for b in self.0.iter_mut() {
            // SAFETY: `b` is a valid reference; volatile so the wipe is not optimised out.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        self.0.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn chars(&self) -> usize {
        self.0
            .iter()
            .filter(|b| **b & 0b1100_0000 != 0b1000_0000)
            .count()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        self.clear();
    }
}

/// The line under the password field.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Note {
    #[default]
    None,
    Checking,
    /// The password was refused; the text says why.
    Refused(String),
}

/// Everything one frame shows.
pub struct View<'a> {
    pub time: &'a str,
    pub date: &'a str,
    pub user: &'a str,
    pub typed: usize,
    pub note: &'a Note,
    pub caps_lock: bool,
    /// Sideways offset of the sheet, for the refused-password shake.
    pub shift: f32,
}

/// Rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        let (x, y) = (x as f32, y as f32);
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Where things go on an output of a given logical size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub clock: (f32, f32),
    pub clock_size: f32,
    pub date: (f32, f32),
    pub date_size: f32,
    pub sheet: Area,
    pub field: Area,
    pub button: Area,
}

const SHEET_H: f32 = 156.0;
const PAD: f32 = 20.0;

impl Layout {
    /// One left-aligned column: the clock in the empty side of the sky, the sheet on the hills.
    pub fn new(w: f32, h: f32) -> Self {
        let margin = (w * 0.08).clamp(16.0, 160.0);
        let column = w - 2.0 * margin;
        // A clock with five digits and a colon is about 2.9 times as wide as its size.
        let clock_size = (h * 0.18).clamp(40.0, 200.0).min(column / 2.9);
        let date_size = (clock_size * 0.17).max(15.0);
        let sheet_w = column.min(400.0);
        let clock_y = h * 0.1;
        let date_y = clock_y + Painter::line_height(clock_size);
        let sheet_y = (h * 0.56)
            .max(date_y + Painter::line_height(date_size) + 16.0)
            .min((h - SHEET_H - 16.0).max(0.0));
        let sheet = Area {
            x: margin,
            y: sheet_y,
            w: sheet_w,
            h: SHEET_H,
        };
        let button = Area {
            x: sheet.x + sheet.w - PAD - 84.0,
            y: sheet.y + PAD + 58.0,
            w: 84.0,
            h: 38.0,
        };
        let field = Area {
            x: sheet.x + PAD,
            y: button.y,
            w: button.x - 10.0 - (sheet.x + PAD),
            h: button.h,
        };
        Layout {
            clock: (margin, clock_y),
            clock_size,
            date: (margin, date_y),
            date_size,
            sheet,
            field,
            button,
        }
    }
}

/// The picture behind the lock screen: the user's own wallpaper when it is
/// set and readable (JPEG or PNG), else the login screen's hills.
pub fn background(custom: Option<&Path>, w: u32, h: u32) -> Pixmap {
    let mut out = draw::new_pixmap(w as i32, h as i32);
    let area = (0.0, 0.0, w as f32, h as f32);
    draw::fill(&mut out, area.0, area.1, area.2, area.3, CANVAS);
    if let Some(pm) = custom.and_then(|p| load_cover(p, w, h)) {
        draw::blit(&mut out, &pm, 0, 0);
        draw::fill(&mut out, area.0, area.1, area.2, area.3, SCRIM);
    } else if let Some(pm) = data_file("login/background.png").and_then(|p| load_cover(&p, w, h)) {
        draw::blit(&mut out, &pm, 0, 0);
    }
    out
}

fn load_cover(path: &Path, w: u32, h: u32) -> Option<Pixmap> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if ext != "png" {
        return wallpaper::load_cover(path, w, h);
    }
    let src = Pixmap::load_png(path).ok()?;
    let (sw, sh) = (src.width() as f32, src.height() as f32);
    let k = (w as f32 / sw).max(h as f32 / sh);
    let (dx, dy) = ((w as f32 - sw * k) / 2.0, (h as f32 - sh * k) / 2.0);
    let mut out = Pixmap::new(w, h)?;
    let paint = PixmapPaint {
        quality: FilterQuality::Bicubic,
        ..Default::default()
    };
    out.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &paint,
        Transform::from_scale(k, k).post_translate(dx, dy),
        None,
    );
    Some(out)
}

fn data_file(name: &str) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    roots.extend(std::env::var_os("GLAZE_DATA_DIR").map(PathBuf::from));
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(Path::new(&home).join(".local/share/glaze"));
    }
    roots.push("/usr/local/share/glaze".into());
    roots.push("/usr/share/glaze".into());
    roots
        .into_iter()
        .map(|r| r.join(name))
        .find(|p| p.is_file())
}

/// The login screen's avatar.
pub fn avatar(size: u32) -> Option<Pixmap> {
    draw::image_file(&data_file("login/avatar.svg")?, size)
}

/// Draw one frame over `back`, which is already `scale` times the logical size.
pub fn render(
    painter: &mut Painter,
    back: &Pixmap,
    avatar: Option<&Pixmap>,
    scale: f32,
    view: &View,
) -> Pixmap {
    let mut pm = back.clone();
    let k = scale;
    let l = Layout::new(back.width() as f32 / k, back.height() as f32 / k);

    painter.use_family(&SERIF);
    // Large digits carry visible space on their left; pull them back to the date's edge.
    let (x, y) = (l.clock.0 - l.clock_size * 0.05, l.clock.1);
    painter.text(
        &mut pm,
        view.time,
        x * k,
        y * k,
        l.clock_size * k,
        TEXT,
        None,
    );
    let (x, y) = l.date;
    painter.text(
        &mut pm,
        view.date,
        x * k,
        y * k,
        l.date_size * k,
        TEXT,
        None,
    );

    painter.use_family(&SANS);
    let dx = view.shift;
    let sheet = |pm: &mut Pixmap, a: Area, grow: f32, r: f32, c: Rgba| {
        draw::round_fill(
            pm,
            (a.x + dx - grow) * k,
            (a.y - grow) * k,
            (a.w + 2.0 * grow) * k,
            (a.h + 2.0 * grow) * k,
            (r + grow) * k,
            c,
        );
    };
    let s = l.sheet;
    let under = Area {
        x: s.x + 4.0,
        y: s.y + 4.0,
        ..s
    };
    sheet(&mut pm, under, 0.0, 5.0, SHADOW);
    sheet(&mut pm, s, 0.0, 5.0, BORDER);
    sheet(&mut pm, s, -1.0, 5.0, SHEET);

    let mut name_x = s.x + PAD;
    if let Some(a) = avatar {
        let at = ((s.x + PAD + dx) * k, (s.y + PAD) * k);
        draw::blit(&mut pm, a, at.0.round() as i32, at.1.round() as i32);
        name_x += a.width() as f32 / k + 14.0;
    }
    let name_max = s.x + s.w - PAD - name_x;
    painter.text(
        &mut pm,
        view.user,
        (name_x + dx) * k,
        (s.y + PAD + 11.0) * k,
        17.0 * k,
        TEXT,
        Some(name_max * k),
    );

    let busy = *view.note == Note::Checking;
    let f = l.field;
    sheet(&mut pm, f, 0.0, 5.0, if busy { BORDER } else { ACCENT });
    sheet(&mut pm, f, -2.0, 5.0, SUNKEN);
    if view.typed == 0 {
        painter.text(
            &mut pm,
            "Password",
            (f.x + 12.0 + dx) * k,
            (f.y + 10.0) * k,
            14.0 * k,
            TEXT2,
            Some((f.w - 20.0) * k),
        );
    } else {
        // Dots stop at the field's end, so a long password still shows as full.
        let step = 12.0;
        let fit = ((f.w - 24.0) / step).max(1.0) as usize;
        for i in 0..view.typed.min(fit) {
            let dot = Area {
                x: f.x + 12.0 + i as f32 * step,
                y: f.y + f.h / 2.0 - 3.5,
                w: 7.0,
                h: 7.0,
            };
            sheet(&mut pm, dot, 0.0, 3.5, TEXT);
        }
    }

    let b = l.button;
    if !busy {
        let under = Area {
            x: b.x + 2.0,
            y: b.y + 2.0,
            ..b
        };
        sheet(&mut pm, under, 0.0, 5.0, SHADOW);
    }
    sheet(
        &mut pm,
        b,
        0.0,
        5.0,
        if busy { ACCENT_BUSY } else { ACCENT },
    );
    let label = "Unlock";
    let w = painter.width(label, 14.0 * k);
    painter.text(
        &mut pm,
        label,
        (b.x + b.w / 2.0 + dx) * k - w / 2.0,
        (b.y + 10.0) * k,
        14.0 * k,
        ACCENT_TEXT,
        None,
    );

    let (note, colour) = match view.note {
        Note::Checking => ("Checking...", TEXT2),
        Note::Refused(why) => (why.as_str(), DANGER),
        Note::None if view.caps_lock => ("Caps Lock is on", TEXT),
        Note::None => ("", TEXT2),
    };
    painter.text(
        &mut pm,
        note,
        (s.x + PAD + dx) * k,
        (f.y + f.h + 11.0) * k,
        13.0 * k,
        colour,
        Some((s.w - 2.0 * PAD) * k),
    );
    pm
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_edits_whole_characters_and_wipes() {
        let mut p = Password::default();
        assert!(p.push("a") && p.push("é") && p.push("漢"));
        assert_eq!(p.chars(), 3);
        p.pop();
        assert_eq!(p.bytes(), "aé".as_bytes());
        p.pop();
        assert_eq!(p.bytes(), b"a");
        assert!(!p.push("\r") && !p.push("") && !p.push("\u{15}"));
        let at = p.bytes().as_ptr();
        p.clear();
        assert!(p.is_empty());
        p.pop();
        // It never outgrows its first allocation.
        while p.push("x") {}
        assert_eq!(p.bytes().len(), MAX_PASSWORD);
        assert_eq!(p.bytes().as_ptr(), at);
    }

    #[test]
    fn layout_stays_on_screen() {
        for (w, h) in [
            (1280.0, 800.0),
            (3840.0, 2160.0),
            (800.0, 480.0),
            (360.0, 720.0),
        ] {
            let l = Layout::new(w, h);
            assert!(l.sheet.x >= 0.0 && l.sheet.x + l.sheet.w <= w, "{w}x{h}");
            assert!(l.sheet.y + l.sheet.h <= h, "{w}x{h}");
            assert!(l.date.1 + l.date_size <= l.sheet.y, "{w}x{h}");
            assert!(l.field.w >= 120.0, "{w}x{h}");
            assert!(l.sheet.contains(l.button.x as f64, l.button.y as f64));
        }
    }

    #[test]
    fn a_frame_shows_the_note_and_the_dots() {
        let mut painter = Painter::new();
        let back = background(None, 640, 480);
        let mut frame = |typed, note: Note| {
            let view = View {
                time: "09:41",
                date: "Sunday 27 December",
                user: "Ari",
                typed,
                note: &note,
                caps_lock: false,
                shift: 0.0,
            };
            render(&mut painter, &back, None, 1.0, &view)
        };
        let empty = frame(0, Note::None);
        let f = Layout::new(640.0, 480.0).field;
        let dot = ((f.x + 15.0) as u32, (f.y + f.h / 2.0) as u32);
        let typed = frame(1, Note::None);
        assert_eq!(typed.pixel(dot.0, dot.1).unwrap().red(), 0xF3);
        assert_ne!(empty.data(), typed.data());
        assert_ne!(typed.data(), frame(1, Note::Checking).data());
    }
}
