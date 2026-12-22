//! Glaze Core: the shell drawn by the compositor (`GLAZE_PROFILE=core`).
//!
//! `glaze-core-shell` lays out and rasterises the taskbar, flyouts, Start menu,
//! right-click menus and wallpaper as cached CPU layers. This module uploads
//! changed layers, composites each popup for a shared fade and slide, and keeps
//! its last image through dismissal. Input goes only to the live shell layout.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::Duration;

use glaze_core_shell::status::{self, Control};
use glaze_core_shell::{Action, CoreShell, Group, Layer, Outcome, PointerButton, Rect};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::{
    MemoryRenderBuffer, MemoryRenderBufferRenderElement,
};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::output::Output;
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Transform};
use tracing::{info, warn};

use crate::anim::{durations, Easing, Intensity, MotionConfig, Tween};
use crate::render::GlazeElement;
use crate::state::State;

pub struct Core {
    pub shell: CoreShell,
    bufs: HashMap<u64, (u64, MemoryRenderBuffer)>,
    wallpaper: Option<std::path::PathBuf>,
    wall_key: Option<u64>,
    popups: Vec<Popup>,
    desktop: glaze_common::model::ShowDesktop,
    pressed_buttons: HashSet<u32>,
    row_button: Option<u32>,
    /// To the thread that reads and changes volume, network and the like.
    controls: Option<mpsc::Sender<Control>>,
}

impl Core {
    fn new(shell: CoreShell, wallpaper: Option<std::path::PathBuf>) -> Self {
        Self {
            shell,
            bufs: HashMap::new(),
            wallpaper,
            wall_key: None,
            popups: Vec::new(),
            desktop: Default::default(),
            pressed_buttons: HashSet::new(),
            row_button: None,
            controls: None,
        }
    }

    fn press(&mut self, button: u32, x: f64, y: f64) -> Outcome {
        let kind = match button {
            0x110 => PointerButton::Left,
            0x111 => PointerButton::Right,
            _ => PointerButton::Other,
        };
        let outcome = self.shell.pointer_press(x, y, kind);
        if kind != PointerButton::Right {
            self.row_button = outcome.consumed.then_some(button);
        }
        if outcome.consumed {
            self.pressed_buttons.insert(button);
        }
        outcome
    }

    fn release(&mut self, button: u32, position: Option<(f64, f64)>) -> Outcome {
        let consumed = self.pressed_buttons.remove(&button);
        let actions = if consumed && self.row_button == Some(button) {
            self.row_button = None;
            self.shell.pointer_release(position).into_iter().collect()
        } else {
            Vec::new()
        };
        Outcome { consumed, actions }
    }
}

/// One popup image, including any rows and highlights it had on its last frame.
struct PopupFrame {
    layers: Vec<(u64, Rect)>,
    rect: Rect,
    buffer: MemoryRenderBuffer,
}

impl PopupFrame {
    fn new(layers: &[Layer]) -> Self {
        // The background is first and bounds the popup. Bake the children over
        // it so a translucent row doesn't blend separately with the desktop.
        let background = &layers[0];
        let rect = background.rect;
        let mut pixmap = background.pixmap.clone();
        for layer in &layers[1..] {
            pixmap.draw_pixmap(
                layer.rect.x - rect.x,
                layer.rect.y - rect.y,
                layer.pixmap.as_ref(),
                &Default::default(),
                Default::default(),
                None,
            );
        }
        Self {
            layers: layers
                .iter()
                .map(|layer| (layer.serial, layer.rect))
                .collect(),
            rect,
            buffer: pixel_buffer(pixmap.data(), pixmap.width(), pixmap.height()),
        }
    }

    fn update(&mut self, layers: &[Layer]) {
        if self.layers.len() != layers.len()
            || self
                .layers
                .iter()
                .zip(layers)
                .any(|((_, rect), layer)| *rect != layer.rect)
        {
            *self = Self::new(layers);
            return;
        }
        let changed: Vec<_> = self
            .layers
            .iter_mut()
            .zip(layers)
            .filter_map(|((serial, _), layer)| {
                (*serial != layer.serial).then(|| {
                    *serial = layer.serial;
                    layer
                })
            })
            .collect();
        if changed.is_empty() {
            return;
        }
        let bounds = buffer_rect(self.rect, self.rect);
        let mut render = self.buffer.render();
        let _: Result<(), std::convert::Infallible> = render.draw(|data| {
            let mut damage = Vec::with_capacity(changed.len());
            for layer in changed {
                let region = buffer_rect(layer.rect, self.rect);
                let Some(clipped) = region.intersection(bounds) else {
                    continue;
                };
                let mut patch = layer.pixmap.clone();
                patch.data_mut().fill(0);
                // Repaint only the changed rectangle in stacking order. This
                // also erases the old highlight when the cursor leaves a row.
                for source in layers {
                    if buffer_rect(source.rect, self.rect).overlaps(region) {
                        patch.draw_pixmap(
                            source.rect.x - layer.rect.x,
                            source.rect.y - layer.rect.y,
                            source.pixmap.as_ref(),
                            &Default::default(),
                            Default::default(),
                            None,
                        );
                    }
                }
                let width = clipped.size.w as usize * 4;
                for y in clipped.loc.y..clipped.loc.y + clipped.size.h {
                    let dest = (y * self.rect.w + clipped.loc.x) as usize * 4;
                    let src = ((y - region.loc.y) * layer.rect.w + clipped.loc.x - region.loc.x)
                        as usize
                        * 4;
                    data[dest..dest + width].copy_from_slice(&patch.data()[src..src + width]);
                }
                damage.push(clipped);
            }
            Ok(damage)
        });
    }
}

fn buffer_rect(rect: Rect, origin: Rect) -> Rectangle<i32, Buffer> {
    Rectangle::new(
        (rect.x - origin.x, rect.y - origin.y).into(),
        (rect.w, rect.h).into(),
    )
}

#[derive(Default)]
struct Visibility {
    open: bool,
    visible: f64,
    tween: Option<Tween>,
}

impl Visibility {
    fn advance(&mut self, group: Group, open: bool, now: Duration, motion: &MotionConfig) {
        let (target, base, easing) = match (group, open) {
            (Group::Start, true) => (1.0, 200, Easing::OutCubic),
            (_, true) => (1.0, durations::POPUP, Easing::OutCubic),
            (_, false) => (0.0, durations::POPUP_CLOSE, Easing::InQuad),
        };
        let duration = motion.duration(base);
        if duration.is_zero() {
            self.visible = target;
            self.tween = None;
        } else if self.open != open {
            // Reverse from the opacity and position that were last rendered.
            let remaining = (target - self.visible).abs();
            self.tween = (remaining > 0.0).then(|| {
                Tween::new(
                    self.visible,
                    target,
                    now,
                    duration.mul_f64(remaining),
                    easing,
                )
            });
        }
        self.open = open;
        if let Some(tween) = self.tween {
            self.visible = tween.value(now);
            if tween.is_done(now) {
                self.tween = None;
            }
        }
    }

    fn offset(&self, group: Group, motion: &MotionConfig) -> f64 {
        let travel = match (group, motion.intensity) {
            (Group::Start, Intensity::Off) => 0.0,
            (Group::Start, Intensity::Low) => 24.0,
            (Group::Start, Intensity::Normal) => 40.0,
            (Group::Start, Intensity::High) => 45.0,
            _ => crate::anim::popup_slide(motion),
        };
        (1.0 - self.visible) * travel
    }

    fn opacity(&self, group: Group) -> f32 {
        if group == Group::Start {
            // Bring in the large panel early enough to see the rise.
            self.visible.sqrt() as f32
        } else {
            self.visible as f32
        }
    }
}

struct Popup {
    group: Group,
    id: u64,
    frame: PopupFrame,
    visibility: Visibility,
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
    state.core = Some(Core::new(
        CoreShell::load(),
        glaze_common::config::GlazeConfig::load_from(&glaze_common::paths::config_file())
            .ok()
            .and_then(|c| c.desktop.wallpaper),
    ));
    start_status(state);
    state.update_work_area();
}

fn start_status(state: &mut State) {
    let (tx, rx) = calloop::channel::channel();
    let res = state.loop_handle.insert_source(rx, |event, _, state| {
        if let calloop::channel::Event::Msg(now) = event {
            if let Some(core) = state.core.as_mut() {
                state.needs_redraw |= core.shell.set_status(now);
            }
            run_pending(state);
        }
    });
    if let Err(e) = res {
        warn!(%e, "core status: event source");
        return;
    }
    match status::start(move |now| tx.send(now).is_ok()) {
        Ok(controls) => state.core.as_mut().unwrap().controls = Some(controls),
        Err(e) => warn!(%e, "core status: thread"),
    }
}

/// Actions the shell queued on its own while handling an event.
fn run_pending(state: &mut State) {
    let Some(core) = state.core.as_mut() else {
        return;
    };
    for action in core.shell.take_actions() {
        run(state, action);
    }
}

/// Once a second, from the compositor's housekeeping timer.
pub fn tick(state: &mut State) {
    if let Some(c) = state.core.as_mut() {
        if c.shell.tick() {
            state.needs_redraw = true;
        }
    }
}

/// The frame clock runs through the frame that settles or removes a popup.
pub fn animating(state: &State) -> bool {
    !state.locked
        && state.core.as_ref().is_some_and(|c| {
            c.popups
                .iter()
                .any(|popup| popup.visibility.tween.is_some())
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
    let position = local(state, pos);
    if let Some(c) = state.core.as_mut() {
        let changed = match position {
            Some((x, y)) => c.shell.pointer_motion(x, y),
            None => c.shell.pointer_leave(),
        };
        if changed {
            state.needs_redraw = true;
        }
    }
    run_pending(state);
}

/// Match a shell-consumed press even if the popup or output is gone.
pub fn button_release(state: &mut State, button: u32) -> bool {
    let position = if state.locked
        || state.overview
        || state.snap_panel.is_some()
        || state.workspace_slide.is_some()
    {
        None
    } else {
        local(state, state.pointer_location)
    };
    let Some(core) = state.core.as_mut() else {
        return false;
    };
    let outcome = core.release(button, position);
    if outcome.consumed {
        state.needs_redraw = true;
        for action in outcome.actions {
            run(state, action);
        }
        run_pending(state);
    }
    outcome.consumed
}

/// A pointer button press; true when the shell took it.
pub fn button_press(state: &mut State, button: u32) -> bool {
    let Some(p) = local(state, state.pointer_location) else {
        return false;
    };
    let Some(c) = state.core.as_mut() else {
        return false;
    };
    let out = c.press(button, p.0, p.1);
    run_pending(state);
    if !out.consumed {
        return false;
    }
    state.needs_redraw = true;
    for a in out.actions {
        run(state, a);
    }
    true
}

/// Open the menu after input routing has confirmed an empty desktop hit.
pub fn open_desktop_menu(state: &mut State, button: u32) -> bool {
    let (Some((x, y)), Some(core)) = (local(state, state.pointer_location), state.core.as_mut())
    else {
        return false;
    };
    if !core.shell.open_desktop_menu(x, y) {
        return false;
    }
    core.pressed_buttons.insert(button);
    state.needs_redraw = true;
    run_pending(state);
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
        run_pending(state);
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
    run_pending(state);
    true
}

/// Escape: close Start, a flyout or a menu. True when one was open.
pub fn escape(state: &mut State) -> bool {
    let Some(c) = state.core.as_mut() else {
        return false;
    };
    let was = c.shell.dismiss();
    state.needs_redraw |= was;
    run_pending(state);
    was
}

fn run(state: &mut State, action: Action) {
    if let Action::Control(control) = action {
        // Not logged: a drag sends one for every step.
        let controls = state.core.as_ref().and_then(|c| c.controls.as_ref());
        if let Some(controls) = controls {
            let _ = controls.send(control);
        }
        return;
    }
    info!(?action, "core shell");
    match action {
        Action::Control(_) => {}
        Action::Close(id) => {
            state.close_window(&id);
        }
        Action::Launch(cmd) => state.spawn(&cmd),
        Action::Activate(id) => {
            state.activate_window(&id);
        }
        Action::Minimize(id) => {
            state.minimize_window(&id);
        }
        Action::ShowDesktop => {
            let Some(core) = state.core.as_mut() else {
                return;
            };
            let wm = &mut state.wm;
            core.desktop
                .toggle(wm.active_workspace(), &wm.window_infos(), |id, hide| {
                    if hide {
                        wm.minimize(id)
                    } else {
                        wm.focus(id)
                    }
                });
            state.apply_layout(true);
            state.restore_window_keyboard_focus();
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

fn pixel_buffer(data: &[u8], width: u32, height: u32) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(
        data,
        Fourcc::Abgr8888,
        (width as i32, height as i32),
        1,
        Transform::Normal,
        None,
    )
}

fn render_buffer(
    renderer: &mut GlesRenderer,
    buffer: &MemoryRenderBuffer,
    rect: Rect,
    dy: f64,
    alpha: f32,
    scale: f64,
) -> Option<GlazeElement> {
    let loc =
        Point::<f64, Physical>::from((f64::from(rect.x) * scale, (f64::from(rect.y) + dy) * scale));
    // Smithay scales the logical size itself and uses it as the default source
    // rectangle. Only the location is in physical pixels.
    MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        loc,
        buffer,
        (alpha < 1.0).then_some(alpha),
        None,
        Some((rect.w, rect.h).into()),
        Kind::Unspecified,
    )
    .ok()
    .map(GlazeElement::Memory)
}

fn layer_element(
    renderer: &mut GlesRenderer,
    bufs: &mut HashMap<u64, (u64, MemoryRenderBuffer)>,
    layer: &Layer,
    scale: f64,
) -> Option<GlazeElement> {
    let (serial, buffer) = bufs.entry(layer.key).or_insert_with(|| {
        let pm = &layer.pixmap;
        (
            layer.serial,
            pixel_buffer(pm.data(), pm.width(), pm.height()),
        )
    });
    if *serial != layer.serial {
        let pm = &layer.pixmap;
        *buffer = pixel_buffer(pm.data(), pm.width(), pm.height());
        *serial = layer.serial;
    }
    render_buffer(renderer, buffer, layer.rect, 0.0, 1.0, scale)
}

fn prepare_popup<'a>(popups: &'a mut Vec<Popup>, group: Group, layers: &[Layer]) -> &'a mut Popup {
    let id = layers[0].popup_id;
    if let Some(index) = popups
        .iter()
        .position(|popup| popup.group == group && popup.id == id)
    {
        let popup = &mut popups[index];
        popup.frame.update(layers);
        return popup;
    }
    popups.push(Popup {
        group,
        id,
        frame: PopupFrame::new(layers),
        visibility: Visibility::default(),
    });
    popups.last_mut().unwrap()
}

/// Taskbar, flyouts, Start and menus for `output`, top-most first.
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
    let start_time = state.start_time;
    let motion = state.motion;
    let Core {
        shell,
        bufs,
        popups,
        wall_key,
        ..
    } = state.core.as_mut().unwrap();
    shell.set_size(size.w, size.h);
    if !state.wm.matches_window_infos(shell.windows()) {
        shell.set_windows(state.wm.window_infos());
    }
    let layers = shell.layers();
    let taskbar_end = layers.partition_point(|layer| layer.group == Group::Taskbar);
    let (taskbar, popup_layers) = layers.split_at(taskbar_end);
    for layer in taskbar.iter().rev() {
        if let Some(element) = layer_element(renderer, bufs, layer, scale) {
            out.push(element);
        }
    }
    bufs.retain(|key, _| Some(*key) == *wall_key || taskbar.iter().any(|layer| layer.key == *key));

    let groups = [Group::Start, Group::Panel, Group::Menu, Group::Submenu];
    let mut live_groups = popup_layers.chunk_by(|a, b| a.group == b.group).peekable();
    let live_ids = groups.map(|group| {
        let layers = live_groups.next_if(|layers| layers[0].group == group)?;
        let popup = prepare_popup(popups, group, layers);
        if !popup.visibility.open && !motion.duration(durations::POPUP).is_zero() {
            // Import the texture before timing starts. The transparent initial
            // sample would otherwise defer that work to the first moving frame.
            let _ = render_buffer(
                renderer,
                &popup.frame.buffer,
                popup.frame.rect,
                0.0,
                0.0,
                scale,
            );
        }
        Some(popup.id)
    });
    // Sample after layout, rasterization, compositing and the initial upload.
    // An opening schedules another frame even while its first sample is clear.
    let now = start_time.elapsed();
    let mut offsets = [None; 4];
    for ((group, live), offset) in groups.into_iter().zip(live_ids).zip(&mut offsets) {
        for popup in popups.iter_mut().filter(|popup| popup.group == group) {
            let open = live == Some(popup.id);
            popup.visibility.advance(group, open, now, &motion);
            if open && popup.visibility.visible > 0.0 {
                *offset = Some(popup.visibility.offset(group, &motion));
            }
        }
    }
    popups.retain(|popup| popup.visibility.open || popup.visibility.visible > 0.0);
    // Live menus go above outgoing menus. Within either set, keep the submenu
    // above its parent, and keep Start and flyouts below all menus, even when
    // they reopen.
    for include in [true, false] {
        for group in [Group::Submenu, Group::Menu] {
            for popup in popups
                .iter()
                .rev()
                .filter(|popup| popup.group == group && popup.visibility.open == include)
            {
                push_popup(renderer, popup, out, scale, &motion);
            }
        }
    }
    for popup in popups
        .iter()
        .filter(|popup| matches!(popup.group, Group::Start | Group::Panel))
    {
        push_popup(renderer, popup, out, scale, &motion);
    }
    shell.set_popup_offsets(offsets[0], offsets[1], offsets[2], offsets[3]);
}

fn push_popup(
    renderer: &mut GlesRenderer,
    popup: &Popup,
    out: &mut Vec<GlazeElement>,
    scale: f64,
    motion: &MotionConfig,
) {
    let alpha = popup.visibility.opacity(popup.group);
    if alpha > 0.0 {
        if let Some(element) = render_buffer(
            renderer,
            &popup.frame.buffer,
            popup.frame.rect,
            popup.visibility.offset(popup.group, motion),
            alpha,
            scale,
        ) {
            out.push(element);
        }
    }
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
        if let Some(e) = layer_element(renderer, bufs, layer, scale) {
            out.push(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn overlapping_button_presses_keep_their_releases_after_menu_dismissal() {
        const LEFT: u32 = 0x110;
        const RIGHT: u32 = 0x111;
        const MIDDLE: u32 = 0x112;
        let mut shell = CoreShell::with_apps(Default::default(), None, Vec::new());
        shell.set_size(900, 600);
        let mut core = Core::new(shell, None);

        for order in [[RIGHT, LEFT], [LEFT, RIGHT]] {
            assert!(!core.press(MIDDLE, 400.0, 300.0).consumed);
            assert!(core.press(RIGHT, 400.0, 580.0).consumed);
            assert!(core.shell.menu_open());
            let dismissal = core.press(LEFT, 400.0, 300.0);
            assert!(dismissal.consumed);
            assert!(dismissal.actions.is_empty());
            assert!(!core.shell.menu_open());

            assert!(!core.release(MIDDLE, None).consumed);
            for button in order {
                assert!(core.release(button, None).consumed);
                assert!(!core.release(button, None).consumed);
            }
            assert!(!core.press(LEFT, 400.0, 300.0).consumed);
            assert!(!core.release(LEFT, None).consumed);
        }
    }

    #[test]
    fn only_matching_left_release_activates_power_row() {
        const LEFT: u32 = 0x110;
        const RIGHT: u32 = 0x111;
        let mut shell = CoreShell::with_apps(Default::default(), None, Vec::new());
        shell.set_size(900, 600);
        shell.set_start(true);
        let power = shell.layers().last().unwrap().rect;
        let mut core = Core::new(shell, None);
        assert!(
            core.press(LEFT, f64::from(power.x + 5), f64::from(power.y + 5))
                .consumed
        );
        assert!(core.release(LEFT, None).consumed);
        let row = core.shell.layers().last().unwrap().rect;
        let p = (f64::from(row.x + 5), f64::from(row.y + 5));

        for button in [0x112, 0x113] {
            let press = core.press(button, p.0, p.1);
            assert!(press.consumed && press.actions.is_empty());
            let release = core.release(button, Some(p));
            assert!(release.consumed && release.actions.is_empty());
            assert!(core.shell.menu_open());
        }

        assert!(core.press(LEFT, p.0, p.1).actions.is_empty());
        assert!(core.release(LEFT, None).actions.is_empty());
        assert!(core.shell.menu_open());

        assert!(core.press(RIGHT, p.0, p.1).consumed);
        assert!(core.press(LEFT, p.0, p.1).actions.is_empty());
        let wrong_release = core.release(RIGHT, Some(p));
        assert!(wrong_release.consumed && wrong_release.actions.is_empty());
        let release = core.release(LEFT, Some(p));
        assert!(release.consumed);
        assert_eq!(release.actions, [Action::PowerOff]);
    }

    #[test]
    fn start_has_a_full_rise_after_cold_preparation_and_reuses_its_clock() {
        let motion = MotionConfig::default();
        let mut shell = CoreShell::with_apps(Default::default(), None, Vec::new());
        shell.set_size(900, 600);
        shell.set_start(true);
        let layers = shell
            .layers()
            .chunk_by(|a, b| a.group == b.group)
            .find(|layers| layers[0].group == Group::Start)
            .unwrap();
        let mut popups = Vec::new();
        let popup = prepare_popup(&mut popups, Group::Start, layers);
        assert!(popup.visibility.tween.is_none());

        // Simulate a first frame whose preparation took longer than the tween.
        let ready = ms(300);
        let start = &mut popup.visibility;
        start.advance(Group::Start, true, ready, &motion);
        assert_eq!(start.offset(Group::Start, &motion), 40.0);
        assert_eq!(start.opacity(Group::Start), 0.0);
        // A transparent first sample still keeps the frame clock running.
        assert_eq!(start.tween.unwrap().start, ready);

        let popup = prepare_popup(&mut popups, Group::Start, layers);
        let start = &mut popup.visibility;
        start.advance(Group::Start, true, ready + ms(16), &motion);
        assert!((30.0..40.0).contains(&start.offset(Group::Start, &motion)));
        assert!(start.opacity(Group::Start) > 0.4);
        assert_eq!(start.tween.unwrap().start, ready);
        start.advance(Group::Start, true, ready + ms(199), &motion);
        assert!(start.tween.is_some());
        start.advance(Group::Start, true, ready + ms(200), &motion);
        assert_eq!(start.offset(Group::Start, &motion), 0.0);
        assert_eq!(start.opacity(Group::Start), 1.0);
        assert!(start.tween.is_none());
    }

    #[test]
    fn popup_reverses_from_its_last_frame_and_settles() {
        let motion = MotionConfig::default();
        let mut popup = Visibility::default();

        popup.advance(Group::Start, true, ms(0), &motion);
        assert_eq!(popup.visible, 0.0);
        popup.advance(Group::Start, true, ms(40), &motion);
        let opening = popup.visible;
        let opening_offset = popup.offset(Group::Start, &motion);
        let opening_opacity = popup.opacity(Group::Start);
        assert!((0.0..1.0).contains(&opening));

        popup.advance(Group::Start, false, ms(45), &motion);
        assert_eq!(popup.visible, opening);
        assert_eq!(popup.offset(Group::Start, &motion), opening_offset);
        assert_eq!(popup.opacity(Group::Start), opening_opacity);
        popup.advance(Group::Start, false, ms(70), &motion);
        let closing = popup.visible;
        assert!(closing > 0.0 && closing < opening);
        assert!(popup.offset(Group::Start, &motion) > opening_offset);

        popup.advance(Group::Start, true, ms(75), &motion);
        assert_eq!(popup.visible, closing);
        popup.advance(Group::Start, true, ms(300), &motion);
        assert_eq!(popup.visible, 1.0);
        assert!(popup.tween.is_none());

        popup.advance(Group::Start, false, ms(320), &motion);
        // Keep requesting frames until the final transparent sample is drawn.
        assert!(popup.tween.is_some());
        popup.advance(Group::Start, false, ms(800), &motion);
        assert_eq!(popup.visible, 0.0);
        assert!(popup.tween.is_none());
    }

    #[test]
    fn reduced_motion_settles_even_during_an_exit() {
        let mut motion = MotionConfig::default();
        let mut popup = Visibility::default();
        popup.advance(Group::Start, true, ms(0), &motion);
        popup.advance(Group::Start, true, ms(200), &motion);
        popup.advance(Group::Start, false, ms(210), &motion);
        assert!(popup.tween.is_some());

        motion.reduced = true;
        popup.advance(Group::Start, false, ms(220), &motion);
        assert_eq!(popup.visible, 0.0);
        assert!(popup.tween.is_none());
        popup.advance(Group::Start, true, ms(230), &motion);
        assert_eq!(popup.visible, 1.0);
        assert_eq!(popup.offset(Group::Start, &motion), 0.0);
        assert!(popup.tween.is_none());
    }

    fn frame_bytes(frame: &mut PopupFrame) -> Vec<u8> {
        let mut bytes = Vec::new();
        frame
            .buffer
            .render()
            .draw::<_, ()>(|data| {
                bytes.extend_from_slice(data);
                Ok(Vec::new())
            })
            .unwrap();
        bytes
    }

    #[test]
    fn incremental_menu_hover_matches_a_full_composite() {
        let mut shell = CoreShell::with_apps(Default::default(), None, Vec::new());
        shell.set_size(900, 600);
        shell.layers();
        assert!(
            shell
                .pointer_press(400.0, 580.0, PointerButton::Right)
                .consumed
        );
        fn menu_layers(layers: &[Layer]) -> &[Layer] {
            layers
                .chunk_by(|a, b| a.group == b.group)
                .find(|layers| layers[0].group == Group::Menu)
                .unwrap()
        }

        let layers = menu_layers(shell.layers());
        let first_row = layers[1].rect;
        let second_row = layers[2].rect;
        let mut frame = PopupFrame::new(layers);
        for row in [second_row, first_row] {
            assert!(shell.pointer_motion(f64::from(row.x + 5), f64::from(row.y + 5)));
            let layers = menu_layers(shell.layers());
            frame.update(layers);
            assert_eq!(
                frame_bytes(&mut frame),
                frame_bytes(&mut PopupFrame::new(layers))
            );
        }
    }
}
