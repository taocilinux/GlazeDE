//! The Glaze lock screen without its Wayland and PAM parts: the password
//! entry and the drawing. Portable, so both are tested on every host.
//!
//! The look follows the login theme in `data/login`: its paper hills, one
//! sheet with a hard offset shadow and terracotta for the one action.

use std::path::{Path, PathBuf};

use glaze_common::config::{
    ColorScheme, GlazeConfig, LockAccent, LockBackground, LockClock, LockPosition,
};
use glaze_common::wallpaper::{self as wallpapers, Orientation};
use glaze_core_shell::draw::{self, Painter, Rgba};
use glaze_core_shell::wallpaper;
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

const CANVAS: Rgba = Rgba::hex(0x1F1E1C, 255);
/// The clock and date: always light, the pictures behind them are dark or dimmed.
const ON_PICTURE: Rgba = Rgba::hex(0xF3EFE6, 255);
const SHADOW: Rgba = Rgba::hex(0x0E0B08, 115);
/// Laid over any picture but Glaze's own, so the clock reads even on white.
const SCRIM: Rgba = Rgba::hex(0x0E0B08, 140);

/// Colours of the password sheet.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Paper {
    sheet: Rgba,
    sunken: Rgba,
    border: Rgba,
    text: Rgba,
    text2: Rgba,
    danger: Rgba,
}

const DARK: Paper = Paper {
    sheet: Rgba::hex(0x2F2C29, 255),
    sunken: Rgba::hex(0x24221F, 255),
    border: Rgba::hex(0x4A4640, 255),
    text: Rgba::hex(0xF3EFE6, 255),
    text2: Rgba::hex(0xB3AC9F, 255),
    danger: Rgba::hex(0xEE8A7C, 255),
};

const LIGHT: Paper = Paper {
    sheet: Rgba::hex(0xF3EFE6, 255),
    sunken: Rgba::hex(0xFAF9F5, 255),
    border: Rgba::hex(0xC9C2B4, 255),
    text: Rgba::hex(0x1F1E1C, 255),
    text2: Rgba::hex(0x625C52, 255),
    danger: Rgba::hex(0xA33A2A, 255),
};

/// What the picture behind the lock screen is.
#[derive(Debug, Clone, PartialEq)]
enum Picture {
    /// The login theme's hills.
    Glaze,
    File(PathBuf),
    /// The desktop has no picture, only the plain canvas.
    Plain,
}

/// The user's choices from `[lock]` in `config.toml`, resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    picture: Picture,
    clock: LockClock,
    position: LockPosition,
    paper: Paper,
    accent: Rgba,
    accent_text: Rgba,
}

impl Default for Look {
    fn default() -> Self {
        Look::new(&GlazeConfig::default())
    }
}

impl Look {
    pub fn new(cfg: &GlazeConfig) -> Self {
        let lock = &cfg.lock;
        let picture = match lock.background {
            LockBackground::Glaze => Picture::Glaze,
            LockBackground::Custom => lock.wallpaper.clone().map_or(Picture::Glaze, Picture::File),
            LockBackground::Desktop => desktop_picture(cfg).map_or(Picture::Plain, Picture::File),
        };
        let (accent, accent_text) = match lock.accent {
            LockAccent::Terracotta => (Rgba::hex(0xD97757, 255), Rgba::hex(0x1C1B19, 255)),
            LockAccent::Desktop => {
                let palette = glaze_common::config_check::load_tokens(cfg).0.palette;
                let solid = |c: glaze_design::Color| Rgba(c.r, c.g, c.b, 255);
                (solid(palette.accent), solid(palette.accent_text))
            }
        };
        Look {
            picture,
            clock: lock.clock,
            position: lock.position,
            paper: match lock.sheet {
                ColorScheme::Dark => DARK,
                ColorScheme::Light => LIGHT,
            },
            accent,
            accent_text,
        }
    }
}

/// The desktop's own picture. Glaze Core has one of its own.
fn desktop_picture(cfg: &GlazeConfig) -> Option<PathBuf> {
    if std::env::var("GLAZE_PROFILE").is_ok_and(|p| p == "core") {
        return wallpaper::find(cfg.desktop.wallpaper.as_deref());
    }
    wallpapers::resolve(
        cfg,
        cfg.appearance.scheme,
        Orientation::Landscape,
        &wallpapers::search_dirs(),
    )
}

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
    /// Left and right edge of the column everything is aligned to.
    pub column: (f32, f32),
    pub clock_y: f32,
    pub clock_size: f32,
    pub date_y: f32,
    pub date_size: f32,
    pub sheet: Area,
    pub field: Area,
    pub button: Area,
}

/// Left edge of something `width` wide that stands on a side of `column`.
trait Place {
    fn place(self, column: (f32, f32), width: f32) -> f32;
}

impl Place for LockPosition {
    fn place(self, (left, right): (f32, f32), width: f32) -> f32 {
        match self {
            LockPosition::Left => left,
            LockPosition::Center => (left + right - width) / 2.0,
            LockPosition::Right => right - width,
        }
    }
}

const SHEET_H: f32 = 156.0;
const PAD: f32 = 20.0;

impl Layout {
    /// One column on the side the user picked, by default the left, where
    /// the sky of the hills is empty: the clock above, the sheet below.
    pub fn new(w: f32, h: f32, look: &Look) -> Self {
        let margin = (w * 0.08).clamp(16.0, 160.0);
        let column = w - 2.0 * margin;
        // A clock with five digits and a colon is about 2.9 times as wide as its size.
        let clock_size = (h * 0.18).clamp(40.0, 200.0).min(column / 2.9);
        let date_size = (clock_size * 0.17).max(15.0);
        let sheet_w = column.min(400.0);
        let clock_y = h * 0.1;
        let date_y = clock_y + Painter::line_height(clock_size);
        let sheet_y = if look.clock == LockClock::Hidden {
            ((h - SHEET_H) / 2.0).max(0.0)
        } else {
            (h * 0.56)
                .max(date_y + Painter::line_height(date_size) + 16.0)
                .min((h - SHEET_H - 16.0).max(0.0))
        };
        let sheet = Area {
            x: look.position.place((margin, w - margin), sheet_w),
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
            column: (margin, w - margin),
            clock_y,
            clock_size,
            date_y,
            date_size,
            sheet,
            field,
            button,
        }
    }
}

/// The picture behind the lock screen. A file that can't be shown gives way
/// to the login screen's hills.
pub fn background(look: &Look, w: u32, h: u32) -> Pixmap {
    let mut out = draw::new_pixmap(w as i32, h as i32);
    let (fw, fh) = (w as f32, h as f32);
    draw::fill(&mut out, 0.0, 0.0, fw, fh, CANVAS);
    let hills = || {
        let mut pm = load_cover(&data_file("login/background.png")?, w, h)?;
        // The sun is on the right. It changes sides when the clock goes there.
        if look.position == LockPosition::Right {
            for row in pm.pixels_mut().chunks_exact_mut(w as usize) {
                row.reverse();
            }
        }
        Some(pm)
    };
    let own = match &look.picture {
        Picture::File(path) => load_cover(path, w, h),
        _ => None,
    };
    if let Some(pm) = own {
        draw::blit(&mut out, &pm, 0, 0);
        draw::fill(&mut out, 0.0, 0.0, fw, fh, SCRIM);
    } else if let Some(pm) = (look.picture != Picture::Plain).then(hills).flatten() {
        draw::blit(&mut out, &pm, 0, 0);
    }
    out
}

fn load_cover(path: &Path, w: u32, h: u32) -> Option<Pixmap> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => {}
        "svg" => return draw::svg_cover(&std::fs::read_to_string(path).ok()?, w, h),
        _ => return wallpaper::load_cover(path, w, h),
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
    look: &Look,
    back: &Pixmap,
    avatar: Option<&Pixmap>,
    scale: f32,
    view: &View,
) -> Pixmap {
    let mut pm = back.clone();
    let k = scale;
    let l = Layout::new(back.width() as f32 / k, back.height() as f32 / k, look);
    let paper = &look.paper;
    let accent = look.accent;

    if look.clock != LockClock::Hidden {
        painter.use_family(match look.clock {
            LockClock::Sans => &SANS,
            _ => &SERIF,
        });
        // Large digits carry visible space on their sides; pull them out to the date's edge.
        let bearing = match look.position {
            LockPosition::Left => -l.clock_size * 0.05,
            LockPosition::Center => 0.0,
            LockPosition::Right => l.clock_size * 0.05,
        };
        for (text, y, size, nudge) in [
            (view.time, l.clock_y, l.clock_size, bearing),
            (view.date, l.date_y, l.date_size, 0.0),
        ] {
            let width = painter.width(text, size * k) / k;
            let x = look.position.place(l.column, width) + nudge;
            painter.text(&mut pm, text, x * k, y * k, size * k, ON_PICTURE, None);
        }
    }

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
    sheet(&mut pm, s, 0.0, 5.0, paper.border);
    sheet(&mut pm, s, -1.0, 5.0, paper.sheet);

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
        paper.text,
        Some(name_max * k),
    );

    let busy = *view.note == Note::Checking;
    let f = l.field;
    sheet(
        &mut pm,
        f,
        0.0,
        5.0,
        if busy { paper.border } else { accent },
    );
    sheet(&mut pm, f, -2.0, 5.0, paper.sunken);
    if view.typed == 0 {
        painter.text(
            &mut pm,
            "Password",
            (f.x + 12.0 + dx) * k,
            (f.y + 10.0) * k,
            14.0 * k,
            paper.text2,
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
            sheet(&mut pm, dot, 0.0, 3.5, paper.text);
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
        if busy { paper.border } else { accent },
    );
    let label = "Unlock";
    let w = painter.width(label, 14.0 * k);
    painter.text(
        &mut pm,
        label,
        (b.x + b.w / 2.0 + dx) * k - w / 2.0,
        (b.y + 10.0) * k,
        14.0 * k,
        if busy { paper.text2 } else { look.accent_text },
        None,
    );

    let (note, colour) = match view.note {
        Note::Checking => ("Checking...", paper.text2),
        Note::Refused(why) => (why.as_str(), paper.danger),
        Note::None if view.caps_lock => ("Caps Lock is on", paper.text),
        Note::None => ("", paper.text2),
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
            for position in [
                LockPosition::Left,
                LockPosition::Center,
                LockPosition::Right,
            ] {
                let look = Look {
                    position,
                    ..Look::default()
                };
                let l = Layout::new(w, h, &look);
                assert!(l.sheet.x >= 0.0 && l.sheet.x + l.sheet.w <= w, "{w}x{h}");
                assert!(l.sheet.y + l.sheet.h <= h, "{w}x{h}");
                assert!(l.date_y + l.date_size <= l.sheet.y, "{w}x{h}");
                assert!(l.field.w >= 120.0, "{w}x{h}");
                assert!(l.sheet.contains(l.button.x as f64, l.button.y as f64));
            }
        }
    }

    #[test]
    fn a_frame_shows_the_note_and_the_dots() {
        let mut painter = Painter::new();
        let look = Look::default();
        let back = background(&look, 640, 480);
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
            render(&mut painter, &look, &back, None, 1.0, &view)
        };
        let empty = frame(0, Note::None);
        let f = Layout::new(640.0, 480.0, &look).field;
        let dot = ((f.x + 15.0) as u32, (f.y + f.h / 2.0) as u32);
        let typed = frame(1, Note::None);
        assert_eq!(typed.pixel(dot.0, dot.1).unwrap().red(), 0xF3);
        assert_ne!(empty.data(), typed.data());
        assert_ne!(typed.data(), frame(1, Note::Checking).data());
    }

    #[test]
    fn choices_change_the_look_and_bad_ones_do_not_break_it() {
        let mut cfg = GlazeConfig::default();
        assert_eq!(Look::new(&cfg).picture, Picture::Glaze);
        assert_eq!(Look::new(&cfg).paper, DARK);
        cfg.lock.background = LockBackground::Custom;
        // "Custom" without a file keeps the hills.
        assert_eq!(Look::new(&cfg).picture, Picture::Glaze);
        cfg.lock.wallpaper = Some("/nonexistent/photo.jpg".into());
        assert_eq!(background(&Look::new(&cfg), 64, 40).width(), 64);
        cfg.lock.sheet = ColorScheme::Light;
        cfg.lock.accent = LockAccent::Desktop;
        cfg.appearance.accent = Some("#2A6FDB".into());
        let look = Look::new(&cfg);
        assert_eq!(look.paper, LIGHT);
        assert_ne!(look.accent, Look::default().accent);
    }

    #[test]
    fn without_a_clock_the_sheet_is_centred() {
        let look = Look {
            clock: LockClock::Hidden,
            position: LockPosition::Center,
            ..Look::default()
        };
        let l = Layout::new(1280.0, 800.0, &look).sheet;
        assert_eq!((l.x + l.w / 2.0, l.y + l.h / 2.0), (640.0, 400.0));
    }
}
