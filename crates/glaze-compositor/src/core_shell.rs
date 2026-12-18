//! Glaze Core: the shell drawn by the compositor (`GLAZE_PROFILE=core`).
//!
//! `glaze-core-shell` lays out and rasterises the taskbar, Start menu,
//! right-click menu and wallpaper as cached CPU layers. This module uploads a
//! layer only when its serial changes (one `MemoryRenderBuffer` per layer,
//! so damage tracking sees stable ids), animates the Start group (fade plus
//! an 8 px rise over the popup duration), routes pointer and key input to
//! the shell before clients, and runs the shell's actions.

use std::collections::HashMap;
use std::time::Duration;

use glaze_core_shell::{Action, CoreShell, Group};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::{
    MemoryRenderBuffer, MemoryRenderBufferRenderElement,
};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::output::Output;
use smithay::utils::{Logical, Physical, Point, Transform};
use tracing::info;

use crate::render::GlazeElement;
use crate::state::State;

pub struct Core {
    pub shell: CoreShell,
    bufs: HashMap<u64, (u64, MemoryRenderBuffer)>,
    wallpaper: Option<std::path::PathBuf>,
    wall_key: Option<u64>,
    start_since: Duration,
    start_was_open: bool,
    swallow_release: Option<u32>,
}

/// True when this session runs the Core profile.
pub fn enabled() -> bool {
    std::env::var("GLAZE_PROFILE").is_ok_and(|p| p == "core")
}

pub fn init(state: &mut State) {
    if !enabled() {
        return;
    }
    info!("Glaze Core: compositor-drawn shell");
    state.core = Some(Core {
        shell: CoreShell::load(),
        bufs: HashMap::new(),
        wallpaper:
            glaze_common::config::GlazeConfig::load_from(&glaze_common::paths::config_file())
                .ok()
                .and_then(|c| c.desktop.wallpaper),
        wall_key: None,
        start_since: Duration::ZERO,
        start_was_open: false,
        swallow_release: None,
    });
    state.update_work_area();
}

/// Once a second, from the compositor's housekeeping timer.
pub fn tick(state: &mut State) {
    if let Some(c) = state.core.as_mut() {
        if c.shell.tick() {
            state.needs_redraw = true;
        }
    }
}

fn start_duration(state: &State) -> Duration {
    state.motion.duration(crate::anim::durations::POPUP)
}

/// Start is still sliding in.
pub fn animating(state: &State) -> bool {
    state.core.as_ref().is_some_and(|c| {
        c.shell.start_open() && state.now().saturating_sub(c.start_since) < start_duration(state)
    })
}

fn local(state: &State, pos: Point<f64, Logical>) -> Option<(f64, f64)> {
    let out = state.output.as_ref()?;
    let geo = state.space.output_geometry(out)?;
    Some((pos.x - f64::from(geo.loc.x), pos.y - f64::from(geo.loc.y)))
}

/// The pointer is over the taskbar, Start or a shell menu.
pub fn covers(state: &State, pos: Point<f64, Logical>) -> bool {
    match (state.core.as_ref(), local(state, pos)) {
        (Some(c), Some((x, y))) => c.shell.covers(x, y),
        _ => false,
    }
}

pub fn motion(state: &mut State, pos: Point<f64, Logical>) {
    let Some(p) = local(state, pos) else { return };
    if let Some(c) = state.core.as_mut() {
        if c.shell.pointer_motion(p.0, p.1) {
            state.needs_redraw = true;
        }
    }
}

/// A pointer button; true when the shell took it.
pub fn button(state: &mut State, button: u32, pressed: bool) -> bool {
    let Some(p) = local(state, state.pointer_location) else {
        return false;
    };
    let Some(c) = state.core.as_mut() else {
        return false;
    };
    if !pressed {
        return c.swallow_release.take() == Some(button);
    }
    let out = c.shell.pointer_press(p.0, p.1, button == 0x111);
    if !out.consumed {
        return false;
    }
    c.swallow_release = Some(button);
    state.needs_redraw = true;
    for a in out.actions {
        run(state, a);
    }
    true
}

/// Vertical scroll in logical px; true when the shell took it.
pub fn axis(state: &mut State, dy: f64) -> bool {
    let Some(p) = local(state, state.pointer_location) else {
        return false;
    };
    let Some(c) = state.core.as_mut() else {
        return false;
    };
    let took = c.shell.scroll(p.0, p.1, dy);
    if took {
        state.needs_redraw = true;
    }
    took
}

/// Lone Super. False when Core is off (the GTK shell handles it then).
pub fn toggle_start(state: &mut State) -> bool {
    let Some(c) = state.core.as_mut() else {
        return false;
    };
    c.shell.toggle_start();
    state.needs_redraw = true;
    true
}

/// Escape: close Start or a menu. True when one was open.
pub fn escape(state: &mut State) -> bool {
    let Some(c) = state.core.as_mut() else {
        return false;
    };
    let was = c.shell.dismiss();
    state.needs_redraw |= was;
    was
}

fn run(state: &mut State, action: Action) {
    info!(?action, "core shell");
    match action {
        Action::Launch(cmd) => state.spawn(&cmd),
        Action::Activate(id) => {
            state.activate_window(&id);
        }
        Action::Minimize(id) => {
            state.minimize_window(&id);
        }
        Action::ShowDesktop => {
            let ids: Vec<String> = state
                .wm
                .window_infos()
                .into_iter()
                .filter(|w| !w.minimized)
                .map(|w| w.id)
                .collect();
            for id in ids {
                state.minimize_window(&id);
            }
        }
        Action::TaskView => {
            crate::render::overview::set_open(state, true);
        }
        Action::Settings => state.spawn("glaze-settings"),
        Action::Logout => state.request_exit_animated(),
        Action::Reboot => state.spawn("systemctl reboot"),
        Action::PowerOff => state.spawn("systemctl poweroff"),
    }
}

fn element(
    renderer: &mut GlesRenderer,
    bufs: &mut HashMap<u64, (u64, MemoryRenderBuffer)>,
    layer: &glaze_core_shell::Layer,
    dy: f64,
    alpha: f32,
    scale: f64,
) -> Option<GlazeElement> {
    if bufs.get(&layer.key).is_none_or(|e| e.0 != layer.serial) {
        let pm = &layer.pixmap;
        let buf = MemoryRenderBuffer::from_slice(
            pm.data(),
            Fourcc::Abgr8888,
            (pm.width() as i32, pm.height() as i32),
            1,
            Transform::Normal,
            None,
        );
        bufs.insert(layer.key, (layer.serial, buf));
    }
    let entry = bufs.get(&layer.key)?;
    let loc = Point::<f64, Physical>::from((
        f64::from(layer.rect.x) * scale,
        (f64::from(layer.rect.y) + dy) * scale,
    ));
    let size = (
        (f64::from(layer.rect.w) * scale).round() as i32,
        (f64::from(layer.rect.h) * scale).round() as i32,
    );
    MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        loc,
        &entry.1,
        (alpha < 1.0).then_some(alpha),
        None,
        Some(size.into()),
        Kind::Unspecified,
    )
    .ok()
    .map(GlazeElement::Memory)
}

/// Taskbar, Start and menus for `output`, top-most first.
pub fn shell_elements(
    renderer: &mut GlesRenderer,
    state: &mut State,
    output: &Output,
    out: &mut Vec<GlazeElement>,
    scale: f64,
) {
    if state.output.as_ref() != Some(output) || state.core.is_none() {
        return;
    }
    let size = state.space.output_geometry(output).unwrap_or_default().size;
    let windows = state.wm.window_infos();
    let now = state.now();
    let dur = start_duration(state);
    let c = state.core.as_mut().unwrap();
    c.shell.set_size(size.w, size.h);
    c.shell.set_windows(windows);
    if c.shell.start_open() && !c.start_was_open {
        c.start_since = now;
    }
    c.start_was_open = c.shell.start_open();
    let t = if dur.is_zero() {
        1.0
    } else {
        (now.saturating_sub(c.start_since).as_secs_f64() / dur.as_secs_f64()).min(1.0)
    };
    let t = crate::anim::Easing::OutCubic.apply(t);
    let Core {
        shell,
        bufs,
        wall_key,
        ..
    } = c;
    let layers = shell.layers();
    let mut live: Vec<u64> = Vec::with_capacity(layers.len() + 1);
    for layer in layers.iter().rev() {
        live.push(layer.key);
        let (dy, alpha) = if layer.group == Group::Start {
            (glaze_core_shell::START_SLIDE * (1.0 - t), t as f32)
        } else {
            (0.0, 1.0)
        };
        if let Some(e) = element(renderer, bufs, layer, dy, alpha, scale) {
            out.push(e);
        }
    }
    live.extend(*wall_key);
    bufs.retain(|k, _| live.contains(k));
}

/// The wallpaper, bottom-most.
pub fn wallpaper_element(
    renderer: &mut GlesRenderer,
    state: &mut State,
    output: &Output,
    out: &mut Vec<GlazeElement>,
    scale: f64,
) {
    if state.output.as_ref() != Some(output) {
        return;
    }
    let Some(c) = state.core.as_mut() else { return };
    let Core {
        shell,
        bufs,
        wallpaper,
        wall_key,
        ..
    } = c;
    if let Some(layer) = shell.wallpaper(wallpaper.as_deref()) {
        *wall_key = Some(layer.key);
        if let Some(e) = element(renderer, bufs, layer, 0.0, 1.0, scale) {
            out.push(e);
        }
    }
}
