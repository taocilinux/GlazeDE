//! CPU drawing for the Core shell: shaped text through cosmic-text, line
//! icons and SVG artwork through resvg, rectangles through tiny-skia. Every
//! function draws into a premultiplied RGBA `Pixmap`, which the compositor
//! uploads as an `Abgr8888` texture.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Transform};

/// Straight-alpha RGBA colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    pub const fn hex(v: u32, a: u8) -> Self {
        Rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, a)
    }
    fn color(self) -> Color {
        Color::from_rgba8(self.0, self.1, self.2, self.3)
    }
}

/// Windows 10 dark palette, near AMOLED (`docs/design/glaze-core-plan.md`).
pub mod pal {
    use super::Rgba;
    pub const BAR: Rgba = Rgba::hex(0x060606, 240);
    pub const MENU: Rgba = Rgba::hex(0x0c0c0c, 255);
    pub const POPUP: Rgba = Rgba::hex(0x111111, 255);
    pub const BORDER: Rgba = Rgba::hex(0x262626, 255);
    pub const POPUP_BORDER: Rgba = Rgba::hex(0x2b2b2b, 255);
    pub const FIELD: Rgba = Rgba::hex(0x1c1c1c, 255);
    pub const FIELD_BORDER: Rgba = Rgba::hex(0x2e2e2e, 255);
    pub const TEXT: Rgba = Rgba::hex(0xf2f2f2, 255);
    pub const TEXT2: Rgba = Rgba::hex(0xa6a6a6, 255);
    pub const ACCENT: Rgba = Rgba::hex(0x0078d7, 255);
    pub const ACCENT_TEXT: Rgba = Rgba::hex(0x4cc2ff, 255);
    pub const RUNNING: Rgba = Rgba::hex(0x8a8a8a, 255);
    pub const EDGE: Rgba = Rgba::hex(0x3a3a3a, 255);
    pub const HOVER: Rgba = Rgba(255, 255, 255, 20);
    pub const ROW_HOVER: Rgba = Rgba(255, 255, 255, 18);
    pub const ACTIVE: Rgba = Rgba(255, 255, 255, 23);
    pub const PRESSED: Rgba = Rgba(255, 255, 255, 26);
}

pub fn new_pixmap(w: i32, h: i32) -> Pixmap {
    Pixmap::new(w.max(1) as u32, h.max(1) as u32).expect("non-zero pixmap")
}

pub fn fill(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        let mut p = Paint::default();
        p.set_color(c.color());
        pm.fill_rect(r, &p, Transform::identity(), None);
    }
}

pub fn round_fill(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba) {
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut p = Paint::default();
        p.set_color(c.color());
        p.anti_alias = true;
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

/// Rasterise an SVG document to fit `size` x `size`.
pub fn svg(src: &str, size: u32) -> Option<Pixmap> {
    let tree = resvg::usvg::Tree::from_str(src, &resvg::usvg::Options::default()).ok()?;
    let s = tree.size();
    let k = size as f32 / s.width().max(s.height());
    let mut pm = Pixmap::new(size, size)?;
    let (dx, dy) = (
        (size as f32 - s.width() * k) / 2.0,
        (size as f32 - s.height() * k) / 2.0,
    );
    resvg::render(
        &tree,
        Transform::from_scale(k, k).post_translate(dx, dy),
        &mut pm.as_mut(),
    );
    Some(pm)
}

/// Rasterise an SVG document so it covers `w` x `h`, cropping the longer side.
pub fn svg_cover(src: &str, w: u32, h: u32) -> Option<Pixmap> {
    let tree = resvg::usvg::Tree::from_str(src, &resvg::usvg::Options::default()).ok()?;
    let s = tree.size();
    let (w, h, mut pm) = (w as f32, h as f32, Pixmap::new(w, h)?);
    let k = (w / s.width()).max(h / s.height());
    let at = Transform::from_scale(k, k)
        .post_translate((w - s.width() * k) / 2.0, (h - s.height() * k) / 2.0);
    resvg::render(&tree, at, &mut pm.as_mut());
    Some(pm)
}

/// A 24-unit line icon (`body` is SVG markup such as `<path d=".."/>`) in
/// the shell's text colour.
pub fn line_icon(body: &str, size: u32, stroke: f32) -> Option<Pixmap> {
    let src = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\" \
         fill=\"none\" stroke=\"#f2f2f2\" stroke-width=\"{stroke}\" stroke-linecap=\"round\" \
         stroke-linejoin=\"round\">{body}</svg>"
    );
    svg(&src, size)
}

/// Image file (SVG or PNG) scaled into a `size` square.
pub fn image_file(path: &std::path::Path, size: u32) -> Option<Pixmap> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "svg" => svg(&std::fs::read_to_string(path).ok()?, size),
        "png" => {
            let src = Pixmap::load_png(path).ok()?;
            let k = size as f32 / src.width().max(src.height()) as f32;
            let mut pm = Pixmap::new(size, size)?;
            let dx = (size as f32 - src.width() as f32 * k) / 2.0;
            let dy = (size as f32 - src.height() as f32 * k) / 2.0;
            let paint = PixmapPaint {
                quality: tiny_skia::FilterQuality::Bicubic,
                ..Default::default()
            };
            pm.draw_pixmap(
                0,
                0,
                src.as_ref(),
                &paint,
                Transform::from_scale(k, k).post_translate(dx, dy),
                None,
            );
            Some(pm)
        }
        _ => None,
    }
}

/// Turn any artwork into a white mask (the Start logo is drawn white).
pub fn whiten(pm: &mut Pixmap) {
    for px in pm.pixels_mut() {
        let a = px.alpha();
        *px = tiny_skia::PremultipliedColorU8::from_rgba(a, a, a, a).unwrap();
    }
}

pub fn blit(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32) {
    dst.draw_pixmap(
        x,
        y,
        src.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
}

/// Text shaping and glyph rasterising. One per shell; the glyph cache lives
/// as long as the shell.
pub struct Painter {
    fonts: FontSystem,
    cache: SwashCache,
    family: Option<String>,
}

impl Default for Painter {
    fn default() -> Self {
        Self::new()
    }
}

impl Painter {
    pub fn new() -> Self {
        let mut painter = Painter {
            fonts: FontSystem::new(),
            cache: SwashCache::new(),
            family: None,
        };
        painter.use_family(&["Inter", "Noto Sans", "Cantarell", "DejaVu Sans"]);
        painter
    }

    /// Draw the following text in the first of `names` that is installed,
    /// else in the default sans.
    pub fn use_family(&mut self, names: &[&str]) {
        let have = |name: &str| {
            self.fonts
                .db()
                .faces()
                .any(|f| f.families.iter().any(|(n, _)| n == name))
        };
        self.family = names.iter().find(|n| have(n)).map(|n| n.to_string());
    }

    fn buffer(&mut self, text: &str, size: f32, max_w: Option<f32>) -> Buffer {
        let line = (size * 1.3).round();
        let mut buf = Buffer::new(&mut self.fonts, Metrics::new(size, line));
        buf.set_size(&mut self.fonts, max_w, Some(line * 1.5));
        let attrs = match &self.family {
            Some(f) => Attrs::new().family(Family::Name(f)),
            None => Attrs::new().family(Family::SansSerif),
        };
        buf.set_wrap(&mut self.fonts, cosmic_text::Wrap::None);
        buf.set_text(&mut self.fonts, text, &attrs, Shaping::Advanced);
        buf.shape_until_scroll(&mut self.fonts, false);
        buf
    }

    /// Advance width of one line of `text`.
    pub fn width(&mut self, text: &str, size: f32) -> f32 {
        let buf = self.buffer(text, size, None);
        buf.layout_runs().map(|r| r.line_w).fold(0.0, f32::max)
    }

    /// Line height used by [`Painter::text`] for `size`.
    pub fn line_height(size: f32) -> f32 {
        (size * 1.3).round()
    }

    /// Draw one line with its top-left at `(x, y)`, clipped to `max_w`.
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        pm: &mut Pixmap,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        c: Rgba,
        max_w: Option<f32>,
    ) {
        let buf = self.buffer(text, size, max_w);
        let (w, h) = (pm.width() as i32, pm.height() as i32);
        let clip_x = max_w.map(|m| x + m).unwrap_or(w as f32) as i32;
        let (ox, oy) = (x.round() as i32, y.round() as i32);
        let data = pm.data_mut();
        buf.draw(
            &mut self.fonts,
            &mut self.cache,
            cosmic_text::Color::rgba(c.0, c.1, c.2, c.3),
            |gx, gy, gw, gh, col| {
                let a = u32::from(col.a());
                if a == 0 {
                    return;
                }
                for py in oy + gy..oy + gy + gh as i32 {
                    for px in ox + gx..ox + gx + gw as i32 {
                        if px < 0 || py < 0 || px >= w || px >= clip_x || py >= h {
                            continue;
                        }
                        let i = ((py * w + px) * 4) as usize;
                        let src = [
                            u32::from(col.r()) * a / 255,
                            u32::from(col.g()) * a / 255,
                            u32::from(col.b()) * a / 255,
                            a,
                        ];
                        for k in 0..4 {
                            let d = u32::from(data[i + k]);
                            data[i + k] = (src[k] + d * (255 - a) / 255).min(255) as u8;
                        }
                    }
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_icon_and_shapes_draw() {
        let icon = line_icon("<path d=\"M3 3h18v18H3z\"/>", 24, 1.5).unwrap();
        assert!(icon.pixels().iter().any(|p| p.alpha() > 0));
        let mut pm = new_pixmap(10, 10);
        fill(&mut pm, 0.0, 0.0, 10.0, 10.0, pal::BAR);
        assert_eq!(pm.pixel(5, 5).unwrap().alpha(), 240);
        let mut white = icon.clone();
        whiten(&mut white);
        let p = white.pixels().iter().find(|p| p.alpha() > 0).unwrap();
        assert_eq!(p.red(), p.alpha());
    }
}
