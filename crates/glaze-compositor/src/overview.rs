//! Workspace overview shared by the renderer and input hit testing.

use glaze_common::model::WindowInfo;
use glaze_wm::Rect;
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::Rectangle;

use super::*;
use crate::anim::{durations, Easing, Tween};

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Hit {
    Workspace(u32),
    AddDesktop,
    RemoveDesktop(u32),
    Window(String),
    Close(String),
    Background,
}

struct Layout {
    area: Rect,
    strip: Vec<Rect>,
    add: Option<Rect>,
    cards: Vec<(WindowInfo, Rect)>,
}

const TITLE: i32 = 27;

struct Label {
    text: String,
    width: i32,
    color: Rgba,
    buffer: MemoryRenderBuffer,
}

/// Reuse uploaded labels during gestures. Bound the cache across output
/// resizes, changing desktop counts and theme switches.
#[derive(Default)]
pub(crate) struct Labels(std::cell::RefCell<Vec<Label>>);

impl Labels {
    fn buffer(
        &self,
        text: &str,
        width: i32,
        color: Rgba,
        font: Option<&ab_glyph::FontVec>,
    ) -> Option<MemoryRenderBuffer> {
        let mut labels = self.0.borrow_mut();
        if let Some(label) = labels
            .iter()
            .find(|l| l.text == text && l.width == width && l.color == color)
        {
            return Some(label.buffer.clone());
        }
        let mut canvas = crate::frame::Canvas::new(width, TITLE);
        if text == "×" {
            let x = f64::from(width) / 2.;
            canvas.line((x - 4., 9.), (x + 4., 17.), 1.6, color);
            canvas.line((x + 4., 9.), (x - 4., 17.), 1.6, color);
        } else {
            crate::frame::draw_text_px(
                &mut canvas,
                font?,
                text,
                7.,
                18.,
                (width - 14) as f32,
                13.,
                color,
            );
        }
        let buffer = MemoryRenderBuffer::from_slice(
            &canvas.data,
            Fourcc::Argb8888,
            (width, TITLE),
            1,
            Transform::Normal,
            None,
        );
        if labels.len() >= 24 {
            labels.remove(0);
        }
        labels.push(Label {
            text: text.to_owned(),
            width,
            color,
            buffer: buffer.clone(),
        });
        Some(buffer)
    }
}

pub(crate) fn progress(state: &State) -> f64 {
    if let Some((_, p)) = state.overview_drag {
        return p;
    }
    let target = if state.overview { 1.0 } else { 0.0 };
    state.overview_anim.map_or(target, |a| a.value(state.now()))
}

fn strip_rect(mut rect: Rect, progress: f64) -> Rect {
    rect.y -= ((1.0 - progress) * f64::from(rect.h + 12)).round() as i32;
    rect
}

fn fit_window(source: Rect, target: Rect, progress: f64) -> Rect {
    let zoom = (f64::from(target.w) / f64::from(source.w.max(1)))
        .min(f64::from(target.h) / f64::from(source.h.max(1)))
        .min(1.0);
    let w = f64::from(source.w) * zoom;
    let h = f64::from(source.h) * zoom;
    let destination = RectF {
        x: f64::from(target.x) + (f64::from(target.w) - w) / 2.0,
        y: f64::from(target.y) + (f64::from(target.h) - h) / 2.0,
        w,
        h,
    };
    let r = RectF::lerp(source.into(), destination, progress);
    Rect::new(
        r.x.round() as i32,
        r.y.round() as i32,
        (r.w.round() as i32).max(1),
        (r.h.round() as i32).max(1),
    )
}

fn card_rect(state: &State, id: &str, target: Rect, progress: f64) -> Rect {
    // Clipping the source to the work area would resize partially offscreen
    // windows on the first frame.
    let source = state
        .entry_for_id(id)
        .and_then(|i| state.windows[i].rest)
        .unwrap_or(target);
    fit_window(source, target, progress)
}

fn desktop_strip(area: Rect, count: u32) -> (Vec<Rect>, Option<Rect>) {
    let can_add = count < crate::wm::MAX_DESKTOPS;
    let count = count.max(1) as i32;
    let gap = (area.w / (count + 2) / 6).clamp(2, 12);
    let h = (area.h / 6).clamp(1, 102);
    let button = (area.w / 10).clamp(24, 44).min(h);
    let extra = if can_add { button + gap } else { 0 };
    let cell = ((area.w - gap * (count + 1) - extra) / count).clamp(1, 146);
    let x = area.x + (area.w - (cell + gap) * count + gap - extra) / 2;
    let y = area.y + 12;
    let strip = (0..count)
        .map(|i| Rect::new(x + i * (cell + gap), y, cell, h))
        .collect();
    // Give the add button the same vertical travel as the thumbnails.
    let add = can_add.then(|| Rect::new(x + count * (cell + gap), y, button, h));
    (strip, add)
}

fn add_rect(slot: Rect, progress: f64) -> Rect {
    let r = strip_rect(slot, progress);
    Rect::new(r.x, r.y + (r.h - r.w) / 2, r.w, r.w)
}

fn remove_rect(r: Rect) -> Rect {
    let size = 26.min(r.w - 4).min(r.h / 2).max(1);
    Rect::new(r.right() - size - 2, r.y + 2, size, size)
}

impl Layout {
    fn new(state: &State, workspace: u32) -> Self {
        let area = state.wm.work_area();
        let gap = 12;
        let (strip, add) = desktop_strip(area, state.wm.workspace_count());
        let strip_h = strip[0].h;
        let mut windows: Vec<_> = state
            .wm
            .window_infos()
            .into_iter()
            .rev()
            .filter(|w| w.workspace == Some(workspace))
            .collect();
        // Activating a preview raises the window. Its slot must stay fixed
        // during the return animation even when stacking order changes.
        windows.sort_by(|a, b| a.id.cmp(&b.id));
        let n = windows.len().max(1) as i32;
        let top = area.y + strip_h + gap * 3;
        let space = (area.bottom() - top - gap).max(1);
        let cols = (f64::from(n).sqrt() * 1.24).ceil() as i32;
        let cols = cols.clamp(1, n);
        let rows = (n + cols - 1) / cols;
        let w = ((area.w - gap * (cols + 1)) / cols).clamp(1, 640);
        let h = ((space - gap * (rows - 1)) / rows).clamp(1, 390);
        let dy = (space - (h + gap) * rows + gap).max(0) / 2;
        let mut cards: Vec<_> = windows
            .into_iter()
            .enumerate()
            .map(|(i, window)| {
                let i = i as i32;
                let row = i / cols;
                let in_row = (n - row * cols).min(cols);
                let start = area.x + (area.w - (w + gap) * in_row + gap) / 2;
                (
                    window,
                    Rect::new(
                        start + (i % cols) * (w + gap),
                        top + dy + row * (h + gap),
                        w,
                        h,
                    ),
                )
            })
            .collect();
        cards.sort_by_key(|(w, _)| std::cmp::Reverse(state.entry_for_id(&w.id)));
        Self {
            area,
            strip,
            add,
            cards,
        }
    }
}

fn close_rect(rect: Rect) -> Rect {
    Rect::new(rect.right() - 26, rect.y, 26, 26)
}

fn dragging(state: &State) -> Option<&Hit> {
    let (target, start) = state.overview_press.as_ref()?;
    let d = state.pointer_location - *start;
    (d.x.hypot(d.y) >= 6.0).then_some(target)
}

pub(crate) fn hit(state: &State) -> Hit {
    let layout = Layout::new(state, state.wm.active_workspace());
    let p = state.pointer_location;
    let inside = |r: &Rect| r.contains_point(p.x.floor() as i32, p.y.floor() as i32);
    let progress = progress(state);
    if layout.add.is_some_and(|r| inside(&add_rect(r, progress))) {
        return Hit::AddDesktop;
    }
    for (i, r) in layout.strip.iter().enumerate() {
        let rect = strip_rect(*r, progress);
        if inside(&rect) {
            if layout.strip.len() > 1 && dragging(state).is_none() && inside(&remove_rect(rect)) {
                return Hit::RemoveDesktop(i as u32);
            }
            return Hit::Workspace(i as u32);
        }
    }
    for (w, target) in layout.cards {
        let r = card_rect(state, &w.id, target, progress);
        if inside(&r) {
            return if progress >= 1.0 && inside(&close_rect(r)) {
                Hit::Close(w.id)
            } else {
                Hit::Window(w.id)
            };
        }
    }
    Hit::Background
}

pub(crate) fn swipe(state: &mut State, dy: f64) {
    if state.locked || state.motion.reduced || state.workspace_slide.is_some() {
        return;
    }
    let original = match state.overview_drag {
        Some((original, _)) => original,
        None => {
            let original = state.overview;
            if original != (dy > 0.0) || !set_open(state, true) {
                return;
            }
            original
        }
    };
    state.overview_anim = None;
    let distance = (f64::from(state.wm.work_area().h) * 0.35).max(1.0);
    state.overview_drag = Some((
        original,
        (f64::from(original) - dy / distance).clamp(0.0, 1.0),
    ));
    state.needs_redraw = true;
}

pub(crate) fn set_open(state: &mut State, open: bool) -> bool {
    if state.locked || (open && !state.overview && state.pointer.is_grabbed()) {
        return false;
    }
    state.snap_panel = None;
    if open != state.overview || state.overview_drag.is_some() {
        if open && !state.overview {
            // Dismiss the shell's ungrabbed Start/Search popover before
            // the first overview frame. GTK releases its click catcher.
            for output in &state.outputs {
                let map = layer_map_for_output(output);
                for layer in map.layers().filter(|l| l.namespace() == "glaze-panel") {
                    for (kind, _) in
                        smithay::desktop::PopupManager::popups_for_surface(layer.wl_surface())
                    {
                        if let smithay::desktop::PopupKind::Xdg(popup) = kind {
                            popup.send_popup_done();
                        }
                    }
                }
            }
        }
        let from = progress(state);
        state.overview_drag = None;
        state.overview = open;
        state.lone_super = None;
        state.overview_press = None;
        let (to, duration, easing) = if open {
            (1.0, durations::OVERVIEW, Easing::OutCubic)
        } else {
            (0.0, durations::OPEN, Easing::OutCubic)
        };
        let duration = state.motion.duration(duration);
        state.overview_anim =
            (!duration.is_zero()).then(|| Tween::new(from, to, state.now(), duration, easing));
        state.needs_redraw = true;
    }
    true
}

pub(crate) fn close(state: &mut State) {
    if state.locked {
        state.overview_drag = None;
        state.overview = false;
        state.overview_anim = None;
        state.overview_press = None;
        state.needs_redraw = true;
    } else {
        set_open(state, false);
    }
}

pub(crate) fn click(state: &mut State, pressed: bool) {
    state.needs_redraw = true;
    if pressed {
        state.overview_press = Some((hit(state), state.pointer_location));
        return;
    }
    let target = hit(state);
    let dragged = dragging(state).is_some();
    let Some((source, _)) = state.overview_press.take() else {
        return;
    };
    if dragged {
        if let Hit::Workspace(to) = target {
            let changed = match source {
                Hit::Window(id) => state.wm.move_to_workspace(&id, to),
                Hit::Workspace(from) => state.wm.reorder_desktop(from, to),
                _ => false,
            };
            if changed {
                state.apply_layout(false);
            }
        }
        return;
    }
    if source != target {
        return;
    }
    match target {
        Hit::AddDesktop => {
            if let Some(index) = state.wm.add_desktop() {
                state.apply_layout(false);
                crate::workspace_slide::select(state, index);
            }
        }
        Hit::RemoveDesktop(index) => {
            if state.wm.remove_desktop(index) {
                state.apply_layout(false);
            }
        }
        Hit::Close(id) => {
            state.close_window(&id);
        }
        Hit::Workspace(index) => crate::workspace_slide::select(state, index),
        Hit::Window(id) => {
            close(state);
            state.activate_window(&id);
        }
        Hit::Background => close(state),
    }
}

pub(crate) fn elements(
    renderer: &mut GlesRenderer,
    state: &State,
    out: &mut Vec<GlazeElement>,
    scale: f64,
    off: (f64, f64),
) {
    let layout = Layout::new(state, state.wm.active_workspace());
    let palette = state.palette;
    let progress = progress(state);
    let opacity = progress as f32;
    let point = state.pointer_location;
    let hovered = |r: Rect| r.contains_point(point.x.floor() as i32, point.y.floor() as i32);
    let paint = |out: &mut Vec<_>, rect: Rect, color: Rgba, alpha: f32| {
        if let Some(element) = solid(
            &mut SolidColorBuffer::default(),
            local(rect.into(), off),
            color,
            alpha * opacity,
            scale,
        ) {
            out.push(element);
        }
    };
    let inset = |r: Rect, pad: i32| {
        Rect::new(
            r.x + pad,
            r.y + pad,
            (r.w - 2 * pad).max(0),
            (r.h - 2 * pad).max(0),
        )
    };
    let label = |renderer: &mut GlesRenderer, out: &mut Vec<_>, text: &str, r: Rect| {
        if r.w < 12 || r.h < 17 {
            return;
        }
        let Some(buffer) =
            state
                .overview_labels
                .buffer(text, r.w, palette.text, state.title_font.as_ref())
        else {
            return;
        };
        if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            phys((f64::from(r.x) - off.0, f64::from(r.y) - off.1), scale).to_f64(),
            &buffer,
            Some(opacity),
            None,
            None,
            Kind::Unspecified,
        ) {
            out.push(GlazeElement::Memory(e));
        }
    };
    // Draw the dragged preview above the strip so the drop target stays visible.
    let drag = dragging(state);
    if let Some(source) = drag {
        let preview = Rect::new(point.x as i32 - 74, point.y as i32 - 45, 148, 90);
        match source {
            Hit::Window(id) => {
                thumbnail(
                    renderer,
                    out,
                    state,
                    id,
                    inset(preview, 3),
                    scale,
                    off,
                    opacity,
                );
                paint(out, preview, palette.title_bg, 0.92);
            }
            Hit::Workspace(ws) => {
                label(renderer, out, &format!("Desktop {}", ws + 1), preview);
                paint(
                    out,
                    Rect::new(preview.x, preview.y, preview.w, TITLE),
                    palette.title_bg,
                    1.0,
                );
            }
            _ => {}
        }
    }
    // Keep the strip anchored. Move its selection marker and both pages
    // from the same sample of the live gesture or release animation.
    let slide = state.workspace_slide.as_ref();
    let width = layout.area.w.max(1);
    let offset = slide.map_or(0, |s| s.offset(state.now(), width).round() as i32);
    let fraction = f64::from(offset.abs()) / f64::from(width);
    let mut selected_ws = state.wm.active_workspace();
    if let Some(s) = slide {
        if fraction >= 0.5 {
            selected_ws = s.to;
        }
        if let (Some(from), Some(to)) = (
            layout.strip.get(s.from as usize),
            layout.strip.get(s.to as usize),
        ) {
            let marker = strip_rect(*from, progress);
            let x = marker.x + (f64::from(to.x - from.x) * fraction).round() as i32;
            paint(
                out,
                Rect::new(x, marker.bottom() + 3, marker.w, 3),
                palette.accent,
                1.0,
            );
        }
    }
    if let Some(slot) = layout.add {
        let r = add_rect(slot, progress);
        let hot = hovered(r) && slide.is_none() && drag.is_none();
        let color = if hot { palette.accent } else { palette.text };
        let x = r.x + r.w / 2;
        let y = r.y + r.h / 2;
        let arm = (r.w / 4).min(9);
        paint(out, Rect::new(x - arm, y - 1, arm * 2, 2), color, 1.0);
        paint(out, Rect::new(x - 1, y - arm, 2, arm * 2), color, 1.0);
        paint(out, inset(r, 1), palette.title_bg, 1.0);
        paint(
            out,
            r,
            if hot { palette.accent } else { palette.stroke },
            1.0,
        );
    }
    for (i, rect) in layout.strip.iter().copied().enumerate() {
        let rect = strip_rect(rect, progress);
        let ws = i as u32;
        let selected = ws == selected_ws;
        if drag.is_some() && hovered(rect) {
            paint(
                out,
                Rect::new(rect.x, rect.bottom() + 3, rect.w, 3),
                palette.accent,
                1.0,
            );
        }
        let mut title = rect;
        if layout.strip.len() > 1 && drag.is_none() {
            let button = remove_rect(rect);
            if hovered(button) && slide.is_none() {
                paint(out, inset(button, 2), palette.accent, 0.28);
            }
            label(renderer, out, "×", button);
            title.w = button.x - rect.x;
            if title.w < 24 {
                title = Rect::new(rect.x, button.bottom(), rect.w, TITLE);
            }
        }
        let name = if title.w >= 86 {
            format!("Desktop {}", i + 1)
        } else {
            (i + 1).to_string()
        };
        label(renderer, out, &name, title);
        if let Some(recent) = state
            .wm
            .windows()
            .iter()
            .rev()
            .find(|w| w.workspace == ws && !w.minimized)
        {
            thumbnail(
                renderer,
                out,
                state,
                &recent.id,
                Rect::new(
                    rect.x + 6,
                    title.y + TITLE,
                    (rect.w - 12).max(0),
                    (rect.bottom() - title.y - TITLE - 6).max(0),
                ),
                scale,
                off,
                opacity,
            );
        }
        paint(
            out,
            inset(rect, if selected { 2 } else { 1 }),
            palette.title_bg,
            1.0,
        );
        paint(
            out,
            rect,
            if selected || hovered(rect) {
                palette.accent
            } else {
                palette.stroke
            },
            1.0,
        );
    }
    let incoming = slide.map(|s| {
        (
            Layout::new(state, s.to),
            offset - s.direction as i32 * width,
        )
    });
    let pages =
        std::iter::once((&layout, offset)).chain(incoming.as_ref().map(|(page, x)| (page, *x)));
    for (page, shift) in pages {
        for (window, target) in &page.cards {
            let mut rect = card_rect(state, &window.id, *target, progress);
            rect.x += shift;
            if rect.intersect(&layout.area).is_none() {
                continue;
            }
            let Some(i) = state.entry_for_id(&window.id) else {
                continue;
            };
            let entry = &state.windows[i];
            let Some(rest) = entry.rest else { continue };
            let insets = entry.insets(&state.wm);
            let client = insets.client(rest);
            let geo = entry.window.geometry();
            let origin = phys(
                (f64::from(rest.x) - off.0, f64::from(rest.y) - off.1),
                scale,
            );
            let loc = phys(
                (
                    f64::from(client.x - geo.loc.x) - off.0,
                    f64::from(client.y - geo.loc.y) - off.1,
                ),
                scale,
            );
            let delta = phys(
                (f64::from(rect.x) - off.0, f64::from(rect.y) - off.1),
                scale,
            ) - origin;
            let zoom = f64::from(rect.w) / f64::from(rest.w.max(1));
            let alpha = if matches!(drag,Some(Hit::Window(id)) if id==&window.id) {
                0.35
            } else if window.minimized {
                opacity
            } else {
                1.0
            };
            if drag.is_none() && slide.is_none() && hovered(rect) && progress >= 1.0 {
                let button = close_rect(rect);
                label(renderer, out, "×", button);
                paint(
                    out,
                    button,
                    if hovered(button) {
                        palette.accent
                    } else {
                        palette.title_bg
                    },
                    1.0,
                );
            }
            // Render the actual window tree (including client shadows) once.
            // The frame and the client travel together at the same scale.
            let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = entry
                .window
                .render_elements(renderer, loc, Scale::from(scale), alpha);
            out.extend(elements.into_iter().map(|element| {
                GlazeElement::Window(RelocateRenderElement::from_element(
                    RescaleRenderElement::from_element(element, origin, zoom),
                    delta,
                    Relocate::Relative,
                ))
            }));
            if insets != Insets::NONE {
                frame_elements(
                    renderer,
                    out,
                    &mut FrameParts::default(),
                    entry.title_buffer.as_ref(),
                    None,
                    rest,
                    Visual {
                        rect: rect.into(),
                        alpha,
                    },
                    state.wm.focused() == Some(&window.id),
                    !state.motion.low_power,
                    &palette,
                    scale,
                    off,
                );
            }
            if slide.is_none() && hovered(rect) && progress >= 1.0 {
                paint(out, inset(rect, -2), palette.accent, 1.0);
            }
        }
        if page.cards.is_empty() {
            let empty = Rect::new(
                shift + layout.area.x + (layout.area.w - 134) / 2,
                layout.area.y + layout.area.h / 2,
                134,
                TITLE,
            );
            label(renderer, out, "No open windows", empty);
        }
    }
    // Keep the desktop visible behind the moving windows.
    paint(
        out,
        layout.area,
        palette.desktop.mix(palette.title_bg, 0.82),
        0.36,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn thumbnail(
    renderer: &mut GlesRenderer,
    out: &mut Vec<GlazeElement>,
    state: &State,
    id: &str,
    area: Rect,
    scale: f64,
    off: (f64, f64),
    opacity: f32,
) {
    let Some(entry) = state.entry_for_id(id).map(|i| &state.windows[i]) else {
        return;
    };
    let geo = entry.window.geometry();
    if area.w <= 0 || area.h <= 0 || geo.size.w <= 0 || geo.size.h <= 0 {
        return;
    }
    let Some(surface) = entry.wl_surface() else {
        return;
    };
    let zoom =
        (f64::from(area.w) / f64::from(geo.size.w)).min(f64::from(area.h) / f64::from(geo.size.h));
    let dst_x = f64::from(area.x) + (f64::from(area.w) - f64::from(geo.size.w) * zoom) / 2.0;
    let dst_y = f64::from(area.y) + (f64::from(area.h) - f64::from(geo.size.h) * zoom) / 2.0;
    let origin = phys((f64::from(geo.loc.x), f64::from(geo.loc.y)), scale);
    let loc = phys((dst_x - off.0, dst_y - off.1), scale);
    let start = phys(
        (f64::from(area.x) - off.0, f64::from(area.y) - off.1),
        scale,
    );
    let end = phys(
        (
            f64::from(area.right()) - off.0,
            f64::from(area.bottom()) - off.1,
        ),
        scale,
    );
    let crop = Rectangle::new(start, (end - start).to_size());
    for element in render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
        renderer,
        &surface,
        Point::<i32, Physical>::from((0, 0)),
        scale,
        opacity,
        Kind::Unspecified,
    ) {
        let scaled = RescaleRenderElement::from_element(element, origin, zoom);
        let placed = RelocateRenderElement::from_element(scaled, loc - origin, Relocate::Relative);
        if let Some(clipped) = CropRenderElement::from_element(placed, scale, crop) {
            out.push(GlazeElement::OverviewPreview(clipped));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_controls_fit_and_follow_strip_motion() {
        for width in [320, 480, 1024, 1920] {
            let area = Rect::new(40, 20, width, 600);
            for count in 1..=crate::wm::MAX_DESKTOPS {
                let (strip, add) = desktop_strip(area, count);
                assert_eq!(strip.len(), count as usize);
                assert_eq!(add.is_some(), count < crate::wm::MAX_DESKTOPS);
                for rect in &strip {
                    assert!(area.contains(rect));
                    assert!(rect.contains(&remove_rect(*rect)));
                }
                if let Some(slot) = add {
                    let button = add_rect(slot, 1.);
                    assert!(area.contains(&button));
                    assert!(strip.last().unwrap().right() < button.x);
                    assert!(add_rect(slot, 0.).bottom() <= area.y);
                }
            }
        }
    }

    #[test]
    fn flyout_starts_at_unclipped_window_and_preserves_aspect() {
        let window = Rect::new(-60, 34, 800, 400);
        let slot = Rect::new(100, 200, 400, 300);
        assert_eq!(fit_window(window, slot, 0.0), window);
        assert_eq!(fit_window(window, slot, 0.5), Rect::new(20, 142, 600, 300));
        assert_eq!(fit_window(window, slot, 1.0), Rect::new(100, 250, 400, 200));
    }
}
