//! `zwlr_screencopy_manager_v1` (version 3) server, shm buffers only: what
//! `grim` and most screenshot tools use. A copy request is served on the
//! output's next rendered frame by drawing the same elements into an
//! offscreen texture and reading it back.
//!
//! Nothing is captured while the session is locked; those requests fail.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture};
use smithay::backend::renderer::{Bind, ExportMem, Offscreen, TextureMapping};
use smithay::output::Output;
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};
use smithay::reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm};
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use smithay::utils::{Physical, Rectangle, Size, Transform};
use smithay::wayland::shm;
use tracing::{debug, warn};

use crate::render::GlazeElement;
use crate::state::State;

const VERSION: u32 = 3;

/// What a frame object captures.
pub struct FrameData {
    output: Option<Output>,
    region: Rectangle<i32, Physical>,
    used: AtomicBool,
}

struct Pending {
    frame: ZwlrScreencopyFrameV1,
    buffer: WlBuffer,
    output: Output,
    region: Rectangle<i32, Physical>,
    with_damage: bool,
}

#[derive(Default)]
pub struct ScreencopyState {
    pending: Vec<Pending>,
}

impl ScreencopyState {
    pub fn new(dh: &DisplayHandle) -> Self {
        dh.create_global::<State, ZwlrScreencopyManagerV1, ()>(VERSION, ());
        Self::default()
    }

    pub fn wants(&self, output: &Output) -> bool {
        self.pending.iter().any(|p| &p.output == output)
    }
}

fn output_size(output: &Output) -> Option<Size<i32, Physical>> {
    output.current_mode().map(|m| m.size)
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for State {
    fn bind(
        _state: &mut State,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, State>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for State {
    fn request(
        state: &mut State,
        _client: &Client,
        _resource: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        use zwlr_screencopy_manager_v1::Request;
        let (frame, output, region) = match request {
            Request::CaptureOutput { frame, output, .. } => {
                let out = Output::from_resource(&output);
                let region = out.as_ref().and_then(output_size).map(Rectangle::from_size);
                (frame, out, region)
            }
            Request::CaptureOutputRegion {
                frame,
                output,
                x,
                y,
                width,
                height,
                ..
            } => {
                let out = Output::from_resource(&output);
                let region = out.as_ref().and_then(|o| {
                    let size = output_size(o)?;
                    let scale = o.current_scale().fractional_scale();
                    let r = Rectangle::<i32, Physical>::new(
                        (
                            (f64::from(x) * scale).round() as i32,
                            (f64::from(y) * scale).round() as i32,
                        )
                            .into(),
                        (
                            (f64::from(width) * scale).round() as i32,
                            (f64::from(height) * scale).round() as i32,
                        )
                            .into(),
                    );
                    r.intersection(Rectangle::from_size(size))
                });
                (frame, out, region)
            }
            Request::Destroy => return,
            _ => return,
        };
        let usable = !state.locked && output.is_some();
        let region = region.filter(|r| r.size.w > 0 && r.size.h > 0);
        let frame = data_init.init(
            frame,
            FrameData {
                output,
                region: region.unwrap_or_default(),
                used: AtomicBool::new(false),
            },
        );
        match region {
            Some(r) if usable => {
                frame.buffer(
                    wl_shm::Format::Xrgb8888,
                    r.size.w as u32,
                    r.size.h as u32,
                    r.size.w as u32 * 4,
                );
                if frame.version() >= 3 {
                    frame.buffer_done();
                }
            }
            _ => frame.failed(),
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for State {
    fn request(
        state: &mut State,
        _client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        use zwlr_screencopy_frame_v1::Request;
        let (buffer, with_damage) = match request {
            Request::Copy { buffer } => (buffer, false),
            Request::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        if data.used.swap(true, Ordering::Relaxed) {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::AlreadyUsed,
                "frame already used",
            );
            return;
        }
        let Some(output) = data.output.clone() else {
            frame.failed();
            return;
        };
        let r = data.region;
        let fits = shm::with_buffer_contents(&buffer, |_, _, b| {
            b.width == r.size.w
                && b.height == r.size.h
                && b.stride >= r.size.w * 4
                && matches!(
                    b.format,
                    wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888
                )
        })
        .unwrap_or(false);
        if !fits || state.locked {
            frame.failed();
            return;
        }
        state.screencopy.pending.push(Pending {
            frame: frame.clone(),
            buffer,
            output,
            region: r,
            with_damage,
        });
        state.needs_redraw = true;
    }
}

/// Render `elements` (already built for `output`'s frame) offscreen and read
/// the pixels back: tightly packed RGBA rows, plus whether they are bottom-up.
fn capture(
    renderer: &mut GlesRenderer,
    size: Size<i32, Physical>,
    elements: &[GlazeElement],
    clear: [f32; 4],
) -> Result<(Vec<u8>, bool), String> {
    let mut texture: GlesTexture = Offscreen::<GlesTexture>::create_buffer(
        renderer,
        Fourcc::Abgr8888,
        (size.w, size.h).into(),
    )
    .map_err(|e| format!("offscreen: {e}"))?;
    let mut tracker = OutputDamageTracker::new((size.w, size.h), 1.0, Transform::Normal);
    let mut target = renderer
        .bind(&mut texture)
        .map_err(|e| format!("bind: {e}"))?;
    tracker
        .render_output(renderer, &mut target, 0, elements, clear)
        .map_err(|e| format!("render: {e:?}"))?;
    let mapping = renderer
        .copy_framebuffer(
            &target,
            Rectangle::from_size((size.w, size.h).into()),
            Fourcc::Abgr8888,
        )
        .map_err(|e| format!("copy: {e}"))?;
    let flipped = mapping.flipped();
    let bytes = renderer
        .map_texture(&mapping)
        .map_err(|e| format!("map: {e}"))?
        .to_vec();
    Ok((bytes, flipped))
}

/// Serve every pending copy for `output` from this frame's elements.
pub fn serve(
    state: &mut State,
    renderer: &mut GlesRenderer,
    output: &Output,
    elements: &[GlazeElement],
    clear: [f32; 4],
) {
    if !state.screencopy.wants(output) {
        return;
    }
    let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut state.screencopy.pending)
        .into_iter()
        .partition(|p| &p.output == output);
    state.screencopy.pending = rest;
    let Some(size) = output_size(output) else {
        mine.iter().for_each(|p| p.frame.failed());
        return;
    };
    let shot = if state.locked {
        Err("session locked".to_string())
    } else {
        capture(renderer, size, elements, clear)
    };
    let (pixels, flipped) = match shot {
        Ok(s) => s,
        Err(e) => {
            warn!(error = %e, "screencopy failed");
            mine.iter().for_each(|p| p.frame.failed());
            return;
        }
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let full_stride = size.w as usize * 4;
    for p in mine {
        let r = p.region;
        let written = shm::with_buffer_contents_mut(&p.buffer, |ptr, len, b| {
            let stride = b.stride as usize;
            let need = b.offset as usize + stride * r.size.h as usize;
            if need > len {
                return false;
            }
            // SAFETY: the pool is at least `need` bytes long (checked above).
            let dst = unsafe {
                std::slice::from_raw_parts_mut(
                    ptr.add(b.offset as usize),
                    stride * r.size.h as usize,
                )
            };
            for row in 0..r.size.h as usize {
                // GL reads rows bottom-up; `flipped` reports a mapping that is
                // already top-down (checked against grim on real hardware).
                let src_row = if !flipped {
                    size.h as usize - 1 - (r.loc.y as usize + row)
                } else {
                    r.loc.y as usize + row
                };
                let src = &pixels[src_row * full_stride + r.loc.x as usize * 4..]
                    [..r.size.w as usize * 4];
                let out = &mut dst[row * stride..][..r.size.w as usize * 4];
                // RGBA (Abgr8888 in memory) to BGRX (Xrgb8888 in memory).
                for (d, s) in out
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src.as_chunks::<4>().0)
                {
                    *d = [s[2], s[1], s[0], 0xff];
                }
            }
            true
        })
        .unwrap_or(false);
        if !written {
            p.frame.failed();
            continue;
        }
        p.frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
        if p.with_damage {
            p.frame.damage(0, 0, r.size.w as u32, r.size.h as u32);
        }
        let secs = now.as_secs();
        p.frame
            .ready((secs >> 32) as u32, secs as u32, now.subsec_nanos());
        debug!(w = r.size.w, h = r.size.h, "screencopy served");
    }
}
