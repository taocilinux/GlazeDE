//! Ink icon loader for agent C's stroke icons (`assets/icons/ink/<variant>/`).
//!
//! GTK's symbolic recolouring fills every shape and breaks stroke outlines,
//! so the SVG source is loaded as a normal image with `currentColor`
//! substituted by the token colour, rasterised by gdk-pixbuf (librsvg) at the
//! exact pixel size. Results are cached per (name, size, colour, accent). If
//! the icon set is not installed, the cairo glyphs in [`crate::ink`] are used.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use glaze_common::brand::{Brand, Logo, OsRelease};
use glaze_common::color::Color;
use glaze_common::config::{BrandingConfig, IconStyle};
use gtk4::prelude::*;
use gtk4::{gdk, gdk_pixbuf};

use crate::ink::{self, Glyph};

/// Variant used by the taskbar (mockup hairline weight).
pub const TASKBAR_VARIANT: &str = "stroke-1.25";

thread_local! {
    static CACHE: RefCell<HashMap<(String, i32, String, String), gdk::Texture>> =
        RefCell::new(HashMap::new());
    static DIRS: RefCell<Option<Vec<PathBuf>>> = const { RefCell::new(None) };
}

fn icon_dirs() -> Vec<PathBuf> {
    DIRS.with(|d| {
        d.borrow_mut()
            .get_or_insert_with(|| {
                let mut v = Vec::new();
                if let Some(p) = std::env::var_os("GLAZE_ICON_DIR") {
                    v.push(PathBuf::from(p));
                }
                v.push(glaze_common::paths::data_home().join("glaze/assets/icons/ink"));
                for d in glaze_common::paths::data_dirs() {
                    v.push(d.join("glaze/assets/icons/ink"));
                }
                if let Ok(exe) = std::env::current_exe() {
                    for up in exe.ancestors().skip(1).take(6) {
                        v.push(up.join("assets/icons/ink"));
                    }
                }
                v
            })
            .clone()
    })
}

/// Apply the desktop icon theme in the shell's GTK process.
pub fn apply_theme(style: IconStyle) {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let theme = gtk4::IconTheme::for_display(&display);
    let settings = gtk4::Settings::for_display(&display);
    if style == IconStyle::Paper
        && theme
            .search_path()
            .iter()
            .any(|path| path.join("Paper/index.theme").is_file())
    {
        if settings.gtk_icon_theme_name().as_deref() != Some("Paper") {
            settings.set_gtk_icon_theme_name(Some("Paper"));
            eprintln!("[glaze-shell] icon theme: Paper");
        }
    } else {
        settings.reset_property("gtk-icon-theme-name");
    }
}

/// Read an icon's SVG source.
fn source(name: &str, variant: &str) -> Option<String> {
    icon_dirs()
        .into_iter()
        .map(|d| d.join(variant).join(format!("{name}.svg")))
        .find_map(|p| std::fs::read_to_string(p).ok())
}

/// Render `svg` to a texture at `size` px.
pub fn render_svg(svg: &str, size: i32) -> Option<gdk::Texture> {
    render_svg_size(svg, size, size)
}

/// Render `svg` to a texture of `w` x `h` px.
pub fn render_svg_size(svg: &str, w: i32, h: i32) -> Option<gdk::Texture> {
    let loader = gdk_pixbuf::PixbufLoader::with_type("svg").ok()?;
    loader.set_size(w, h);
    loader.write(svg.as_bytes()).ok()?;
    loader.close().ok()?;
    let pixbuf = loader.pixbuf()?;
    Some(gdk::Texture::for_pixbuf(&pixbuf))
}

/// A texture for ink icon `name`, coloured `color`, with the `glaze-badge`
/// shapes (bell dot) in `accent`.
pub fn texture(name: &str, size: i32, color: Color, accent: Option<Color>) -> Option<gdk::Texture> {
    let hex = color.to_rgb().to_hex();
    let acc = accent.map(|c| c.to_rgb().to_hex()).unwrap_or_default();
    let key = (name.to_string(), size, hex.clone(), acc.clone());
    if let Some(t) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return Some(t);
    }
    let mut svg = source(name, TASKBAR_VARIANT)?;
    if !acc.is_empty() {
        svg = svg.replace(
            "class=\"glaze-badge\" cx",
            &format!("class=\"glaze-badge\" style=\"fill:{acc}\" cx"),
        );
        svg = svg.replace(
            "class=\"glaze-badge\" fill=\"currentColor\"",
            &format!("class=\"glaze-badge\" fill=\"{acc}\""),
        );
    }
    svg = svg.replace("currentColor", &hex);
    let tex = render_svg(&svg, size)?;
    CACHE.with(|c| c.borrow_mut().insert(key, tex.clone()));
    Some(tex)
}

/// An icon widget: the ink SVG when installed, else the cairo glyph.
pub fn icon(name: &str, fallback: Glyph, size: i32, color: Color, stroke: f64) -> gtk4::Widget {
    match texture(name, size, color, None) {
        Some(tex) => picture(&tex, size),
        None => ink::glyph(fallback, size, stroke).upcast(),
    }
}

/// An icon with an accent badge (bell dot).
pub fn icon_with_accent(
    name: &str,
    fallback: Glyph,
    size: i32,
    color: Color,
    accent: Color,
    stroke: f64,
) -> gtk4::Widget {
    match texture(name, size, color, Some(accent)) {
        Some(tex) => picture(&tex, size),
        None => ink::glyph(fallback, size, stroke).upcast(),
    }
}

fn picture(tex: &gdk::Texture, size: i32) -> gtk4::Widget {
    let img = gtk4::Image::from_paintable(Some(tex));
    img.set_pixel_size(size);
    img.set_valign(gtk4::Align::Center);
    img.set_halign(gtk4::Align::Center);
    img.add_css_class("glaze-glyph");
    img.upcast()
}

/// The Taoci brand symbol (small cut) for the start menu header.
pub fn taoci_symbol(size: i32, dark: bool) -> Option<gtk4::Widget> {
    let svg = if dark {
        include_str!("../resources/taoci-symbol-small-on-dark.svg")
    } else {
        include_str!("../resources/taoci-symbol-small.svg")
    };
    render_svg(svg, size).map(|t| picture(&t, size))
}

/// Whether this machine runs Taoci.
pub fn on_taoci() -> bool {
    OS.with(OsRelease::is_taoci)
}

/// The Taoci symbol as a mask in one colour (Start button).
pub fn taoci_mark(size: i32, color: Color) -> Option<gdk::Texture> {
    let hex = color.to_rgb().to_hex();
    let svg = include_str!("../resources/taoci-symbol-small.svg")
        .replace("#2B2926", &hex)
        .replace("#D33A26", &hex);
    render_svg(&svg, size)
}

/// The Glaze mark in its brand green, for distros that ship no artwork.
pub fn glaze_symbol(size: i32, dark: bool) -> Option<gtk4::Widget> {
    let svg = if dark {
        include_str!("../resources/glaze-symbol-on-dark.svg")
    } else {
        include_str!("../resources/glaze-symbol.svg")
    };
    render_svg(svg, size).map(|t| picture(&t, size))
}

/// The Glaze mark as a mask in one colour (Start button).
pub fn glaze_mark(size: i32, color: Color) -> Option<gdk::Texture> {
    let svg = include_str!("../resources/glaze-symbol.svg")
        .replace(GLAZE_MARK_FILL, &color.to_rgb().to_hex());
    render_svg(&svg, size)
}

/// Fill used by the light-background artwork, swapped by [`glaze_mark`].
const GLAZE_MARK_FILL: &str = "#2F7F6B";

thread_local! {
    static OS: OsRelease = OsRelease::load();
}

/// The distribution's own small menu mark, if it ships one.
pub fn distro_mark_path() -> Option<PathBuf> {
    OS.with(OsRelease::mark_path)
}

/// The distribution mark alone, cropped to what is drawn, fitted in a
/// `px` square and drawn in `fg` (its alpha; light marks keep their shading).
pub fn distro_mark(mark: &std::path::Path, px: i32, fg: Color) -> Option<gdk::Texture> {
    let inner = px;
    // Crop the mark to what is drawn (menu icons carry wide margins), then
    // fit it in the square, so its strokes stay readable at taskbar size.
    let full = gdk_pixbuf::Pixbuf::from_file_at_scale(mark, 256, 256, true).ok()?;
    let full = full.add_alpha(false, 0, 0, 0).ok()?;
    let (fw, fh, fs) = (
        full.width() as usize,
        full.height() as usize,
        full.rowstride() as usize,
    );
    let (mut x0, mut y0, mut x1, mut y1) = (fw, fh, 0usize, 0usize);
    {
        let b = full.read_pixel_bytes();
        for y in 0..fh {
            for x in 0..fw {
                if b[y * fs + x * 4 + 3] > 24 {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (cw, ch) = ((x1 - x0) as i32, (y1 - y0) as i32);
    let crop = full.new_subpixbuf(x0 as i32, y0 as i32, cw, ch);
    let k = f64::from(inner) / f64::from(cw.max(ch));
    let (sw, sh) = (
        ((f64::from(cw) * k).round() as i32).max(1),
        ((f64::from(ch) * k).round() as i32).max(1),
    );
    let m = crop.scale_simple(sw, sh, gdk_pixbuf::InterpType::Hyper)?;
    let (w, h, stride, n) = (
        m.width(),
        m.height(),
        m.rowstride() as usize,
        m.n_channels() as usize,
    );
    let rgb = fg.to_rgb();
    let (fr, fg_, fb) = (rgb.r, rgb.g, rgb.b);
    // Black marks are drawn by their alpha alone; light marks keep their
    // shading (alpha times lightness) so anti-aliased greys stay soft.
    let mut dark = true;
    {
        let bytes = unsafe { m.pixels() };
        'scan: for y in 0..h as usize {
            for x in 0..w as usize {
                let p = &bytes[y * stride + x * n..][..4];
                if p[3] > 128 && (p[0] as u16 + p[1] as u16 + p[2] as u16) > 3 * 96 {
                    dark = false;
                    break 'scan;
                }
            }
        }
        for y in 0..h as usize {
            for x in 0..w as usize {
                let p = &mut bytes[y * stride + x * n..][..4];
                let light = (p[0] as u32 + p[1] as u32 + p[2] as u32) / 3;
                // Lightness only matters for shading inside the mark; its
                // brightest strokes get full strength.
                let a = if dark {
                    p[3] as u32
                } else {
                    p[3] as u32 * (light + 64).min(255) / 255
                };
                p[0] = fr;
                p[1] = fg_;
                p[2] = fb;
                p[3] = a.min(255) as u8;
            }
        }
    }
    Some(gdk::Texture::for_pixbuf(&m))
}

/// Branding for this machine from os-release plus `[branding]`.
pub fn brand(cfg: &BrandingConfig) -> Brand {
    OS.with(|os| Brand::resolve_with(os, cfg, &|p| p.is_file()))
}

/// A user-chosen image file (`[branding] logo = <path>`), aspect preserved.
fn file_logo(path: &std::path::Path, size: i32) -> Option<gtk4::Widget> {
    let pb = gdk_pixbuf::Pixbuf::from_file_at_scale(path, size, size, true).ok()?;
    Some(picture(&gdk::Texture::for_pixbuf(&pb), size))
}

/// Full-colour brand symbol for headers (start menu): Taoci symbol, neutral
/// Glaze symbol, or the configured file. Falls back to the Glaze symbol when
/// a file cannot be read.
pub fn brand_symbol(brand: &Brand, size: i32, dark: bool) -> Option<gtk4::Widget> {
    match &brand.logo {
        Logo::Taoci => taoci_symbol(size, dark),
        Logo::Glaze => glaze_symbol(size, dark),
        Logo::File(p) => file_logo(p, size).or_else(|| glaze_symbol(size, dark)),
        // Lockups with the name are too wide for a header: use the mark-only
        // image when the distro has one, else the Glaze symbol.
        Logo::Distro(a) => [a.pick(dark), a.pick(!dark)]
            .into_iter()
            .flatten()
            .find(|i| !i.has_name)
            .and_then(|i| file_logo(&i.path, size))
            .or_else(|| glaze_symbol(size, dark)),
    }
}

/// Icon-theme icon named by os-release `LOGO=`, when the theme has it.
fn theme_icon(name: &str, size: i32) -> Option<gtk4::Widget> {
    let theme = gtk4::IconTheme::for_display(&gdk::Display::default()?);
    if !theme.has_icon(name) {
        return None;
    }
    let p = theme.lookup_icon(
        name,
        &[],
        size,
        1,
        gtk4::TextDirection::None,
        gtk4::IconLookupFlags::empty(),
    );
    let img = gtk4::Image::from_paintable(Some(&p));
    img.set_pixel_size(size);
    img.set_valign(gtk4::Align::Center);
    img.set_halign(gtk4::Align::Center);
    img.add_css_class("glaze-glyph");
    Some(img.upcast())
}

/// Start-button icon. Taoci shows its brush mark; other distros get their own
/// mark (the os-release `LOGO` theme icon, else an installed image), and the
/// Glaze mark stands in when there is none. An explicit `[branding] logo`
/// wins.
pub fn start_icon(brand: &Brand, size: i32, color: Color, stroke: f64) -> gtk4::Widget {
    // 釉 has more strokes than most marks, so it gets a little more room.
    let glaze = || match glaze_mark(size + 6, color) {
        Some(t) => picture(&t, size + 6),
        None => icons_start(size, color, stroke),
    };
    match &brand.logo {
        Logo::Taoci => taoci_symbol(size, color.relative_luminance() > 0.5).unwrap_or_else(glaze),
        Logo::File(p) => file_logo(p, size).unwrap_or_else(glaze),
        // `os_icon` and `own_mark` are only set for the automatic logo, so
        // choosing the Glaze logo in Settings really shows it.
        Logo::Glaze | Logo::Distro(_) => brand
            .os_icon
            .as_deref()
            .and_then(|n| theme_icon(n, size))
            .or_else(|| {
                let mark = brand.own_mark.as_deref()?;
                distro_mark(mark, size, color).map(|t| picture(&t, size))
            })
            .unwrap_or_else(glaze),
    }
}

fn icons_start(size: i32, color: Color, stroke: f64) -> gtk4::Widget {
    icon("start", Glyph::StartDots, size, color, stroke)
}

/// Ink icon name for an app, when the ink set has one.
pub fn app_icon_name(app_id: &str, categories: &[String]) -> Option<&'static str> {
    match ink::app_glyph(app_id, categories)? {
        Glyph::Terminal => Some("terminal"),
        Glyph::Folder => Some("folder"),
        Glyph::Globe => Some("browser"),
        Glyph::Settings => Some("settings"),
        _ => None,
    }
}

/// Glyph fallback paired with an ink icon name.
pub fn fallback_for(name: &str) -> Glyph {
    match name {
        "terminal" => Glyph::Terminal,
        "folder" => Glyph::Folder,
        "browser" => Glyph::Globe,
        "settings" => Glyph::Settings,
        "layout-float" => Glyph::Float,
        "layout-tile" => Glyph::Tile,
        "network-wifi" | "network-wired" | "network-off" => Glyph::Wifi,
        "volume-high" | "volume-medium" | "volume-low" | "volume-mute" => Glyph::Volume,
        "bell" | "bell-dot" => Glyph::Bell,
        "window-close" => Glyph::Close,
        "pin" | "unpin" => Glyph::Pin,
        "power" => Glyph::Power,
        "lock" => Glyph::Lock,
        "sleep" => Glyph::Moon,
        "restart" => Glyph::Restart,
        "logout" => Glyph::Logout,
        "search" => Glyph::Search,
        "start" => Glyph::StartDots,
        _ => Glyph::Window,
    }
}
