//! Compositing with XRender: top-level windows are redirected off screen and
//! drawn into the composite overlay window, which is what makes Glaze's
//! animations possible on X11. Everything runs on the X server's CPU or GPU
//! path through Render; nothing here needs OpenGL.
//!
//! Without Composite, Render, Damage or XFixes, with `GLAZE_X11_COMPOSITE=0`,
//! when another compositing manager owns the screen, or when frames stay
//! slower than [`SLOW_FRAME`], glaze-x11 runs as a plain window manager.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use glaze_wm::anim::{MotionConfig, RectF, Visual, WindowAnim};
use glaze_wm::Rect;
use tracing::{debug, info, warn};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::composite::{self, ConnectionExt as _};
use x11rb::protocol::damage::{self, ConnectionExt as _};
use x11rb::protocol::render::{self, ConnectionExt as _, PictOp, Pictformat, Picture};
use x11rb::protocol::shape;
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::{CURRENT_TIME, NONE};

use crate::state::Res;

/// Average paint time over which compositing turns itself off.
pub const SLOW_FRAME: Duration = Duration::from_millis(25);
/// Frame interval while something moves.
pub const FRAME: Duration = Duration::from_millis(16);

/// One top-level window as the compositor sees it.
#[derive(Debug)]
struct CWin {
    win: Window,
    rect: Rect,
    mapped: bool,
    argb: bool,
    format: Pictformat,
    pixmap: Option<Pixmap>,
    picture: Option<Picture>,
    damage: u32,
    anim: Option<WindowAnim>,
    /// InputOnly (the resize bands): never drawn, but kept so the stacking
    /// order stays whole (a ConfigureNotify names its sibling below, and
    /// that is often one of these).
    input_only: bool,
}

/// A window that is gone (closed, minimised, other workspace) but still
/// animating out, drawn from its last pixmap.
#[derive(Debug)]
struct Ghost {
    pixmap: Pixmap,
    picture: Picture,
    rect: Rect,
    argb: bool,
    anim: WindowAnim,
}

pub struct Comp {
    overlay: Window,
    overlay_pic: Picture,
    back: Pixmap,
    back_pic: Picture,
    size: (i32, i32),
    root_format: Pictformat,
    formats: HashMap<Visualid, (Pictformat, u8)>,
    wins: Vec<CWin>,
    ghosts: Vec<Ghost>,
    desktop: render::Color,
    epoch: Instant,
    pub dirty: bool,
    last_paint: Instant,
    slow: Vec<f64>,
    /// Windows drawn translucent (the snap preview).
    pub translucent: Vec<Window>,
    pub motion: MotionConfig,
}

fn fixed(v: f64) -> render::Fixed {
    (v * 65536.0).round() as render::Fixed
}

fn color(c: glaze_wm::frame::Rgba, alpha: f32) -> render::Color {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * alpha * 65535.0) as u16;
    render::Color {
        red: ch(c.r),
        green: ch(c.g),
        blue: ch(c.b),
        alpha: (alpha.clamp(0.0, 1.0) * 65535.0) as u16,
    }
}

impl Comp {
    /// Become the compositing manager, or explain why not.
    pub fn start(
        conn: &RustConnection,
        screen_num: usize,
        owner: Window,
        desktop: glaze_wm::frame::Rgba,
    ) -> Res<Self> {
        if std::env::var("GLAZE_X11_COMPOSITE").is_ok_and(|v| v == "0") {
            return Err("off (GLAZE_X11_COMPOSITE=0)".into());
        }
        for ext in [
            composite::X11_EXTENSION_NAME,
            render::X11_EXTENSION_NAME,
            damage::X11_EXTENSION_NAME,
            xfixes::X11_EXTENSION_NAME,
        ] {
            if conn.extension_information(ext)?.is_none() {
                return Err(format!("the X server has no {ext} extension").into());
            }
        }
        let v = conn.composite_query_version(0, 4)?.reply()?;
        if (v.major_version, v.minor_version) < (0, 3) {
            return Err("Composite 0.3 or newer is needed".into());
        }
        conn.damage_query_version(1, 1)?.reply()?;
        conn.xfixes_query_version(5, 0)?.reply()?;
        conn.render_query_version(0, 11)?.reply()?;

        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        let cm = conn
            .intern_atom(false, format!("_NET_WM_CM_S{screen_num}").as_bytes())?
            .reply()?
            .atom;
        let current = conn.get_selection_owner(cm)?.reply()?.owner;
        if current != NONE {
            return Err("another compositing manager is running".into());
        }
        conn.set_selection_owner(owner, cm, CURRENT_TIME)?;

        let formats = conn.render_query_pict_formats()?.reply()?;
        let mut by_visual = HashMap::new();
        for s in &formats.screens {
            for d in &s.depths {
                for v in &d.visuals {
                    by_visual.insert(v.visual, (v.format, d.depth));
                }
            }
        }
        let root_format = by_visual
            .get(&screen.root_visual)
            .map(|f| f.0)
            .ok_or("no Render format for the root visual")?;

        conn.composite_redirect_subwindows(root, composite::Redirect::MANUAL)?
            .check()
            .map_err(|_| "another program redirects the screen")?;
        let overlay = conn
            .composite_get_overlay_window(root)?
            .reply()?
            .overlay_win;
        // Let input fall through the overlay to the windows below.
        let region = conn.generate_id()?;
        conn.xfixes_create_region(region, &[])?;
        conn.xfixes_set_window_shape_region(overlay, shape::SK::INPUT, 0, 0, region)?;
        conn.xfixes_destroy_region(region)?;

        let size = (
            screen.width_in_pixels as i32,
            screen.height_in_pixels as i32,
        );
        let overlay_pic = conn.generate_id()?;
        conn.render_create_picture(overlay_pic, overlay, root_format, &Default::default())?;
        let (back, back_pic) = make_back(conn, root, screen.root_depth, root_format, size)?;

        let mut comp = Self {
            overlay,
            overlay_pic,
            back,
            back_pic,
            size,
            root_format,
            formats: by_visual,
            wins: Vec::new(),
            ghosts: Vec::new(),
            desktop: color(desktop, 1.0),
            epoch: Instant::now(),
            dirty: true,
            last_paint: Instant::now(),
            slow: Vec::new(),
            translucent: Vec::new(),
            motion: MotionConfig::default(),
        };
        // Every existing top-level, bottom to top.
        let tree = conn.query_tree(root)?.reply()?;
        for w in tree.children {
            comp.add(conn, w);
        }
        Ok(comp)
    }

    fn now(&self) -> Duration {
        self.epoch.elapsed()
    }

    pub fn set_desktop(&mut self, c: glaze_wm::frame::Rgba) {
        self.desktop = color(c, 1.0);
        self.dirty = true;
    }

    fn index(&self, win: Window) -> Option<usize> {
        self.wins.iter().position(|w| w.win == win)
    }

    fn add(&mut self, conn: &RustConnection, win: Window) {
        if win == self.overlay || self.index(win).is_some() {
            return;
        }
        let Ok(Ok(a)) = conn.get_window_attributes(win).map(|c| c.reply()) else {
            return;
        };
        let input_only = a.class == WindowClass::INPUT_ONLY;
        let Ok(Ok(g)) = conn.get_geometry(win).map(|c| c.reply()) else {
            return;
        };
        let (format, depth) = self
            .formats
            .get(&a.visual)
            .copied()
            .unwrap_or((self.root_format, 24));
        let damage = if input_only {
            NONE
        } else {
            let Ok(damage) = conn.generate_id() else {
                return;
            };
            let _ = conn.damage_create(damage, win, damage::ReportLevel::NON_EMPTY);
            damage
        };
        self.wins.push(CWin {
            win,
            rect: Rect::new(
                g.x as i32,
                g.y as i32,
                (g.width + 2 * g.border_width) as i32,
                (g.height + 2 * g.border_width) as i32,
            ),
            mapped: a.map_state == MapState::VIEWABLE,
            argb: depth == 32,
            format,
            pixmap: None,
            picture: None,
            damage,
            anim: None,
            input_only,
        });
        self.dirty = true;
    }

    fn release(conn: &RustConnection, w: &mut CWin) {
        if let Some(p) = w.picture.take() {
            let _ = conn.render_free_picture(p);
        }
        if let Some(p) = w.pixmap.take() {
            let _ = conn.free_pixmap(p);
        }
    }

    fn remove(&mut self, conn: &RustConnection, win: Window) {
        if let Some(i) = self.index(win) {
            let mut w = self.wins.remove(i);
            Self::release(conn, &mut w);
            if w.damage != NONE {
                let _ = conn.damage_destroy(w.damage);
            }
            self.dirty = true;
        }
    }

    /// Keep the window list in stacking order and the pixmaps current.
    pub fn on_event(&mut self, conn: &RustConnection, root: Window, ev: &Event) {
        match ev {
            Event::CreateNotify(e) if e.parent == root => self.add(conn, e.window),
            Event::DestroyNotify(e) => self.remove(conn, e.window),
            Event::ReparentNotify(e) => {
                if e.parent == root {
                    self.add(conn, e.window);
                } else {
                    self.remove(conn, e.window);
                }
            }
            Event::MapNotify(e) => {
                if let Some(i) = self.index(e.window) {
                    self.wins[i].mapped = true;
                    Self::release(conn, &mut self.wins[i]);
                    self.dirty = true;
                }
            }
            Event::UnmapNotify(e) => {
                if let Some(i) = self.index(e.window) {
                    self.wins[i].mapped = false;
                    self.dirty = true;
                }
            }
            Event::ConfigureNotify(e) => {
                if let Some(i) = self.index(e.window) {
                    let r = Rect::new(
                        e.x as i32,
                        e.y as i32,
                        (e.width + 2 * e.border_width) as i32,
                        (e.height + 2 * e.border_width) as i32,
                    );
                    let w = &mut self.wins[i];
                    if (r.w, r.h) != (w.rect.w, w.rect.h) {
                        Self::release(conn, w);
                    }
                    w.rect = r;
                    // Restack: right above its sibling, or at the bottom.
                    let entry = self.wins.remove(i);
                    let pos = if e.above_sibling == NONE {
                        0
                    } else {
                        self.index(e.above_sibling)
                            .map(|p| p + 1)
                            .unwrap_or(self.wins.len())
                    };
                    self.wins.insert(pos, entry);
                    self.dirty = true;
                } else if e.window == root {
                    self.size = (e.width as i32, e.height as i32);
                    if let Ok(depth) = conn.get_geometry(root).map(|c| c.reply().map(|g| g.depth)) {
                        let _ = conn.free_pixmap(self.back);
                        let _ = conn.render_free_picture(self.back_pic);
                        if let Ok((b, p)) =
                            make_back(conn, root, depth.unwrap_or(24), self.root_format, self.size)
                        {
                            self.back = b;
                            self.back_pic = p;
                        }
                    }
                    self.dirty = true;
                }
            }
            Event::CirculateNotify(e) => {
                if let Some(i) = self.index(e.window) {
                    let entry = self.wins.remove(i);
                    if e.place == Place::ON_TOP {
                        self.wins.push(entry);
                    } else {
                        self.wins.insert(0, entry);
                    }
                    self.dirty = true;
                }
            }
            Event::DamageNotify(e) => {
                let _ = conn.damage_subtract(e.damage, NONE, NONE);
                self.dirty = true;
            }
            _ => {}
        }
    }

    // --- animation hooks (called from Glaze::apply) ---------------------------

    /// Something still needs frames. A finished animation counts until a
    /// paint has drawn its end state and dropped it: sampling it just before
    /// the end and then stopping left windows at 99% opacity for good.
    pub fn animating(&self) -> bool {
        !self.ghosts.is_empty() || self.wins.iter().any(|w| w.anim.is_some())
    }

    /// A window appears: open, restore from the taskbar, or slide in.
    pub fn show(&mut self, conn: &RustConnection, win: Window, rect: Rect, how: Show) {
        let now = self.now();
        let m = self.motion;
        // A frame created in this same pass has no CreateNotify processed yet.
        self.add(conn, win);
        if let Some(i) = self.index(win) {
            // It is about to be mapped; the map makes it drawable.
            self.wins[i].rect = rect;
            self.wins[i].anim = Some(match how {
                Show::Open => WindowAnim::open(rect, now, &m),
                Show::Restore(from) => WindowAnim::restore(rect, from, now, &m),
                Show::Slide(dir) => WindowAnim::slide_in(
                    RectF::from(rect).shifted(f64::from(dir * self.size.0), 0.0),
                    rect,
                    now,
                    &m,
                ),
            });
            self.dirty = true;
        }
    }

    /// A shown window glides to a new rect (snap, maximise, tiling).
    pub fn glide(&mut self, win: Window, from: Rect, to: Rect) {
        let now = self.now();
        let m = self.motion;
        if let Some(i) = self.index(win) {
            let start = match self.wins[i].anim.filter(|a| !a.is_done(now)) {
                Some(a) => a.sample(now).rect,
                None => RectF::from(from),
            };
            self.wins[i].anim = Some(WindowAnim::moving(start, to, now, &m));
            self.dirty = true;
        }
    }

    /// A window leaves the screen: keep its last picture and animate it out.
    pub fn hide(&mut self, conn: &RustConnection, win: Window, rect: Rect, how: Hide) {
        let now = self.now();
        let m = self.motion;
        let Some(i) = self.index(win) else {
            return;
        };
        if self.ensure_picture(conn, i).is_none() {
            return;
        }
        let w = &mut self.wins[i];
        let (Some(pixmap), Some(picture)) = (w.pixmap.take(), w.picture.take()) else {
            return;
        };
        let from = match w.anim.take().filter(|a| !a.is_done(now)) {
            Some(a) => {
                let r = a.sample(now).rect;
                Rect::new(r.x as i32, r.y as i32, r.w as i32, r.h as i32)
            }
            None => rect,
        };
        let anim = match how {
            Hide::Close => WindowAnim::close(from, now, &m),
            Hide::Minimize(to) => WindowAnim::minimize(from, to, now, &m),
            Hide::Slide(dir) => WindowAnim::slide_out(
                from,
                RectF::from(from).shifted(f64::from(-dir * self.size.0), 0.0),
                now,
                &m,
            ),
        };
        if anim.is_done(now) {
            let _ = conn.render_free_picture(picture);
            let _ = conn.free_pixmap(pixmap);
            return;
        }
        self.ghosts.push(Ghost {
            pixmap,
            picture,
            rect: w.rect,
            argb: w.argb,
            anim,
        });
        self.dirty = true;
    }

    // --- painting ---------------------------------------------------------------

    fn ensure_picture(&mut self, conn: &RustConnection, i: usize) -> Option<Picture> {
        let w = &mut self.wins[i];
        if w.picture.is_some() {
            return w.picture;
        }
        if !w.mapped || w.input_only {
            return None;
        }
        let pixmap = conn.generate_id().ok()?;
        conn.composite_name_window_pixmap(w.win, pixmap)
            .ok()?
            .check()
            .ok()?;
        let picture = conn.generate_id().ok()?;
        let aux = render::CreatePictureAux::new().subwindowmode(SubwindowMode::INCLUDE_INFERIORS);
        if conn
            .render_create_picture(picture, pixmap, w.format, &aux)
            .ok()?
            .check()
            .is_err()
        {
            let _ = conn.free_pixmap(pixmap);
            return None;
        }
        w.pixmap = Some(pixmap);
        w.picture = Some(picture);
        Some(picture)
    }

    /// Paint if something changed and the frame interval has passed.
    /// Returns false when compositing should be turned off (too slow).
    pub fn paint(&mut self, conn: &RustConnection) -> bool {
        if !self.dirty && !self.animating() {
            return true;
        }
        if self.last_paint.elapsed() < FRAME {
            return true;
        }
        let t0 = Instant::now();
        let now = self.now();
        let (sw, sh) = (self.size.0 as u16, self.size.1 as u16);
        let full = Rectangle {
            x: 0,
            y: 0,
            width: sw,
            height: sh,
        };
        let _ = conn.render_fill_rectangles(PictOp::SRC, self.back_pic, self.desktop, &[full]);
        for i in 0..self.wins.len() {
            if !self.wins[i].mapped || self.wins[i].input_only {
                continue;
            }
            let Some(pic) = self.ensure_picture(conn, i) else {
                continue;
            };
            let w = &self.wins[i];
            let alpha = if self.translucent.contains(&w.win) {
                0.45
            } else {
                1.0
            };
            let visual = match w.anim {
                Some(a) if !a.is_done(now) => a.sample(now),
                _ => Visual {
                    rect: RectF::from(w.rect),
                    alpha: 1.0,
                },
            };
            self.draw(conn, pic, w.rect, w.argb, visual, alpha);
        }
        let ghosts = std::mem::take(&mut self.ghosts);
        for g in ghosts {
            if g.anim.is_done(now) {
                let _ = conn.render_free_picture(g.picture);
                let _ = conn.free_pixmap(g.pixmap);
                continue;
            }
            self.draw(conn, g.picture, g.rect, g.argb, g.anim.sample(now), 1.0);
            self.ghosts.push(g);
        }
        for w in &mut self.wins {
            if w.anim.is_some_and(|a| a.is_done(now)) {
                w.anim = None;
            }
        }
        let _ = conn.render_composite(
            PictOp::SRC,
            self.back_pic,
            NONE,
            self.overlay_pic,
            0,
            0,
            0,
            0,
            0,
            0,
            sw,
            sh,
        );
        // A round trip, so the time covers the server's work too.
        let _ = conn.get_input_focus().map(|c| c.reply());
        self.dirty = false;
        self.last_paint = Instant::now();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.slow.push(ms);
        if self.slow.len() >= 120 {
            let avg = self.slow.iter().sum::<f64>() / self.slow.len() as f64;
            self.slow.clear();
            debug!(avg_ms = avg, "paint time");
            if avg > SLOW_FRAME.as_secs_f64() * 1000.0 {
                warn!(avg_ms = avg, "frames too slow, turning compositing off");
                return false;
            }
        }
        true
    }

    /// Draw `pic` (natural size `rect`) into `visual.rect` with `visual.alpha`.
    fn draw(
        &self,
        conn: &RustConnection,
        pic: Picture,
        rect: Rect,
        argb: bool,
        visual: Visual,
        alpha: f32,
    ) {
        let r = visual.rect;
        let (dw, dh) = (r.w.round().max(1.0), r.h.round().max(1.0));
        let (sx, sy) = (rect.w as f64 / dw, rect.h as f64 / dh);
        let scaled = (sx - 1.0).abs() > 0.001 || (sy - 1.0).abs() > 0.001;
        if scaled {
            let t = render::Transform {
                matrix11: fixed(sx),
                matrix12: 0,
                matrix13: 0,
                matrix21: 0,
                matrix22: fixed(sy),
                matrix23: 0,
                matrix31: 0,
                matrix32: 0,
                matrix33: fixed(1.0),
            };
            let _ = conn.render_set_picture_transform(pic, t);
            let _ = conn.render_set_picture_filter(pic, b"bilinear", &[]);
        }
        let a = visual.alpha * alpha;
        let mut mask = NONE;
        if a < 0.999 {
            if let Ok(m) = conn.generate_id() {
                let c = render::Color {
                    red: 0,
                    green: 0,
                    blue: 0,
                    alpha: (a.clamp(0.0, 1.0) * 65535.0) as u16,
                };
                if conn.render_create_solid_fill(m, c).is_ok() {
                    mask = m;
                }
            }
        }
        let op = if argb || mask != NONE {
            PictOp::OVER
        } else {
            PictOp::SRC
        };
        let _ = conn.render_composite(
            op,
            pic,
            mask,
            self.back_pic,
            0,
            0,
            0,
            0,
            r.x.round() as i16,
            r.y.round() as i16,
            dw as u16,
            dh as u16,
        );
        if mask != NONE {
            let _ = conn.render_free_picture(mask);
        }
        if scaled {
            let id = render::Transform {
                matrix11: fixed(1.0),
                matrix12: 0,
                matrix13: 0,
                matrix21: 0,
                matrix22: fixed(1.0),
                matrix23: 0,
                matrix31: 0,
                matrix32: 0,
                matrix33: fixed(1.0),
            };
            let _ = conn.render_set_picture_transform(pic, id);
            let _ = conn.render_set_picture_filter(pic, b"nearest", &[]);
        }
    }

    /// Give the screen back (compositing turned off at runtime or on exit).
    pub fn stop(mut self, conn: &RustConnection, root: Window) {
        for mut w in std::mem::take(&mut self.wins) {
            Self::release(conn, &mut w);
            if w.damage != NONE {
                let _ = conn.damage_destroy(w.damage);
            }
        }
        for g in self.ghosts.drain(..) {
            let _ = conn.render_free_picture(g.picture);
            let _ = conn.free_pixmap(g.pixmap);
        }
        let _ = conn.render_free_picture(self.back_pic);
        let _ = conn.free_pixmap(self.back);
        let _ = conn.render_free_picture(self.overlay_pic);
        let _ = conn.composite_unredirect_subwindows(root, composite::Redirect::MANUAL);
        let _ = conn.composite_release_overlay_window(root);
        info!("compositing off");
    }
}

/// How a window comes on screen.
#[derive(Debug, Clone, Copy)]
pub enum Show {
    Open,
    Restore(Rect),
    /// Workspace switch; +1 slides in from the right.
    Slide(i32),
}

/// How a window leaves the screen.
#[derive(Debug, Clone, Copy)]
pub enum Hide {
    Close,
    Minimize(Rect),
    Slide(i32),
}

/// Where a minimised window flies when the taskbar gave no button rect.
pub fn default_minimize_target(rest: Rect, output: Rect) -> Rect {
    let w = (rest.w / 5).max(64);
    let h = (rest.h / 5).max(24);
    Rect::new(rest.x + (rest.w - w) / 2, output.y + output.h - h, w, h)
}

fn make_back(
    conn: &RustConnection,
    root: Window,
    depth: u8,
    format: Pictformat,
    size: (i32, i32),
) -> Res<(Pixmap, Picture)> {
    let pixmap = conn.generate_id()?;
    conn.create_pixmap(
        depth,
        pixmap,
        root,
        size.0.max(1) as u16,
        size.1.max(1) as u16,
    )?;
    let pic = conn.generate_id()?;
    conn.render_create_picture(pic, pixmap, format, &Default::default())?;
    Ok((pixmap, pic))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_point() {
        assert_eq!(fixed(1.0), 65536);
        assert_eq!(fixed(0.5), 32768);
    }

    #[test]
    fn premultiplied_colour() {
        let c = color(glaze_wm::frame::Rgba::hex(0xffffff), 0.5);
        assert_eq!(c.alpha, 32767);
        assert_eq!(c.red, 32767);
    }

    #[test]
    fn minimise_target_sits_on_the_bottom_edge() {
        let r = default_minimize_target(Rect::new(100, 100, 500, 300), Rect::new(0, 0, 1280, 800));
        assert_eq!(r, Rect::new(300, 740, 100, 60));
    }
}
