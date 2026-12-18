//! Building the frame: layer surfaces, windows with Glaze paper frames,
//! animated transforms, closing-window ghosts and the client cursor.
//!
//! Elements are produced top-most first (Smithay's convention) and handed to
//! an `OutputDamageTracker`, so only what changed is redrawn. Running
//! animations change their elements every frame; everything else is static
//! and costs nothing once drawn.

use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::seat::WaylandFocus;
use std::time::Duration;

use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::solid::{SolidColorBuffer, SolidColorRenderElement};
use smithay::backend::renderer::element::surface::{
    render_elements_from_surface_tree, WaylandSurfaceRenderElement,
};
use smithay::backend::renderer::element::texture::TextureRenderElement;
use smithay::backend::renderer::element::utils::{
    CropRenderElement, Relocate, RelocateRenderElement, RescaleRenderElement,
};
use smithay::backend::renderer::element::{AsRenderElements, Id, Kind};
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture};
use smithay::backend::renderer::utils::RendererSurfaceStateUserData;
use smithay::backend::renderer::Renderer;
use smithay::desktop::utils::send_frames_surface_tree;
use smithay::desktop::{layer_map_for_output, Window};
use smithay::input::pointer::{CursorImageAttributes, CursorImageStatus};
use smithay::output::Output;
use smithay::reexports::wayland_server::Resource;
use smithay::utils::{Logical, Physical, Point, Scale, Size, Transform};
use smithay::wayland::compositor::{with_states, with_surface_tree_downward, TraversalAction};
use smithay::wayland::shell::wlr_layer::Layer;

use crate::anim::{RectF, Visual};
use crate::frame::{FrameGeometry, Insets, Rgba, TITLE_H};
use crate::state::{Ghost, GhostSurface, State, TitleBuffer};

#[path = "overview.rs"]
pub(crate) mod overview;
#[path = "snap_ui.rs"]
pub(crate) mod snap_ui;

smithay::backend::renderer::element::render_elements! {
    pub GlazeElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Window=RelocateRenderElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>,
    OverviewPreview=CropRenderElement<RelocateRenderElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>>,
    SlideSurface=CropRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    SlideTitle=CropRenderElement<MemoryRenderBufferRenderElement<GlesRenderer>>,
    SlideSolid=CropRenderElement<SolidColorRenderElement>,
    Solid=SolidColorRenderElement,
    Memory=MemoryRenderBufferRenderElement<GlesRenderer>,
    Texture=TextureRenderElement<GlesTexture>,
}

/// Solid-colour buffers for one frame: left, right, bottom hairlines and the
/// two shadow strips. Kept per window so damage tracking sees stable ids.
pub struct FrameParts {
    pub bufs: [SolidColorBuffer; 5],
}

impl Default for FrameParts {
    fn default() -> Self {
        Self {
            bufs: std::array::from_fn(|_| SolidColorBuffer::default()),
        }
    }
}

fn phys(p: (f64, f64), scale: f64) -> Point<i32, Physical> {
    Point::from(((p.0 * scale).round() as i32, (p.1 * scale).round() as i32))
}

/// Map an outer-frame-relative rect through the visual transform.
fn map_rect(rest: &RectF, vis: &RectF, r: glaze_wm::Rect) -> RectF {
    let (x0, y0) = vis.map_from(rest, f64::from(r.x), f64::from(r.y));
    let (x1, y1) = vis.map_from(rest, f64::from(r.x + r.w), f64::from(r.y + r.h));
    RectF {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0.0),
        h: (y1 - y0).max(0.0),
    }
}

fn solid(
    buf: &mut SolidColorBuffer,
    r: RectF,
    color: Rgba,
    alpha: f32,
    scale: f64,
) -> Option<GlazeElement> {
    let x0 = r.x.round() as i32;
    let y0 = r.y.round() as i32;
    let w = ((r.x + r.w).round() as i32 - x0).max(0);
    let h = ((r.y + r.h).round() as i32 - y0).max(0);
    if w == 0 || h == 0 {
        return None;
    }
    buf.update((w, h), color.premultiplied());
    Some(GlazeElement::Solid(SolidColorRenderElement::from_buffer(
        buf,
        phys((f64::from(x0), f64::from(y0)), scale),
        scale,
        alpha,
        Kind::Unspecified,
    )))
}

/// Shift a global logical rect into output-local coordinates.
fn local(r: RectF, off: (f64, f64)) -> RectF {
    RectF {
        x: r.x - off.0,
        y: r.y - off.1,
        ..r
    }
}

/// Frame (title bar, hairlines, shadow) elements for one window, top first.
#[allow(clippy::too_many_arguments)]
fn frame_elements(
    renderer: &mut GlesRenderer,
    out: &mut Vec<GlazeElement>,
    parts: &mut FrameParts,
    title: Option<&crate::state::TitleBuffer>,
    prev_title: Option<(&crate::state::TitleBuffer, f32)>,
    rest: glaze_wm::Rect,
    visual: Visual,
    focused: bool,
    shadows: bool,
    palette: &crate::frame::Palette,
    scale: f64,
    off: (f64, f64),
) {
    let rest_f = RectF::from(rest);
    let vis = visual.rect;
    let g = FrameGeometry::for_outer(rest);
    // Focus change: the previous title bar fades out on top of the new one.
    // The title buffer is painted at the window's rest width; scale it as a
    // whole into the moving title rect (src = the full buffer; without an
    // explicit src Smithay crops the buffer to the destination size).
    let full = |t: &crate::state::TitleBuffer| {
        Some(smithay::utils::Rectangle::<f64, Logical>::from_size(
            (f64::from(t.size.0), f64::from(t.size.1)).into(),
        ))
    };
    if let Some((tb, a)) = prev_title {
        let tr = local(map_rect(&rest_f, &vis, g.title), off);
        let size: Size<i32, Logical> =
            (tr.w.round().max(1.0) as i32, tr.h.round().max(1.0) as i32).into();
        if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            Point::<f64, Physical>::from((tr.x * scale, tr.y * scale)),
            &tb.buffer,
            Some(visual.alpha * a),
            full(tb),
            Some(size),
            Kind::Unspecified,
        ) {
            out.push(GlazeElement::Memory(e));
        }
    }
    if let Some(tb) = title {
        let tr = local(map_rect(&rest_f, &vis, g.title), off);
        let size: Size<i32, Logical> =
            (tr.w.round().max(1.0) as i32, tr.h.round().max(1.0) as i32).into();
        if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            Point::<f64, Physical>::from((tr.x * scale, tr.y * scale)),
            &tb.buffer,
            Some(visual.alpha),
            full(tb),
            Some(size),
            Kind::Unspecified,
        ) {
            out.push(GlazeElement::Memory(e));
        }
    }
    let shadow = if focused {
        palette.shadow
    } else {
        palette.shadow_inactive
    };
    let [left, right, bottom, sr, sb] = &mut parts.bufs;
    // Low power (software GL): no shadow strips, two fewer blended
    // rectangles per window that also widen every damage region.
    let shadow_strips =
        shadows.then_some([(sr, g.shadow_right, shadow), (sb, g.shadow_bottom, shadow)]);
    for (buf, r, c) in [
        (left, g.left, palette.stroke),
        (right, g.right, palette.stroke),
        (bottom, g.bottom, palette.stroke),
    ]
    .into_iter()
    .chain(shadow_strips.into_iter().flatten())
    {
        if let Some(e) = solid(
            buf,
            local(map_rect(&rest_f, &vis, r), off),
            c,
            visual.alpha,
            scale,
        ) {
            out.push(e);
        }
    }
}

/// The snap preview: a translucent, accent-tinted paper sheet with a
/// terracotta hairline edge and a faint hard offset sheet (no blur).
fn preview_elements(
    out: &mut Vec<GlazeElement>,
    parts: &mut FrameParts,
    r: RectF,
    alpha: f32,
    palette: &crate::frame::Palette,
    scale: f64,
) {
    let [top, bottom, left, right, fill] = &mut parts.bufs;
    let edge = palette.accent;
    let edges = [
        (top, RectF { h: 1.0, ..r }),
        (
            bottom,
            RectF {
                y: r.y + r.h - 1.0,
                h: 1.0,
                ..r
            },
        ),
        (left, RectF { w: 1.0, ..r }),
        (
            right,
            RectF {
                x: r.x + r.w - 1.0,
                w: 1.0,
                ..r
            },
        ),
    ];
    for (buf, rr) in edges {
        if let Some(e) = solid(buf, rr, edge, 0.9 * alpha, scale) {
            out.push(e);
        }
    }
    let sheet = palette.title_bg.mix(palette.accent, 0.16);
    let inner = RectF {
        x: r.x + 1.0,
        y: r.y + 1.0,
        w: (r.w - 2.0).max(0.0),
        h: (r.h - 2.0).max(0.0),
    };
    if let Some(e) = solid(fill, inner, sheet, 0.42 * alpha, scale) {
        out.push(e);
    }
}

/// The geometry used for rendering and pointer hit testing.
pub(crate) struct WindowGeometry {
    rest: glaze_wm::Rect,
    visual: Visual,
    insets: Insets,
    frame_rect: Option<glaze_wm::Rect>,
    client: glaze_wm::Rect,
    from: RectF,
    to: RectF,
    moving: bool,
}

fn resize_visual(
    running: Option<crate::anim::WindowAnim>,
    now: Duration,
    target: glaze_wm::Rect,
    rest: glaze_wm::Rect,
    waiting: bool,
) -> Visual {
    running.map(|a| a.sample(now)).unwrap_or(Visual {
        rect: RectF::from(if waiting { target } else { rest }),
        alpha: 1.0,
    })
}

impl WindowGeometry {
    pub(crate) fn new(
        entry: &crate::state::WindowEntry,
        target: glaze_wm::Rect,
        wm: &crate::wm::WindowManager,
        resizing: Option<&(String, crate::frame::Edges)>,
        motion: crate::anim::MotionConfig,
        now: Duration,
    ) -> Self {
        let running = entry.anim.filter(|a| !a.is_done(now));
        let unsnapping = running.is_some_and(|a| a.kind == crate::anim::AnimKind::Unsnap);
        let moving = unsnapping || running.is_some_and(|a| a.kind == crate::anim::AnimKind::Move);
        let insets = entry.insets(wm);
        let actual = entry.window.geometry().size;
        let want = insets.client(target);
        let mismatch = actual.w > 0 && actual.h > 0 && (actual.w, actual.h) != (want.w, want.h);
        // The easing clock and a client's configure/commit run independently.
        // At the end of a snap keep mapping the old buffer into the final
        // bounds until the client commits its answer. Interactive resizes
        // still track the actual buffer, including application size limits.
        let waiting = running.is_none()
            && mismatch
            && !resizing.is_some_and(|(id, _)| entry.id.as_ref() == Some(id))
            && entry
                .toplevel()
                .is_some_and(|t| t.current_state().size != Some((want.w, want.h).into()));
        let gliding = waiting
            || unsnapping
            || (moving
                && (!motion.low_power
                    || running.is_some_and(|a| a.from.w != a.to.w || a.from.h != a.to.h)));
        // Draw the frame around the buffer the client actually committed,
        // not the size we asked for: while a client catches up with a
        // resize (llvmpipe clients take 50-100 ms), frame and content stay
        // glued instead of showing gaps or clipped content. During an
        // interactive resize the edge opposite the dragged one stays put.
        let rest = if mismatch && (running.is_none() || gliding) {
            let w = actual.w + insets.left + insets.right;
            let h = actual.h + insets.top + insets.bottom;
            let edges = resizing
                .filter(|(id, _)| entry.id.as_deref() == Some(id.as_str()))
                .map(|(_, e)| *e)
                .unwrap_or_default();
            let x = if edges.left {
                target.x + target.w - w
            } else {
                target.x
            };
            let y = if edges.top {
                target.y + target.h - h
            } else {
                target.y
            };
            glaze_wm::Rect::new(x, y, w, h)
        } else {
            target
        };
        let mut visual = resize_visual(running, now, target, rest, waiting);
        if moving && !gliding {
            visual.rect = RectF {
                x: visual.rect.x.round(),
                y: visual.rect.y.round(),
                w: f64::from(rest.w),
                h: f64::from(rest.h),
            };
        }
        // Resize the client inside fixed frame insets for geometry glides.
        // The title and its controls are painted at the current frame width.
        let frame_rect = (gliding && insets != Insets::NONE).then(|| {
            let r = visual.rect;
            let x = r.x.round() as i32;
            let y = r.y.round() as i32;
            glaze_wm::Rect::new(
                x,
                y,
                (r.x + r.w).round() as i32 - x,
                (r.y + r.h).round() as i32 - y,
            )
        });
        let client = insets.client(rest);
        let (from, to) = match frame_rect {
            Some(frame) => (RectF::from(client), RectF::from(insets.client(frame))),
            None => (RectF::from(rest), visual.rect),
        };
        Self {
            rest,
            visual,
            insets,
            frame_rect,
            client,
            from,
            to,
            moving,
        }
    }

    pub(crate) fn frame_hit(
        &self,
        pos: Point<f64, Logical>,
        resizable: bool,
    ) -> Option<crate::frame::FramePart> {
        if self.insets == Insets::NONE {
            return None;
        }
        let (frame, x, y) = if let Some(frame) = self.frame_rect {
            (frame, pos.x, pos.y)
        } else {
            let (x, y) = RectF::from(self.rest).map_from(&self.visual.rect, pos.x, pos.y);
            (self.rest, x, y)
        };
        crate::frame::hit_test(
            frame.w,
            frame.h,
            x.floor() as i32 - frame.x,
            y.floor() as i32 - frame.y,
            resizable,
        )
    }

    pub(crate) fn surface_point(
        &self,
        pos: Point<f64, Logical>,
        entry: &crate::state::WindowEntry,
    ) -> Point<f64, Logical> {
        let (x, y) = self.from.map_from(&self.to, pos.x, pos.y);
        let origin = entry.window.geometry().loc;
        (
            x - f64::from(self.client.x - origin.x),
            y - f64::from(self.client.y - origin.y),
        )
            .into()
    }
}

fn ghost_surfaces(
    out: &mut Vec<GlazeElement>,
    ghost: &Ghost,
    visual: Visual,
    scale: f64,
    off: (f64, f64),
) {
    let rest_f = RectF::from(ghost.rest);
    let client = ghost.insets.client(ghost.rest);
    for s in &ghost.surfaces {
        let r = local(
            map_rect(
                &rest_f,
                &visual.rect,
                glaze_wm::Rect::new(
                    client.x + s.offset.x,
                    client.y + s.offset.y,
                    s.size.w,
                    s.size.h,
                ),
            ),
            off,
        );
        out.push(GlazeElement::Texture(
            TextureRenderElement::from_static_texture(
                s.id.clone(),
                s.context.clone(),
                Point::<f64, Physical>::from((r.x * scale, r.y * scale)),
                s.texture.clone(),
                s.scale,
                s.transform,
                Some(visual.alpha),
                Some(s.src),
                Some((r.w.round().max(1.0) as i32, r.h.round().max(1.0) as i32).into()),
                None,
                Kind::Unspecified,
            ),
        ));
    }
}

/// Build every element for `output`, top-most first.
pub fn output_elements(
    renderer: &mut GlesRenderer,
    state: &mut State,
    output: &Output,
) -> Vec<GlazeElement> {
    let scale = output.current_scale().fractional_scale();
    let now = state.now();
    let mut out: Vec<GlazeElement> = Vec::new();
    let output_geo = state.space.output_geometry(output).unwrap_or_default();
    let off = (f64::from(output_geo.loc.x), f64::from(output_geo.loc.y));
    let pointer_here = output_geo.to_f64().contains(state.pointer_location);

    // Log-out fade to ink, above everything (including the pointer).
    if let Some(t0) = state.exit_fade {
        let d = state.motion.duration(crate::anim::durations::LOGOUT);
        let t = if d.is_zero() {
            1.0
        } else {
            (now.saturating_sub(t0).as_secs_f64() / d.as_secs_f64()).min(1.0)
        };
        let full = RectF {
            x: 0.0,
            y: 0.0,
            w: f64::from(output_geo.size.w),
            h: f64::from(output_geo.size.h),
        };
        if let Some(e) = solid(
            &mut state.fade_buf,
            full,
            Rgba::hex(0x2B2926),
            t as f32,
            scale,
        ) {
            out.push(e);
        }
    }

    // Pointer. On the DRM backend Glaze draws it (theme image for named
    // cursors and the frame/grab cursor); nested, the parent draws its own
    // pointer and only client cursor surfaces are composited.
    let named = state.frame_cursor.or(match &state.cursor_status {
        CursorImageStatus::Named(icon) => Some(*icon),
        _ => None,
    });
    let hidden =
        matches!(state.cursor_status, CursorImageStatus::Hidden) && state.frame_cursor.is_none();
    if state.software_cursor && pointer_here && !hidden {
        if let Some(icon) = named {
            let img = state
                .cursors
                .get_or_insert_with(crate::cursor::CursorCache::from_env)
                .get(icon);
            let p = state.pointer_location - img.hotspot.to_f64();
            if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                Point::<f64, Physical>::from(((p.x - off.0) * scale, (p.y - off.1) * scale)),
                &img.buffer,
                None,
                None,
                None,
                Kind::Cursor,
            ) {
                out.push(GlazeElement::Memory(e));
            }
        }
    }
    if let (CursorImageStatus::Surface(surface), None) = (&state.cursor_status, state.frame_cursor)
    {
        if surface.is_alive() && pointer_here {
            let hotspot = with_states(surface, |s| {
                s.data_map
                    .get::<std::sync::Mutex<CursorImageAttributes>>()
                    .map(|a| a.lock().unwrap().hotspot)
                    .unwrap_or_default()
            });
            let p = state.pointer_location - hotspot.to_f64();
            out.extend(
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                    renderer,
                    surface,
                    phys((p.x - off.0, p.y - off.1), scale),
                    scale,
                    1.0,
                    Kind::Cursor,
                )
                .into_iter()
                .map(GlazeElement::Surface),
            );
        }
    }

    // Drag-and-drop icon, under the pointer's hotspot.
    if let Some(icon) = state.dnd_icon.as_ref().filter(|s| s.is_alive()) {
        if pointer_here {
            let p = state.pointer_location + state.dnd_icon_offset.to_f64();
            out.extend(
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                    renderer,
                    icon,
                    phys((p.x - off.0, p.y - off.1), scale),
                    scale,
                    1.0,
                    Kind::Unspecified,
                )
                .into_iter()
                .map(GlazeElement::Surface),
            );
        }
    }

    // Alt+Tab switcher: centred on the primary output, above everything.
    if let (Some((_, _, buf, (sw, sh))), Some(primary)) = (&state.switcher, state.output.as_ref()) {
        if primary == output {
            let d = state.motion.duration(crate::anim::durations::SWITCHER);
            let t = if d.is_zero() {
                1.0
            } else {
                (now.saturating_sub(state.switcher_since).as_secs_f64() / d.as_secs_f64()).min(1.0)
            };
            let t = crate::anim::Easing::OutCubic.apply(t);
            let k = 0.96 + 0.04 * t;
            let (w, h) = (f64::from(*sw) * k, f64::from(*sh) * k);
            let x = (f64::from(output_geo.size.w) - w) / 2.0;
            let y = (f64::from(output_geo.size.h) - h) / 2.0;
            if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                Point::<f64, Physical>::from((x * scale, y * scale)),
                buf,
                Some(t as f32),
                None,
                Some((w.round() as i32, h.round() as i32).into()),
                Kind::Unspecified,
            ) {
                out.push(GlazeElement::Memory(e));
            }
        }
    }

    // Locked: the lock surface of this output and nothing else (the clear
    // colour is the paper background, also shown if the locker died).
    if state.locked {
        if let Some((_, lock)) = state
            .lock_surfaces
            .iter()
            .find(|(o, s)| o == output && s.alive())
        {
            let d = state.motion.duration(crate::anim::durations::LOCK);
            let a = if d.is_zero() {
                1.0
            } else {
                (now.saturating_sub(state.locked_since).as_secs_f64() / d.as_secs_f64()).min(1.0)
            };
            out.extend(
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                    renderer,
                    lock.wl_surface(),
                    phys((0.0, 0.0), scale),
                    scale,
                    a as f32,
                    Kind::Unspecified,
                )
                .into_iter()
                .map(GlazeElement::Surface),
            );
        }
        return out;
    }

    let shadows = !state.motion.low_power;
    let motion = state.motion;
    let popup_slide = crate::anim::popup_slide(&state.motion);
    type Seen = std::collections::HashMap<
        smithay::reexports::wayland_server::backend::ObjectId,
        crate::anim::PopupMotion,
    >;
    let layer_elements = |renderer: &mut GlesRenderer,
                          layers: &[Layer],
                          out: &mut Vec<GlazeElement>,
                          fade: bool,
                          layer_seen: &mut Seen,
                          frames: &mut crate::state::PopupFrames,
                          ghosts: &mut Vec<Ghost>| {
        let map = layer_map_for_output(output);
        for layer in layers {
            for l in map.layers_on(*layer).rev() {
                let Some(geo) = map.layer_geometry(l) else {
                    continue;
                };
                let id = l.wl_surface().id();
                if l.namespace().ends_with("-click-catcher") {
                    continue;
                }
                let loc = geo.loc.to_f64().to_physical_precise_round(scale);
                // Smithay normally flattens the layer and all its popups into
                // one list. Apply the transform to each popup tree separately
                // so the desktop and taskbar stay put.
                if matches!(
                    l.namespace(),
                    "glaze-panel" | "glaze-desktop" | "glaze-nav-bar"
                ) {
                    for (popup, anchor) in
                        smithay::desktop::PopupManager::popups_for_surface(l.wl_surface())
                    {
                        let surface = popup.wl_surface();
                        let offset = anchor - popup.geometry().loc;
                        let Some(size) = mapped_size(surface) else {
                            continue;
                        };
                        let start = geo.loc + offset;
                        let origin = output_geo.loc + start;
                        let rect = glaze_wm::Rect::new(origin.x, origin.y, size.w, size.h);
                        let at = layer_seen.entry(surface.id()).or_insert_with(|| {
                            // A rapid re-open can create a new Wayland object.
                            // Resume the matching snapshot instead of drawing both.

                            let visible = ghosts
                                .iter()
                                .position(|g| {
                                    g.popup_parent.as_ref() == Some(&id) && g.rest == rect
                                })
                                .map(|i| 1.0 - ghosts.remove(i).anim.progress.value(now))
                                .unwrap_or(0.0);
                            let direction = if start.y + size.h / 2 < geo.loc.y + geo.size.h / 2 {
                                1.0
                            } else {
                                -1.0
                            };
                            let travel = if l.namespace() == "glaze-panel"
                                && size.h > output_geo.size.h / 2
                            {
                                popup_slide * 4.0
                            } else {
                                popup_slide
                            };
                            crate::anim::PopupMotion::new(now, &motion, direction * travel, visible)
                        });
                        let (alpha, dy) = at.sample(now);
                        if at.running() {
                            tracing::trace!(target: "glaze_frames", visible = alpha, "popup");
                        }
                        let mut position = loc + offset.to_f64().to_physical(scale).to_i32_round();
                        position.y += (dy * scale).round() as i32;
                        out.extend(
                            render_elements_from_surface_tree::<
                                _,
                                WaylandSurfaceRenderElement<GlesRenderer>,
                            >(
                                renderer, surface, position, scale, alpha, Kind::Unspecified
                            )
                            .into_iter()
                            .map(GlazeElement::Surface),
                        );
                        // GTK can destroy a popup's role and detach its buffer
                        // in either order. Keep the imported texture after drawing.
                        if !motion.reduced {
                            let surfaces = capture_surface(renderer, surface);
                            if !surfaces.is_empty() {
                                frames.insert(
                                    surface.id(),
                                    crate::state::PopupFrame {
                                        parent: id.clone(),
                                        rest: rect,
                                        surfaces,
                                    },
                                );
                            }
                        }
                    }
                    for ghost in ghosts
                        .iter()
                        .filter(|g| g.popup_parent.as_ref() == Some(&id))
                    {
                        ghost_surfaces(out, ghost, ghost.anim.sample(now), scale, off);
                    }
                    out.extend(
                        render_elements_from_surface_tree::<
                            _,
                            WaylandSurfaceRenderElement<GlesRenderer>,
                        >(
                            renderer, l.wl_surface(), loc, scale, 1.0, Kind::Unspecified
                        )
                        .into_iter()
                        .map(GlazeElement::Surface),
                    );
                    continue;
                }
                let (alpha, dy) = if fade
                    && layer_animates(l.namespace())
                    && mapped_size(l.wl_surface()).is_some()
                {
                    layer_seen
                        .entry(id)
                        .or_insert_with(|| {
                            crate::anim::PopupMotion::new(now, &motion, popup_slide, 0.0)
                        })
                        .sample(now)
                } else {
                    (1.0, 0.0)
                };
                let mut loc = loc;
                loc.y += (dy * scale).round() as i32;
                let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                    l.render_elements(renderer, loc, Scale::from(scale), alpha);
                out.extend(elems.into_iter().map(GlazeElement::Surface));
            }
        }
    };
    layer_elements(
        renderer,
        &[Layer::Overlay, Layer::Top],
        &mut out,
        true,
        &mut state.layer_seen,
        &mut state.popup_frames,
        &mut state.ghosts,
    );
    crate::core_shell::shell_elements(renderer, state, output, &mut out, scale);

    if !state.overview && state.workspace_slide.is_some() && state.output.as_ref() == Some(output) {
        workspace_slide_elements(renderer, state, output, &mut out, scale, off);
        crate::core_shell::wallpaper_element(renderer, state, output, &mut out, scale);
        return out;
    }

    if state.output.as_ref() == Some(output) && !state.locked && !state.overview {
        snap_ui::elements(renderer, state, &mut out, scale, off);
    }
    let overview_progress = overview::progress(state);
    if overview_progress > 0.0 && state.output.as_ref() == Some(output) {
        overview::elements(renderer, state, &mut out, scale, off);
        layer_elements(
            renderer,
            &[Layer::Bottom, Layer::Background],
            &mut out,
            false,
            &mut state.layer_seen,
            &mut state.popup_frames,
            &mut state.ghosts,
        );
        crate::core_shell::wallpaper_element(renderer, state, output, &mut out, scale);
        return out;
    }

    // X11 override-redirect windows (menus, tooltips) above all windows.
    for x in state.x11_override_windows() {
        let Some(surface) = x.wl_surface() else {
            continue;
        };
        let g = x.geometry();
        out.extend(
            render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                renderer,
                &surface,
                phys(
                    (f64::from(g.loc.x) - off.0, f64::from(g.loc.y) - off.1),
                    scale,
                ),
                scale,
                1.0,
                Kind::Unspecified,
            )
            .into_iter()
            .map(GlazeElement::Surface),
        );
    }

    // Closing windows (ghosts) above the live ones.
    let palette = state.palette;
    for ghost in state.ghosts.iter_mut().filter(|g| g.popup_parent.is_none()) {
        let visual = ghost.anim.sample(now);
        ghost_surfaces(&mut out, ghost, visual, scale, off);
        if ghost.insets != Insets::NONE {
            frame_elements(
                renderer,
                &mut out,
                &mut ghost.parts,
                ghost.title_buffer.as_ref(),
                None,
                ghost.rest,
                visual,
                false,
                shadows,
                &palette,
                scale,
                off,
            );
        }
    }

    // Windows, top-most first; the snap preview sits just under the window
    // being dragged.
    let focused = state.wm.focused().map(str::to_owned);
    let wm = &state.wm;
    let preview = state
        .snap_preview
        .as_ref()
        .map(|p| (p.window.clone(), p.sample(now)));
    let preview_parts = &mut state.preview_parts;
    let mut preview_done = preview.is_none();
    let resizing = state.resizing.clone();
    let motion = state.motion;
    for entry in state.windows.iter_mut().rev() {
        let (Some(target), true) = (entry.rest, entry.shown) else {
            continue;
        };
        let geometry = WindowGeometry::new(entry, target, wm, resizing.as_ref(), motion, now);
        let WindowGeometry {
            rest,
            visual,
            insets,
            frame_rect,
            client,
            from,
            to,
            moving,
        } = geometry;
        // Bring the resized client in under the snapshot once the frame is
        // near its destination. Keep the snapshot opaque for late commits.
        let snapshot_alpha =
            if let Some(anim) = entry.anim.filter(|_| moving && entry.morph.is_some()) {
                let ready = rest == target;
                if ready && !motion.low_power {
                    let progress = anim.progress.progress(now);
                    ((0.95 - progress) / 0.3).clamp(0.0, 1.0) as f32
                } else {
                    1.0
                }
            } else {
                0.0
            };
        let prev_title = entry.prev_title.as_ref().and_then(|(b, t0)| {
            let d = motion.duration(crate::anim::durations::FOCUS);
            let t = if d.is_zero() {
                1.0
            } else {
                now.saturating_sub(*t0).as_secs_f64() / d.as_secs_f64()
            };
            (t < 1.0).then(|| (b.clone(), (1.0 - t) as f32))
        });
        if visual.alpha <= 0.0 {
            continue;
        }
        let geo_loc = entry.window.geometry().loc;
        let surface_loc = phys(
            (
                f64::from(client.x - geo_loc.x) - off.0,
                f64::from(client.y - geo_loc.y) - off.1,
            ),
            scale,
        );
        let sx = if from.w > 0.0 { to.w / from.w } else { 1.0 };
        let sy = if from.h > 0.0 { to.h / from.h } else { 1.0 };
        let origin = phys((from.x - off.0, from.y - off.1), scale);
        let offset = phys((to.x - off.0, to.y - off.1), scale) - origin;
        if let Some((old, surfaces)) = entry.morph.as_ref().filter(|_| snapshot_alpha > 0.0) {
            let old_client = insets.client(*old);
            let old_f = RectF::from(if frame_rect.is_some() {
                old_client
            } else {
                *old
            });
            for sfc in surfaces {
                let r = local(
                    map_rect(
                        &old_f,
                        &to,
                        glaze_wm::Rect::new(
                            old_client.x + sfc.offset.x,
                            old_client.y + sfc.offset.y,
                            sfc.size.w,
                            sfc.size.h,
                        ),
                    ),
                    off,
                );
                out.push(GlazeElement::Texture(
                    TextureRenderElement::from_static_texture(
                        sfc.id.clone(),
                        sfc.context.clone(),
                        Point::<f64, Physical>::from((r.x * scale, r.y * scale)),
                        sfc.texture.clone(),
                        sfc.scale,
                        sfc.transform,
                        Some(visual.alpha * snapshot_alpha),
                        Some(sfc.src),
                        Some((r.w.round().max(1.0) as i32, r.h.round().max(1.0) as i32).into()),
                        None,
                        Kind::Unspecified,
                    ),
                ));
            }
        }
        if snapshot_alpha < 1.0 {
            let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = entry
                .window
                .render_elements(renderer, surface_loc, Scale::from(scale), visual.alpha);
            out.extend(elems.into_iter().map(|e| {
                GlazeElement::Window(RelocateRenderElement::from_element(
                    RescaleRenderElement::from_element(e, origin, Scale { x: sx, y: sy }),
                    offset,
                    Relocate::Relative,
                ))
            }));
        }
        if entry.ssd && insets != Insets::NONE {
            let is_focused = entry.id.as_deref() == focused.as_deref();
            let frame = frame_rect.unwrap_or(rest);
            let repaint = |title: &TitleBuffer| {
                (title.state.width != frame.w).then(|| {
                    let mut title_state = title.state.clone();
                    title_state.width = frame.w;
                    TitleBuffer::paint(title_state, &palette, state.title_font.as_ref())
                })
            };
            let title = entry.title_buffer.as_ref();
            let animated_title = title.and_then(repaint);
            let animated_prev = prev_title.as_ref().and_then(|(title, _)| repaint(title));
            let frame_visual = Visual {
                rect: frame_rect.map(RectF::from).unwrap_or(visual.rect),
                ..visual
            };
            frame_elements(
                renderer,
                &mut out,
                &mut entry.parts,
                animated_title.as_ref().or(title),
                prev_title
                    .as_ref()
                    .map(|(b, a)| (animated_prev.as_ref().unwrap_or(b), *a)),
                frame,
                frame_visual,
                is_focused,
                shadows,
                &palette,
                scale,
                off,
            );
        }
        if let Some((pid, (r, alpha))) = &preview {
            if !preview_done && entry.id.as_deref() == Some(pid.as_str()) {
                preview_elements(
                    &mut out,
                    preview_parts,
                    local(*r, off),
                    *alpha,
                    &palette,
                    scale,
                );
                preview_done = true;
            }
        }
    }
    if let (false, Some((_, (r, alpha)))) = (preview_done, &preview) {
        preview_elements(
            &mut out,
            preview_parts,
            local(*r, off),
            *alpha,
            &palette,
            scale,
        );
    }

    layer_elements(
        renderer,
        &[Layer::Bottom, Layer::Background],
        &mut out,
        false,
        &mut state.layer_seen,
        &mut state.popup_frames,
        &mut state.ghosts,
    );
    crate::core_shell::wallpaper_element(renderer, state, output, &mut out, scale);
    let _ = TITLE_H;
    out
}

fn workspace_slide_elements(
    renderer: &mut GlesRenderer,
    state: &mut State,
    output: &Output,
    out: &mut Vec<GlazeElement>,
    scale: f64,
    off: (f64, f64),
) {
    let Some(slide) = &state.workspace_slide else {
        return;
    };
    let area = state.wm.work_area();
    let width = area.w;
    let shift = slide.offset(state.now(), width).round() as i32;
    let direction = slide.direction as i32;
    let palette = state.palette;
    let map = layer_map_for_output(output);
    for (workspace, shift) in [(slide.from, shift), (slide.to, shift - direction * width)] {
        let moved = glaze_wm::Rect::new(area.x + shift, area.y, width, area.h);
        let Some(clip) = area.intersect(&moved) else {
            continue;
        };
        let crop_start = phys(
            (f64::from(clip.x) - off.0, f64::from(clip.y) - off.1),
            scale,
        );
        let crop_end = phys(
            (
                f64::from(clip.right()) - off.0,
                f64::from(clip.bottom()) - off.1,
            ),
            scale,
        );
        let crop = smithay::utils::Rectangle::new(crop_start, (crop_end - crop_start).to_size());
        for entry in state.windows.iter_mut().rev() {
            let Some(w) = entry.id.as_deref().and_then(|id| state.wm.get(id)) else {
                continue;
            };
            if w.minimized || w.workspace != workspace {
                continue;
            }
            let mut rest = if w.fullscreen || w.maximized {
                area
            } else {
                entry.rest.unwrap_or(w.stacking)
            };
            let insets = entry.insets(&state.wm);
            let geo = entry.window.geometry();
            if geo.size.w <= 0 || geo.size.h <= 0 {
                continue;
            }
            rest.x += shift;
            rest.w = geo.size.w + insets.left + insets.right;
            rest.h = geo.size.h + insets.top + insets.bottom;
            let client = insets.client(rest);
            let loc = phys(
                (
                    f64::from(client.x - geo.loc.x) - off.0,
                    f64::from(client.y - geo.loc.y) - off.1,
                ),
                scale,
            );
            let surfaces: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = entry
                .window
                .render_elements(renderer, loc, Scale::from(scale), 1.0);
            out.extend(surfaces.into_iter().filter_map(|e| {
                CropRenderElement::from_element(e, scale, crop).map(GlazeElement::SlideSurface)
            }));
            if insets != Insets::NONE {
                let mut frame = Vec::new();
                frame_elements(
                    renderer,
                    &mut frame,
                    &mut entry.parts,
                    entry.title_buffer.as_ref(),
                    None,
                    rest,
                    Visual {
                        rect: rest.into(),
                        alpha: 1.0,
                    },
                    state.wm.focused() == Some(w.id.as_str()),
                    false,
                    &palette,
                    scale,
                    off,
                );
                out.extend(frame.into_iter().filter_map(|e| {
                    match e {
                        GlazeElement::Memory(e) => CropRenderElement::from_element(e, scale, crop)
                            .map(GlazeElement::SlideTitle),
                        GlazeElement::Solid(e) => CropRenderElement::from_element(e, scale, crop)
                            .map(GlazeElement::SlideSolid),
                        _ => None,
                    }
                }));
            }
        }
        for layer in [Layer::Bottom, Layer::Background] {
            for surface in map.layers_on(layer).rev() {
                let Some(geo) = map.layer_geometry(surface) else {
                    continue;
                };
                let loc = phys((f64::from(geo.loc.x + shift), f64::from(geo.loc.y)), scale);
                let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                    surface.render_elements(renderer, loc, Scale::from(scale), 1.0);
                out.extend(elements.into_iter().filter_map(|e| {
                    CropRenderElement::from_element(e, scale, crop).map(GlazeElement::SlideSurface)
                }));
            }
        }
    }
}

/// Send frame callbacks to everything on screen.
pub fn send_frames(state: &State, output: &Output, time: Duration) {
    for entry in &state.windows {
        if entry.shown {
            entry
                .window
                .send_frame(output, time, Some(Duration::ZERO), |_, _| {
                    Some(output.clone())
                });
        }
    }
    for x in state.x11_override_windows() {
        if let Some(s) = x.wl_surface() {
            send_frames_surface_tree(&s, output, time, Some(Duration::ZERO), |_, _| {
                Some(output.clone())
            });
        }
    }
    if let Some(icon) = state.dnd_icon.as_ref().filter(|s| s.is_alive()) {
        send_frames_surface_tree(icon, output, time, Some(Duration::ZERO), |_, _| {
            Some(output.clone())
        });
    }
    for (o, lock) in &state.lock_surfaces {
        if o == output && lock.alive() {
            send_frames_surface_tree(
                lock.wl_surface(),
                output,
                time,
                Some(Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        }
    }
    let map = layer_map_for_output(output);
    for l in map.layers() {
        l.send_frame(output, time, Some(Duration::ZERO), |_, _| {
            Some(output.clone())
        });
    }
    if let CursorImageStatus::Surface(surface) = &state.cursor_status {
        if surface.is_alive() {
            send_frames_surface_tree(surface, output, time, Some(Duration::ZERO), |_, _| {
                Some(output.clone())
            });
        }
    }
}

/// Wait for a real buffer before starting the animation clock.
fn mapped_size(surface: &WlSurface) -> Option<Size<i32, Logical>> {
    with_states(surface, |states| {
        let data = states.data_map.get::<RendererSurfaceStateUserData>()?;
        let view = data.lock().unwrap().view()?;
        Some(view.dst)
    })
}

/// Whether a layer surface gets the open fade and the close ghost. Not the
/// bar or the desktop (always there), not the transparent full-work-area
/// click catcher (fading it blends the whole screen for nothing: on
/// llvmpipe that turned every Start menu open/close into full-output
/// frames) and not per-window control strips (they must track the window).
pub fn layer_animates(namespace: &str) -> bool {
    ![
        "-panel",
        "-desktop",
        "-click-catcher",
        "-window-controls",
        "-nav-bar",
    ]
    .iter()
    .any(|s| namespace.ends_with(s))
}

/// `GL_RENDERER` of the renderer's context (e.g. "llvmpipe (LLVM 19.1.7)").
pub fn gl_renderer_name(renderer: &mut GlesRenderer) -> String {
    use smithay::backend::renderer::gles::ffi;
    renderer
        .with_context(|gl| {
            // SAFETY: the context is current; GetString returns a static,
            // NUL-terminated string or null.
            let p = unsafe { gl.GetString(ffi::RENDERER) };
            if p.is_null() {
                String::new()
            } else {
                unsafe { std::ffi::CStr::from_ptr(p.cast()) }
                    .to_string_lossy()
                    .into_owned()
            }
        })
        .unwrap_or_default()
}

/// A CPU rasteriser (Mesa llvmpipe / softpipe / swrast).
pub fn is_software_renderer(gl_renderer: &str) -> bool {
    let n = gl_renderer.to_ascii_lowercase();
    ["llvmpipe", "softpipe", "swrast"]
        .iter()
        .any(|s| n.contains(s))
}

/// Low-power rendering: on for software renderers unless
/// `GLAZE_LOW_POWER=0`; `GLAZE_LOW_POWER=1` forces it on.
pub fn low_power_for(gl_renderer: &str) -> bool {
    match std::env::var("GLAZE_LOW_POWER")
        .ok()
        .as_deref()
        .map(str::trim)
    {
        Some("1" | "on" | "true") => true,
        Some("0" | "off" | "false") => false,
        _ => is_software_renderer(gl_renderer),
    }
}

/// Snapshot the textures of a window's surface tree (for its close
/// animation). Must run before the surfaces are destroyed.
pub fn capture_window(renderer: &mut GlesRenderer, window: &Window) -> Vec<GhostSurface> {
    let Some(root) = window.wl_surface() else {
        return Vec::new();
    };
    let geo_loc = window.geometry().loc;
    capture_tree(renderer, &root, geo_loc)
}

/// Snapshot any surface tree (layer surfaces: menus, the start menu), with
/// offsets relative to its origin.
pub fn capture_surface(renderer: &mut GlesRenderer, root: &WlSurface) -> Vec<GhostSurface> {
    capture_tree(renderer, root, Point::from((0, 0)))
}

fn capture_tree(
    renderer: &mut GlesRenderer,
    root: &WlSurface,
    geo_loc: Point<i32, Logical>,
) -> Vec<GhostSurface> {
    let context = renderer.context_id();
    let mut out = Vec::new();
    with_surface_tree_downward(
        root,
        Point::<i32, Logical>::from((0, 0)),
        // The tree walk already holds each surface's state lock: read it
        // through `states`, never `with_renderer_surface_state` (that locks
        // again and deadlocks the compositor).
        |_surface, states, loc| {
            let mut loc = *loc;
            let view = states
                .data_map
                .get::<RendererSurfaceStateUserData>()
                .and_then(|d| d.lock().unwrap().view());
            match view.map(Some) {
                Some(Some(view)) => {
                    loc += view.offset;
                    TraversalAction::DoChildren(loc)
                }
                _ => TraversalAction::SkipChildren,
            }
        },
        |_surface, states, loc| {
            let captured = states
                .data_map
                .get::<RendererSurfaceStateUserData>()
                .and_then(|d| {
                    let s = d.lock().unwrap();
                    let view = s.view()?;
                    let texture = s.texture::<GlesTexture>(context.clone())?.clone();
                    Some((texture, view, s.buffer_scale(), s.buffer_transform()))
                });
            if let Some((texture, view, buffer_scale, transform)) = captured {
                out.push(GhostSurface {
                    id: Id::new(),
                    texture,
                    context: context.clone(),
                    offset: *loc + view.offset - geo_loc,
                    size: view.dst,
                    src: view.src,
                    scale: buffer_scale,
                    transform,
                });
            }
        },
        |_, _, _| true,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::{MotionConfig, WindowAnim};
    use glaze_wm::Rect;

    #[test]
    fn restore_and_snap_do_not_rebound_before_commit() {
        let normal = Rect::new(137, 28, 960, 680);
        for (from, to) in [
            (Rect::new(0, 0, 1234, 737), normal),
            (normal, Rect::new(0, 0, 617, 737)),
        ] {
            let anim =
                WindowAnim::moving(from.into(), to, Duration::ZERO, &MotionConfig::default());
            let mut width = f64::from(from.w);
            for ms in 0..=500 {
                let now = Duration::from_millis(ms);
                let running = (!anim.is_done(now)).then_some(anim);
                let pending = ms < 400;
                let rest = if pending { from } else { to };
                let rect = resize_visual(running, now, to, rest, pending).rect;
                assert!(rect.w <= width && rect.w >= f64::from(to.w));
                width = rect.w;
                if running.is_none() {
                    assert_eq!(rect, RectF::from(to));
                }
            }
            // Respect a client-imposed size limit after acknowledgement.
            assert_eq!(
                resize_visual(None, Duration::ZERO, to, from, false).rect,
                RectF::from(from)
            );
        }
    }
}
