//! Core wallpaper: `assets/wallpapers/core/cave-sun-rays.jpg`, decoded once
//! with JPEG DCT scaling to at most 2560 px on the long side, then cropped
//! to cover the output. The decode buffer is dropped right away, so only
//! the output-sized pixmap stays in memory.

use std::path::{Path, PathBuf};

use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

/// Packages install either the whole assets folder or the wallpapers alone.
const DEFAULTS: [&str; 2] = [
    "assets/wallpapers/core/cave-sun-rays.jpg",
    "wallpapers/core/cave-sun-rays.jpg",
];
pub const MAX_DECODE: u32 = 2560;

/// The wallpaper to use: `desktop.wallpaper` when it is a JPEG, else the
/// Core default from the first data directory that has it.
pub fn find(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = configured {
        let jpeg = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg"));
        if jpeg && p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(d) = std::env::var("GLAZE_DATA_DIR") {
        roots.push(PathBuf::from(d));
    }
    roots.extend(
        ["/usr/local/share/glaze", "/usr/share/glaze", "."]
            .iter()
            .map(PathBuf::from),
    );
    find_default(&roots)
}

fn find_default(roots: &[PathBuf]) -> Option<PathBuf> {
    roots
        .iter()
        .flat_map(|r| DEFAULTS.map(|d| r.join(d)))
        .find(|p| p.is_file())
}

/// DCT scale request: the smallest size that still covers `out` (capped at
/// [`MAX_DECODE`]), so the decoder can pick 1/2, 1/4 or 1/8.
pub fn decode_request(src: (u32, u32), out: (u32, u32)) -> (u32, u32) {
    let cover = (out.0 as f64 / src.0 as f64).max(out.1 as f64 / src.1 as f64);
    let cap = MAX_DECODE as f64 / src.0.max(src.1) as f64;
    let k = cover.min(cap).min(1.0);
    (
        ((src.0 as f64 * k).ceil() as u32).max(1),
        ((src.1 as f64 * k).ceil() as u32).max(1),
    )
}

/// Decode `path` and crop-scale it to cover `out_w` x `out_h`.
pub fn load_cover(path: &Path, out_w: u32, out_h: u32) -> Option<Pixmap> {
    let file = std::fs::File::open(path).ok()?;
    let mut dec = jpeg_decoder::Decoder::new(std::io::BufReader::new(file));
    dec.read_info().ok()?;
    let info = dec.info()?;
    let (rw, rh) = decode_request(
        (u32::from(info.width), u32::from(info.height)),
        (out_w, out_h),
    );
    dec.scale(rw.min(65535) as u16, rh.min(65535) as u16).ok()?;
    let data = dec.decode().ok()?;
    let info = dec.info()?;
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    let mut src = Pixmap::new(w, h)?;
    let px = src.data_mut();
    match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => {
            for (i, c) in data.as_chunks::<3>().0.iter().enumerate() {
                px[i * 4..i * 4 + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        jpeg_decoder::PixelFormat::L8 => {
            for (i, &l) in data.iter().enumerate() {
                px[i * 4..i * 4 + 4].copy_from_slice(&[l, l, l, 255]);
            }
        }
        _ => return None,
    }
    drop(data);
    let mut out = Pixmap::new(out_w, out_h)?;
    let k = (out_w as f32 / w as f32).max(out_h as f32 / h as f32);
    let dx = (out_w as f32 - w as f32 * k) / 2.0;
    let dy = (out_h as f32 - h as f32 * k) / 2.0;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_found_in_both_package_layouts() {
        let root = std::env::temp_dir().join(format!("glaze-core-wp-{}", std::process::id()));
        for default in DEFAULTS.iter().rev() {
            let file = root.join(default);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "").unwrap();
            assert_eq!(find_default(std::slice::from_ref(&root)), Some(file));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn decode_request_covers_and_caps() {
        // The shipped photo on a 1280x800 output: covers, below the cap.
        let (w, h) = decode_request((4906, 3258), (1280, 800));
        assert!(w >= 1280 && h >= 800 && w <= MAX_DECODE);
        // A 4K output is capped at 2560 on the long side.
        let (w, _) = decode_request((4906, 3258), (3840, 2160));
        assert_eq!(w, MAX_DECODE);
        // Never upscale in the decoder.
        assert_eq!(decode_request((800, 600), (1920, 1080)), (800, 600));
    }
}
