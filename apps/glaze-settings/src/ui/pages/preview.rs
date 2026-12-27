//! Small pictures of the Glaze desktop: a wallpaper with a window and the
//! taskbar on top, drawn from a theme's tokens. Used for the theme
//! tiles and the light, dark and automatic choice.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use gtk4 as gtk;
use gtk4::cairo::{Context, Format, ImageSurface};
use gtk4::prelude::*;
use gtk4::{gio, glib};

use glaze_common::config::GlazeConfig;
use glaze_common::wallpaper::{self, Orientation};
use glaze_design::{Color, ColorScheme, ThemeTokens};

use crate::ui::App;

/// Drawing units, the size of a theme tile.
pub const SIZE: (f64, f64) = (195.0, 120.0);

/// The wallpapers of the themes on a page, by set.
#[derive(Default)]
pub struct Walls(RefCell<HashMap<String, Rc<Wall>>>);

impl Walls {
    pub fn get(&self, app: &App, set: &str) -> Rc<Wall> {
        self.0
            .borrow_mut()
            .entry(set.to_string())
            .or_insert_with(|| {
                let mut cfg = app.cfg();
                cfg.desktop.wallpaper = None;
                cfg.desktop.wallpaper_set = set.to_string();
                Wall::of(cfg)
            })
            .clone()
    }

    pub fn redraw(&self) {
        for wall in self.0.borrow().values() {
            wall.redraw();
        }
    }
}

/// A wallpaper in light and dark, decoded once for all pictures that show it.
pub struct Wall {
    pictures: RefCell<[Option<ImageSurface>; 2]>,
    areas: RefCell<Vec<glib::WeakRef<gtk::DrawingArea>>>,
}

impl Wall {
    /// The wallpaper the user has now.
    pub fn current(app: &App) -> Rc<Wall> {
        Wall::of(app.cfg())
    }

    fn of(cfg: GlazeConfig) -> Rc<Wall> {
        let wall = Rc::new(Wall {
            pictures: RefCell::default(),
            areas: RefCell::default(),
        });
        let dirs = wallpaper::search_dirs();
        let files = ColorScheme::ALL
            .map(|scheme| wallpaper::resolve(&cfg, scheme, Orientation::Landscape, &dirs));
        let weak = Rc::downgrade(&wall);
        glib::spawn_future_local(async move {
            for (i, file) in files.into_iter().enumerate() {
                let Some(file) = file else { continue };
                let pixels = gio::spawn_blocking(move || decode(&file)).await;
                let Some(wall) = weak.upgrade() else { return };
                wall.pictures.borrow_mut()[i] = pixels.ok().flatten().and_then(surface);
                wall.redraw();
            }
        });
        wall
    }

    pub fn redraw(&self) {
        self.areas.borrow_mut().retain(|a| {
            let a = a.upgrade();
            if let Some(a) = &a {
                a.queue_draw();
            }
            a.is_some()
        });
    }

    /// A picture of the desktop. `look` gives the tokens in light and dark, and
    /// which to show: light (0), dark (1) or half of each (2).
    pub fn picture(
        self: &Rc<Self>,
        width: i32,
        height: i32,
        look: impl Fn() -> (Rc<[ThemeTokens; 2]>, usize) + 'static,
    ) -> gtk::DrawingArea {
        let area = gtk::DrawingArea::new();
        area.set_content_width(width);
        area.set_content_height(height);
        area.set_overflow(gtk::Overflow::Hidden);
        let wall = self.clone();
        area.set_draw_func(move |area, cr, w, h| {
            cr.scale(f64::from(w) / SIZE.0, f64::from(h) / SIZE.1);
            let (tokens, which) = look();
            for (i, t) in tokens.iter().enumerate() {
                if which != 2 && which != i {
                    continue;
                }
                let _ = cr.save();
                if which == 2 {
                    cr.rectangle(i as f64 * SIZE.0 / 2.0, 0.0, SIZE.0 / 2.0, SIZE.1);
                    cr.clip();
                }
                backdrop(cr, t, wall.pictures.borrow()[i].as_ref());
                // Words are unreadable on the small pictures, bars stand in.
                desktop(cr, t, (w > 150).then(|| area.pango_context()).as_ref());
                let _ = cr.restore();
            }
        });
        self.areas.borrow_mut().push(area.downgrade());
        area
    }
}

type Pixels = (glib::Bytes, i32, i32, i32, bool);

fn decode(path: &Path) -> Option<Pixels> {
    let p = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, 480, -1, true).ok()?;
    Some((
        p.read_pixel_bytes(),
        p.width(),
        p.height(),
        p.rowstride(),
        p.has_alpha(),
    ))
}

fn surface((bytes, w, h, stride, alpha): Pixels) -> Option<ImageSurface> {
    let step = if alpha { 4 } else { 3 };
    let mut out = ImageSurface::create(Format::Rgb24, w, h).ok()?;
    let out_stride = out.stride() as usize;
    {
        let mut data = out.data().ok()?;
        for y in 0..h as usize {
            let from = bytes.get(y * stride as usize..)?;
            let to = data.get_mut(y * out_stride..)?;
            for (src, dst) in from
                .chunks_exact(step)
                .zip(to.chunks_exact_mut(4))
                .take(w as usize)
            {
                let px = u32::from_be_bytes([0, src[0], src[1], src[2]]);
                dst.copy_from_slice(&px.to_ne_bytes());
            }
        }
    }
    Some(out)
}

fn backdrop(cr: &Context, t: &ThemeTokens, picture: Option<&ImageSurface>) {
    paint(cr, t.palette.canvas);
    let _ = cr.paint();
    let Some(s) = picture else { return };
    let (w, h) = (f64::from(s.width()), f64::from(s.height()));
    // Cover, centred, like the desktop does it.
    let k = (SIZE.0 / w).max(SIZE.1 / h);
    let _ = cr.save();
    cr.translate((SIZE.0 - w * k) / 2.0, (SIZE.1 - h * k) / 2.0);
    cr.scale(k, k);
    if cr.set_source_surface(s, 0.0, 0.0).is_ok() {
        let _ = cr.paint();
    }
    let _ = cr.restore();
}

fn paint(cr: &Context, c: Color) {
    let [r, g, b, a] = [c.r, c.g, c.b, c.a].map(|v| f64::from(v) / 255.0);
    cr.set_source_rgba(r, g, b, a);
}

fn faded(c: Color, alpha: f64) -> Color {
    Color {
        a: (f64::from(c.a) * alpha) as u8,
        ..c
    }
}

fn rounded(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let q = std::f64::consts::FRAC_PI_2;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -q, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, q);
    cr.arc(x + r, y + h - r, r, q, 2.0 * q);
    cr.arc(x + r, y + r, r, 2.0 * q, 3.0 * q);
    cr.close_path();
}

/// A file window over the taskbar, with the theme's colours, borders, corners,
/// shadow, fonts, icon weight and taskbar height.
fn desktop(cr: &Context, t: &ThemeTokens, pango: Option<&gtk::pango::Context>) {
    let (p, m) = (&t.palette, &t.metrics);
    let line = m.stroke_width * 0.6;
    let win_r = f64::from(m.window_radius) * 0.7;
    let ctl_r = f64::from(m.control_radius) * 0.5;
    let fill = |x: f64, y: f64, w: f64, h: f64, r: f64, c: Color| {
        rounded(cr, x, y, w, h, r);
        paint(cr, c);
        let _ = cr.fill();
    };
    // The border sits just inside the edge.
    let edge = |x: f64, y: f64, w: f64, h: f64, r: f64, c: Color| {
        if line > 0.0 {
            let i = line / 2.0;
            rounded(cr, x + i, y + i, w - line, h - line, (r - i).max(0.0));
            paint(cr, c);
            cr.set_line_width(line);
            let _ = cr.stroke();
        }
    };
    let text = |s: &str, family: &str, size: f64, bold: bool, x: f64, base: f64, right: bool| {
        let Some(pango) = pango else { return };
        let mut want = gtk::pango::FontDescription::new();
        want.set_family(family);
        // The first font of the list this computer has.
        let family = pango
            .load_font(&want)
            .and_then(|f| f.describe().family().map(|f| f.to_string()))
            .unwrap_or_default();
        let weight = if bold {
            gtk::cairo::FontWeight::Bold
        } else {
            gtk::cairo::FontWeight::Normal
        };
        cr.select_font_face(&family, gtk::cairo::FontSlant::Normal, weight);
        cr.set_font_size(size);
        let width = cr.text_extents(s).map_or(0.0, |e| e.x_advance());
        cr.move_to(if right { x - width } else { x }, base);
        paint(cr, p.text_primary);
        let _ = cr.show_text(s);
    };
    let ty = &t.typography;
    let quiet = faded(p.text_secondary, 0.45);

    let (x, y, w, h) = (23.0, 13.0, 149.0, 80.0);
    // Leave some of the wallpaper in view around the window.
    let _ = cr.save();
    cr.translate(SIZE.0 / 2.0, 53.0);
    cr.scale(0.88, 0.88);
    cr.translate(-SIZE.0 / 2.0, -53.0);
    let s = t.shadows.window;
    if !s.is_none() {
        // Stacked sheets, each a little larger, stand in for the blur.
        // A hard offset looks like a misprint this small, so it is never sharp.
        let steps = s.blur.max(5);
        let c = faded(p.shadow, t.shadows.strength / f64::from(steps));
        for k in 0..steps {
            let g = (f64::from(s.spread) + f64::from(k) - f64::from(steps - 1) / 2.0) * 0.5;
            let (sx, sy) = (x + f64::from(s.x) * 0.5 - g, y + f64::from(s.y) * 0.5 - g);
            fill(sx, sy, w + 2.0 * g, h + 2.0 * g, (win_r + g).max(0.0), c);
        }
    }
    fill(x, y, w, h, win_r, p.surface_raised);

    // Sidebar.
    let side = 45.0;
    let _ = cr.save();
    rounded(cr, x, y, w, h, win_r);
    cr.clip();
    paint(cr, p.panel);
    cr.rectangle(x, y, side, h);
    let _ = cr.fill();
    paint(cr, p.border);
    cr.rectangle(x + side - line, y, line, h);
    let _ = cr.fill();
    let _ = cr.restore();
    fill(x + 5.0, y + 5.0, side - 11.0, 8.0, ctl_r, p.surface_sunken);
    edge(x + 5.0, y + 5.0, side - 11.0, 8.0, ctl_r, p.control_border);
    for (i, len) in [17.0, 13.0, 19.0, 15.0, 11.0].into_iter().enumerate() {
        let row = y + 17.0 + i as f64 * 11.0;
        if i == 0 {
            fill(x + 5.0, row, side - 11.0, 10.0, ctl_r, p.accent);
        }
        let (icon, bar) = if i == 0 {
            (p.accent_text, faded(p.accent_text, 0.85))
        } else {
            (p.accent, quiet)
        };
        fill(x + 8.0, row + 2.75, 4.5, 4.5, 1.2, icon);
        fill(x + 15.5, row + 4.0, len, 2.0, 1.0, bar);
    }
    edge(x, y, w, h, win_r, p.border);

    // Title and window buttons.
    let left = x + side + 9.0;
    if pango.is_some() {
        text(
            "Home",
            &ty.display_stack(t.kind),
            9.5,
            true,
            left,
            y + 13.0,
            false,
        );
    } else {
        fill(left, y + 7.0, 24.0, 4.0, 2.0, faded(p.text_primary, 0.8));
    }
    paint(cr, faded(p.ink, 0.8));
    cr.set_line_width(m.icon_stroke * 0.6);
    let (cx, cy) = (x + w - 9.0, y + 9.5);
    cr.move_to(cx - 1.7, cy - 1.7);
    cr.line_to(cx + 1.7, cy + 1.7);
    cr.move_to(cx + 1.7, cy - 1.7);
    cr.line_to(cx - 1.7, cy + 1.7);
    cr.rectangle(cx - 9.7, cy - 1.7, 3.4, 3.4);
    cr.move_to(cx - 17.7, cy + 1.7);
    cr.line_to(cx - 14.3, cy + 1.7);
    let _ = cr.stroke();

    // Folders in the accent.
    let back = p.accent.mix(p.ink, 0.18);
    for i in 0..8 {
        let fx = left + f64::from(i % 4) * 23.5;
        let fy = y + 23.0 + f64::from(i / 4) * 27.0;
        fill(fx, fy, 7.5, 6.0, 1.4, back);
        fill(fx, fy + 1.6, 16.0, 9.0, 1.4, back);
        fill(fx, fy + 3.4, 16.0, 9.0, 1.4, p.accent);
        let len = [11.0, 14.0, 9.0, 12.0, 13.0, 8.0, 12.0, 10.0][i as usize];
        fill(fx + 8.0 - len / 2.0, fy + 15.5, len, 2.0, 1.0, quiet);
    }

    let _ = cr.restore();
    taskbar(cr, t, line, &text);
}

/// The default taskbar at the scale of the picture: start mark, search and task
/// view, app buttons, then the float and tile switch, tray and clock.
fn taskbar(
    cr: &Context,
    t: &ThemeTokens,
    line: f64,
    text: &dyn Fn(&str, &str, f64, bool, f64, f64, bool),
) {
    let p = &t.palette;
    let height = f64::from(t.metrics.panel_height).clamp(24.0, 64.0) * 0.35;
    let top = SIZE.1 - height;
    let mid = top + height / 2.0;
    let bar = |x: f64, y: f64, w: f64, h: f64, c: Color| {
        paint(cr, c);
        cr.rectangle(x, y, w, h);
        let _ = cr.fill();
    };
    let sheet = |x: f64, y: f64, w: f64, h: f64, c: Color| {
        rounded(cr, x, y, w, h, 1.0);
        paint(cr, c);
        let _ = cr.fill();
    };
    bar(0.0, top, SIZE.0, height, p.panel);
    bar(0.0, top, SIZE.0, line, p.border);

    let pen = |c: Color| {
        paint(cr, c);
        cr.set_line_width((t.metrics.icon_stroke * 0.5).max(0.6));
    };
    // Start mark, two arches.
    pen(p.ink);
    for r in [3.0, 1.2] {
        cr.move_to(8.5 - r, mid + 3.0);
        cr.line_to(8.5 - r, mid);
        cr.arc(8.5, mid, r, std::f64::consts::PI, 0.0);
        cr.line_to(8.5 + r, mid + 3.0);
        let _ = cr.stroke();
    }
    // Search.
    cr.new_sub_path();
    cr.arc(24.5, mid - 0.5, 2.0, 0.0, std::f64::consts::TAU);
    cr.move_to(26.0, mid + 1.0);
    cr.line_to(27.6, mid + 2.6);
    let _ = cr.stroke();
    // Task view.
    cr.rectangle(38.0, mid - 2.4, 2.4, 2.4);
    cr.rectangle(41.6, mid - 2.4, 2.4, 2.4);
    cr.move_to(38.0, mid + 2.2);
    cr.line_to(44.0, mid + 2.2);
    let _ = cr.stroke();

    // Files in front, a terminal and a text editor behind it.
    let step = 16.0;
    let first = 50.0;
    bar(first, top + line, step, height - line, faded(p.ink, 0.12));
    for i in 0..2 {
        let x = first + step * f64::from(i);
        let inset = if i == 0 { 0.0 } else { 4.0 };
        bar(x + inset, SIZE.1 - 1.0, step - 2.0 * inset, 1.0, p.accent);
    }
    let x = first + step / 2.0 - 3.6;
    sheet(x, mid - 3.0, 3.4, 3.0, p.accent.mix(p.ink, 0.18));
    sheet(x, mid - 2.0, 7.2, 5.0, p.accent);
    let x = x + step;
    sheet(x, mid - 3.2, 7.2, 6.4, p.ink);
    pen(p.panel);
    cr.move_to(x + 1.6, mid - 1.4);
    cr.line_to(x + 3.0, mid);
    cr.line_to(x + 1.6, mid + 1.4);
    let _ = cr.stroke();
    let x = x + step + 0.8;
    sheet(x, mid - 3.4, 5.6, 6.8, p.surface_raised);
    rounded(cr, x, mid - 3.4, 5.6, 6.8, 1.0);
    pen(faded(p.ink, 0.7));
    for k in 0..3 {
        let y = mid - 1.6 + 1.6 * f64::from(k);
        cr.move_to(x + 1.4, y);
        cr.line_to(x + 4.2, y);
    }
    let _ = cr.stroke();

    // Float and tile switch, floating.
    pen(p.ink);
    cr.rectangle(122.5, mid - 1.0, 4.0, 2.8);
    cr.move_to(124.3, mid - 1.0);
    cr.line_to(124.3, mid - 2.4);
    cr.line_to(128.3, mid - 2.4);
    cr.line_to(128.3, mid + 0.4);
    cr.line_to(126.5, mid + 0.4);
    let _ = cr.stroke();
    bar(120.0, SIZE.1 - 1.0, 11.0, 1.0, p.accent);
    pen(faded(p.ink, 0.5));
    cr.rectangle(134.5, mid - 2.2, 5.0, 4.4);
    cr.move_to(137.0, mid - 2.2);
    cr.line_to(137.0, mid + 2.2);
    cr.move_to(137.0, mid);
    cr.line_to(139.5, mid);
    let _ = cr.stroke();
    // Network, then notifications.
    pen(p.ink);
    cr.rectangle(146.3, mid - 2.6, 1.6, 1.6);
    cr.rectangle(144.5, mid + 1.0, 1.6, 1.6);
    cr.rectangle(148.1, mid + 1.0, 1.6, 1.6);
    cr.move_to(145.3, mid + 1.0);
    cr.line_to(145.3, mid);
    cr.line_to(148.9, mid);
    cr.line_to(148.9, mid + 1.0);
    cr.move_to(147.1, mid - 1.0);
    cr.line_to(147.1, mid);
    let _ = cr.stroke();
    cr.move_to(153.2, mid + 1.4);
    cr.line_to(153.9, mid + 0.6);
    cr.line_to(153.9, mid - 0.8);
    cr.arc(155.5, mid - 0.8, 1.6, std::f64::consts::PI, 0.0);
    cr.line_to(157.1, mid + 0.6);
    cr.line_to(157.8, mid + 1.4);
    cr.close_path();
    cr.move_to(154.8, mid + 2.6);
    cr.line_to(156.2, mid + 2.6);
    let _ = cr.stroke();
    // Clock and the show desktop strip.
    let ui = &t.typography.ui_family;
    text("9:41", ui, 4.4, false, 190.5, mid - 0.8, true);
    text("Sun 27 Dec", ui, 4.4, false, 190.5, mid + 4.0, true);
    bar(192.2, top, 0.5, height, faded(p.ink, 0.18));
}
