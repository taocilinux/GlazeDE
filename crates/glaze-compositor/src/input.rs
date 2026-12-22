//! Input routing: keyboard shortcuts, pointer hit-testing over Glaze frames,
//! focus-on-click, and the move/resize grabs.
//!
//! Generic over Smithay's [`InputBackend`], so the winit backend (nested) and
//! the libinput backend (tty, next phase) share it.

use std::time::{Duration, Instant};

pub use glaze_wm::bindings::{comp_binding, drag_zone, CompAction};
use glaze_wm::{Key, Mods, Rect};
use smithay::backend::input::{
    AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, GestureBeginEvent,
    GestureEndEvent, GestureSwipeUpdateEvent as SwipeUpdate, InputBackend, InputEvent, KeyState,
    KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent, Switch,
    SwitchState, SwitchToggleEvent,
};
use smithay::desktop::{layer_map_for_output, WindowSurfaceType};
use smithay::input::keyboard::{keysyms, FilterResult, Keycode, Keysym, KeysymHandle};
use smithay::input::pointer::{
    AxisFrame, ButtonEvent, CursorIcon, CursorImageStatus, Focus, GestureHoldBeginEvent,
    GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
    GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData,
    MotionEvent, PointerGrab, PointerInnerHandle, RelativeMotionEvent,
};
use smithay::input::Seat;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, Serial, SERIAL_COUNTER};
use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, Layer};
use tracing::info;

use crate::anim::{AnimKind, RectF, WindowAnim};
use crate::frame::{Button, Edges, FramePart};
use crate::state::State;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// What is under the pointer.
pub enum Under {
    /// A client surface and its origin in global coordinates.
    Surface(WlSurface, Point<f64, Logical>),
    /// A Glaze frame part of window `id`.
    Frame(String, FramePart),
}

fn mods_of(m: &smithay::input::keyboard::ModifiersState) -> Mods {
    Mods {
        ctrl: m.ctrl,
        alt: m.alt,
        shift: m.shift,
        super_: m.logo,
    }
}

/// Map an xkb keysym to a `glaze-wm` key.
pub fn key_of(sym: Keysym) -> Option<Key> {
    let raw = sym.raw();
    Some(match raw {
        keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab => Key::Tab,
        keysyms::KEY_Escape => Key::Escape,
        keysyms::KEY_Return | keysyms::KEY_KP_Enter => Key::Enter,
        keysyms::KEY_space => Key::Space,
        keysyms::KEY_Left => Key::Left,
        keysyms::KEY_Right => Key::Right,
        keysyms::KEY_Up => Key::Up,
        keysyms::KEY_Down => Key::Down,
        keysyms::KEY_Home => Key::Home,
        keysyms::KEY_End => Key::End,
        keysyms::KEY_Page_Up => Key::PageUp,
        keysyms::KEY_Page_Down => Key::PageDown,
        keysyms::KEY_Delete => Key::Delete,
        keysyms::KEY_BackSpace => Key::Backspace,
        r if (keysyms::KEY_F1..=keysyms::KEY_F12).contains(&r) => {
            Key::Function((r - keysyms::KEY_F1 + 1) as u8)
        }
        _ => {
            let c = sym.key_char()?;
            if c.is_ascii_graphic() {
                Key::Char(c.to_ascii_lowercase())
            } else {
                return None;
            }
        }
    })
}

fn shortcut_keys(handle: &KeysymHandle<'_>, mods: Mods) -> impl Iterator<Item = Key> {
    let raw = handle.raw_syms();
    let is_latin_letter = |sym: Keysym| sym.key_char().is_some_and(|c| c.is_ascii_alphabetic());
    let fallback = ((mods.super_ || (mods.ctrl && mods.alt))
        && !raw.iter().copied().any(is_latin_letter))
    .then(|| {
        let key = handle
            .raw_latin_sym_or_raw_current_sym()
            .filter(|&sym| is_latin_letter(sym))
            .and_then(key_of)
            .or_else(|| {
                glaze_common::keyboard::shortcut_letter(handle.raw_code().raw()).map(Key::Char)
            })?;
        let xkb = handle.xkb().lock().ok()?;
        let layout = xkb.active_layout();
        // A letter already available in this group keeps its own position, as
        // on Dvorak, where a US letter position can produce punctuation.
        let has_letter = (8..=255).any(|code| {
            xkb.raw_syms_for_key_in_layout(Keycode::new(code), layout)
                .iter()
                .any(|sym| key_of(*sym).is_some_and(|mapped| mapped == key))
        });
        (!has_letter).then_some(key)
    })
    .flatten();
    raw.into_iter().filter_map(key_of).chain(fallback)
}

fn core_search_key(sym: Keysym, utf8: &mut [u8; 4]) -> Option<&str> {
    Some(match sym.raw() {
        keysyms::KEY_BackSpace => "BackSpace",
        keysyms::KEY_Return | keysyms::KEY_KP_Enter => "Return",
        keysyms::KEY_Up | keysyms::KEY_KP_Up => "Up",
        keysyms::KEY_Down | keysyms::KEY_KP_Down => "Down",
        _ => sym
            .key_char()
            .filter(|c| !c.is_control())?
            .encode_utf8(utf8),
    })
}

enum KeyAction {
    Wm(glaze_wm::WmAction),
    Comp(CompAction),
    Launch(String),
    Quit,
    /// Ctrl+Alt+F<n>: switch to VT n (session backend).
    Vt(i32),
    /// Release of a key whose press was a shortcut: swallow it.
    Swallow,
}

/// Feed one backend input event into the compositor.
pub fn process_input_event<B: InputBackend>(state: &mut State, event: InputEvent<B>) {
    match event {
        InputEvent::Keyboard { event } => on_key::<B>(state, event),
        InputEvent::PointerMotionAbsolute { event } => {
            let Some(output) = state.output.clone() else {
                return;
            };
            let Some(geo) = state.space.output_geometry(&output) else {
                return;
            };
            let pos = event.position_transformed(geo.size) + geo.loc.to_f64();
            on_motion(state, pos, event.time_msec());
        }
        InputEvent::PointerMotion { event } => {
            let mut pos = state.pointer_location + event.delta();
            if let Some(geo) = state
                .output
                .as_ref()
                .and_then(|o| state.space.output_geometry(o))
            {
                pos.x = pos
                    .x
                    .clamp(geo.loc.x as f64, (geo.loc.x + geo.size.w - 1) as f64);
                pos.y = pos
                    .y
                    .clamp(geo.loc.y as f64, (geo.loc.y + geo.size.h - 1) as f64);
            }
            on_motion(state, pos, event.time_msec());
        }
        InputEvent::PointerButton { event } => on_button::<B>(state, event),
        InputEvent::PointerAxis { event } => on_axis::<B>(state, event),
        InputEvent::GestureSwipeBegin { event } => swipe_begin(state, event.fingers()),
        InputEvent::GestureSwipeUpdate { event } => {
            swipe_update(
                state,
                <B::GestureSwipeUpdateEvent as SwipeUpdate<B>>::delta(&event),
            );
        }
        InputEvent::GestureSwipeEnd { event } => swipe_end(state, event.cancelled()),
        InputEvent::SwitchToggle { event } if event.switch() == Some(Switch::Lid) => {
            state.on_lid(event.state() == SwitchState::On);
        }
        _ => {}
    }
}

pub(crate) fn swipe_begin(state: &mut State, fingers: u32) {
    state.snap_panel = None;
    state.overview_swipe =
        (fingers == 3 && !state.locked && state.overview_press.is_none()).then(Point::default);
}

pub(crate) fn swipe_update(state: &mut State, delta: Point<f64, Logical>) {
    if let Some(total) = state.overview_swipe.as_mut() {
        *total += delta;
        let total = *total;
        if state.overview_drag.is_some()
            || (total.y.abs() >= 12.0 && total.y.abs() > total.x.abs() * 1.15)
        {
            crate::render::overview::swipe(state, total.y);
        } else {
            crate::workspace_slide::update(state, total.x, total.y);
        }
    }
}

pub(crate) fn swipe_end(state: &mut State, cancelled: bool) {
    let Some(delta) = state.overview_swipe.take() else {
        return;
    };
    if let Some((original, _)) = state.overview_drag {
        let open = if cancelled || delta.y.abs() < 55.0 {
            original
        } else {
            delta.y < 0.0
        };
        crate::render::overview::set_open(state, open);
        return;
    }
    if crate::workspace_slide::finish(state, cancelled) || cancelled {
        return;
    }
    if delta.y.abs() >= 55.0 && delta.y.abs() > delta.x.abs() {
        crate::render::overview::set_open(state, delta.y < 0.0);
    } else if delta.x.abs() >= 55.0 && delta.x.abs() > delta.y.abs() {
        crate::workspace_slide::change(state, delta.x);
    }
}

/// A host focus change may swallow releases for keys that were held.
pub(crate) fn release_nested_keys(state: &mut State) {
    state.lone_super = None;
    state.lone_super_fire = false;
    let Some(keyboard) = state.seat.get_keyboard() else {
        return;
    };
    let suppressed = std::mem::take(&mut state.suppressed_keys);
    let time = state.now().as_millis() as u32;
    for key in keyboard.pressed_keys() {
        keyboard.input(
            state,
            key,
            KeyState::Released,
            SERIAL_COUNTER.next_serial(),
            time,
            |_, _, _| {
                if suppressed.contains(&key) {
                    FilterResult::Intercept(())
                } else {
                    FilterResult::Forward
                }
            },
        );
    }
}

fn on_key<B: InputBackend>(state: &mut State, event: B::KeyboardKeyEvent) {
    let serial = SERIAL_COUNTER.next_serial();
    let time = Event::time_msec(&event);
    let key_state = event.state();
    let keycode = event.key_code();
    let keyboard = state.seat.get_keyboard().expect("keyboard");
    let action = keyboard.input::<KeyAction, _>(
        state,
        keycode,
        key_state,
        serial,
        time,
        |state, mods, handle| {
            if !mods.alt && state.wm.is_cycling() {
                state.wm.end_cycle();
            }
            if key_state == KeyState::Released {
                if state.lone_super.take() == Some(keycode) && !state.locked {
                    state.lone_super_fire = true;
                }
                if let Some(pos) = state.suppressed_keys.iter().position(|k| *k == keycode) {
                    state.suppressed_keys.remove(pos);
                    return FilterResult::Intercept(KeyAction::Swallow);
                }
                return FilterResult::Forward;
            }
            let m = mods_of(mods);
            // Lone Super (press + release, nothing in between) toggles Start.
            let is_super = handle
                .raw_syms()
                .iter()
                .any(|s| matches!(s.raw(), keysyms::KEY_Super_L | keysyms::KEY_Super_R));
            state.lone_super = if is_super && !m.ctrl && !m.alt && !m.shift && !state.locked {
                Some(keycode)
            } else {
                None
            };
            if !state.locked
                && handle.modified_sym().raw() == keysyms::KEY_Escape
                && crate::core_shell::escape(state)
            {
                state.suppressed_keys.push(keycode);
                return FilterResult::Intercept(KeyAction::Swallow);
            }
            // Locked: only VT switching is handled here; every other key goes
            // to the lock surface (no shortcut can bypass the locker).
            if state.locked {
                // A dead locker can be replaced with Super+L.
                let locker_alive = state.lock_surfaces.iter().any(|(_, s)| s.alive());
                if !locker_alive
                    && shortcut_keys(&handle, m)
                        .any(|key| comp_binding(m, &key) == Some(CompAction::Lock))
                {
                    state.suppressed_keys.push(keycode);
                    return FilterResult::Intercept(KeyAction::Comp(CompAction::Lock));
                }
                let sym = handle.modified_sym().raw();
                if (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12).contains(&sym) {
                    state.suppressed_keys.push(keycode);
                    return FilterResult::Intercept(KeyAction::Vt(
                        (sym - keysyms::KEY_XF86Switch_VT_1 + 1) as i32,
                    ));
                }
                return FilterResult::Forward;
            }
            // Emergency exit: Ctrl+Alt+Backspace.
            if m.ctrl && m.alt && handle.modified_sym().raw() == keysyms::KEY_BackSpace {
                state.suppressed_keys.push(keycode);
                return FilterResult::Intercept(KeyAction::Quit);
            }
            // VT switching: xkb turns Ctrl+Alt+F<n> into XF86Switch_VT_<n>.
            let sym = handle.modified_sym().raw();
            if (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12).contains(&sym) {
                state.suppressed_keys.push(keycode);
                return FilterResult::Intercept(KeyAction::Vt(
                    (sym - keysyms::KEY_XF86Switch_VT_1 + 1) as i32,
                ));
            }
            if state.snap_panel.take().is_some() {
                state.needs_redraw = true;
                if sym == keysyms::KEY_Escape {
                    state.suppressed_keys.push(keycode);
                    return FilterResult::Intercept(KeyAction::Swallow);
                }
            }
            // The Apple Mission Control action is KEY_SCALE (XKB XF86LaunchA).
            // Plain F3 stays available to clients.
            let mission_control = !m.ctrl
                && !m.alt
                && !m.super_
                && !m.shift
                && matches!(sym, keysyms::KEY_XF86LaunchA | keysyms::KEY_XF86TaskPane);
            if mission_control
                || (m.super_ && m.ctrl && !m.alt && !m.shift && sym == keysyms::KEY_space)
            {
                state.lone_super = None;
                state.suppressed_keys.push(keycode);
                return FilterResult::Intercept(KeyAction::Comp(CompAction::ToggleOverview));
            }
            if state.overview {
                state.lone_super = None;
                state.suppressed_keys.push(keycode);
                if sym == keysyms::KEY_Escape {
                    crate::render::overview::close(state);
                } else if !m.ctrl && !m.alt {
                    let tab =
                        m.super_ && matches!(sym, keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab);
                    let current = state.wm.active_workspace();
                    if sym == keysyms::KEY_Left || (tab && m.shift) {
                        crate::workspace_slide::select(state, current.saturating_sub(1));
                    } else if sym == keysyms::KEY_Right || tab {
                        crate::workspace_slide::select(state, current + 1);
                    }
                }
                return FilterResult::Intercept(KeyAction::Swallow);
            }
            for key in shortcut_keys(&handle, m) {
                if let Some(action) = comp_binding(m, &key) {
                    state.suppressed_keys.push(keycode);
                    return FilterResult::Intercept(KeyAction::Comp(action));
                }
                if let Some(action) = state.wm.action_for(m, &key) {
                    state.suppressed_keys.push(keycode);
                    return FilterResult::Intercept(KeyAction::Wm(action));
                }
            }
            if let Some(core) = state
                .core
                .as_mut()
                .filter(|c| !m.ctrl && !m.alt && !m.super_ && c.shell.start_open())
            {
                let mut utf8 = [0; 4];
                if let Some(key) = core_search_key(Keysym::new(sym), &mut utf8) {
                    let action = match core.shell.search_key(key) {
                        Some(glaze_core_shell::Action::Launch(cmd)) => KeyAction::Launch(cmd),
                        _ => KeyAction::Swallow,
                    };
                    state.needs_redraw = true;
                    state.suppressed_keys.push(keycode);
                    return FilterResult::Intercept(action);
                }
            }
            FilterResult::Forward
        },
    );
    if state.switcher.is_some() && !state.wm.is_cycling() {
        state.refresh_switcher();
    }
    if std::mem::take(&mut state.lone_super_fire) {
        info!("lone Super: toggle Start");
        if !crate::core_shell::toggle_start(state) {
            state.spawn("glaze-shell --toggle-start");
        }
    }
    match action {
        Some(KeyAction::Wm(action)) => state.apply_action(action),
        Some(KeyAction::Swallow) => {}
        Some(KeyAction::Vt(vt)) => crate::backend::change_vt(state, vt),
        Some(KeyAction::Comp(a)) => apply_comp_action(state, a),
        Some(KeyAction::Launch(cmd)) => state.spawn(&cmd),
        Some(KeyAction::Quit) => {
            info!("Ctrl+Alt+Backspace: exiting");
            state.request_exit();
        }
        None => {}
    }
}

fn apply_comp_action(state: &mut State, action: CompAction) {
    info!(?action, "key binding");
    let focused = state.wm.focused().map(str::to_owned);
    match action {
        CompAction::SnapLayouts => {
            if let Some(id) = focused {
                crate::render::snap_ui::open(state, id);
            }
        }
        CompAction::ToggleOverview => {
            crate::render::overview::set_open(state, !state.overview);
        }
        CompAction::Terminal => {
            let term = std::env::var("TERMINAL").unwrap_or_else(|_| "foot".into());
            state.spawn(&term);
        }
        CompAction::Exit => state.request_exit_animated(),
        CompAction::Lock => {
            let _ = state.start_locker();
        }
        CompAction::RestoreLastMinimized => {
            if let Some(id) = state.wm.last_minimized().map(str::to_owned) {
                state.activate_window(&id);
            }
        }
        _ => {
            let Some(id) = focused else {
                return;
            };
            let changed = match action {
                CompAction::Snap(zone) => state.wm.snap(&id, zone),
                CompAction::RestoreOrMinimize => state.wm.restore_or_minimize(&id),
                CompAction::Minimize => state.wm.minimize(&id),
                CompAction::ToggleFullscreen => {
                    let fs = state.wm.get(&id).is_some_and(|w| w.fullscreen);
                    state.wm.set_fullscreen(&id, !fs)
                }
                CompAction::ToggleFloating => state.wm.toggle_floating(&id),
                _ => false,
            };
            if changed {
                state.apply_layout(true);
            }
        }
    }
}

/// The cursor for a resize edge or corner.
pub fn resize_cursor(e: Edges) -> CursorIcon {
    match (e.top, e.bottom, e.left, e.right) {
        (true, _, true, _) | (_, true, _, true) => CursorIcon::NwseResize,
        (true, _, _, true) | (_, true, true, _) => CursorIcon::NeswResize,
        (true, _, _, _) | (_, true, _, _) => CursorIcon::NsResize,
        _ => CursorIcon::EwResize,
    }
}

/// Topmost thing under `pos`.
pub fn under(state: &State, pos: Point<f64, Logical>) -> Option<Under> {
    if state.locked {
        // Only the lock surface of the output under the pointer.
        for (output, lock) in &state.lock_surfaces {
            let Some(geo) = state.space.output_geometry(output) else {
                continue;
            };
            if geo.to_f64().contains(pos) && lock.alive() {
                return Some(Under::Surface(lock.wl_surface().clone(), geo.loc.to_f64()));
            }
        }
        return None;
    }
    if state.snap_panel.is_some() || state.overview || state.workspace_slide.is_some() {
        return None;
    }
    // Glaze Core: the compositor-drawn taskbar and menus take the pointer.
    if crate::core_shell::covers(state, pos) {
        return None;
    }
    let output = state.output.as_ref()?;
    let output_geo = state.space.output_geometry(output)?;
    let map = layer_map_for_output(output);
    let layer_hit = |layers: &[Layer]| -> Option<Under> {
        for layer in layers {
            // A popover stays interactive above the transparent dismiss layer.
            for kind in [
                WindowSurfaceType::POPUP | WindowSurfaceType::SUBSURFACE,
                WindowSurfaceType::TOPLEVEL | WindowSurfaceType::SUBSURFACE,
            ] {
                for l in map.layers_on(*layer).rev() {
                    let Some(geo) = map.layer_geometry(l) else {
                        continue;
                    };
                    let origin = (geo.loc + output_geo.loc).to_f64();
                    if let Some((surface, loc)) = l.surface_under(pos - origin, kind) {
                        return Some(Under::Surface(surface, loc.to_f64() + origin));
                    }
                }
            }
        }
        None
    };
    if let Some(hit) = layer_hit(&[Layer::Overlay, Layer::Top]) {
        return Some(hit);
    }
    // X11 menus and tooltips (override-redirect) sit above every window.
    for x in state
        .x11_override_windows()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let g = x.geometry();
        if g.to_f64().contains(pos) {
            if let Some(s) = x.wl_surface() {
                return Some(Under::Surface(s, g.loc.to_f64()));
            }
        }
    }
    let now = state.now();
    for entry in state.windows.iter().rev() {
        let (Some(id), Some(rest)) = (entry.id.as_deref(), entry.rest) else {
            continue;
        };
        if !entry.shown || state.space.element_location(&entry.window).is_none() {
            continue;
        }
        let geometry = crate::render::WindowGeometry::new(
            entry,
            rest,
            &state.wm,
            state.resizing.as_ref(),
            state.motion,
            now,
        );
        let point = geometry.surface_point(pos, entry);
        let surface_at = |kind| {
            entry
                .window
                .surface_under(point, kind)
                .map(|(surface, loc)| Under::Surface(surface, pos - point + loc.to_f64()))
        };
        let subsurfaces = WindowSurfaceType::SUBSURFACE;
        if let Some(hit) = surface_at(WindowSurfaceType::POPUP | subsurfaces) {
            return Some(hit);
        }
        let resizable = state.wm.can_drag(id) && !state.wm.get(id).is_some_and(|w| w.maximized);
        let frame_hit = geometry.frame_hit(pos, resizable);
        if let Some(part @ FramePart::Button(_)) = frame_hit {
            return Some(Under::Frame(id.to_owned(), part));
        }
        if let Some(hit) = surface_at(WindowSurfaceType::TOPLEVEL | subsurfaces) {
            return Some(hit);
        }
        if let Some(part) = frame_hit.filter(|part| *part != FramePart::Client) {
            return Some(Under::Frame(id.to_owned(), part));
        }
    }
    layer_hit(&[Layer::Bottom, Layer::Background])
}

// Called after `under` finds no input target. A client may exclude visible
// pixels (including CSD edges) from its input region.
fn empty_desktop_at(state: &State, pos: Point<f64, Logical>) -> bool {
    if state.core.is_none() || state.switcher.is_some() || crate::core_shell::covers(state, pos) {
        return false;
    }
    let Some(output) = state.output.as_ref() else {
        return false;
    };
    let Some(output_geo) = state.space.output_geometry(output) else {
        return false;
    };
    if !output_geo.to_f64().contains(pos) {
        return false;
    }
    let map = layer_map_for_output(output);
    if [Layer::Overlay, Layer::Top, Layer::Bottom, Layer::Background]
        .into_iter()
        .any(|layer| {
            map.layer_under(layer, pos - output_geo.loc.to_f64())
                .is_some()
        })
    {
        return false;
    }
    let now = state.now();
    !state.windows.iter().any(|entry| {
        let Some(rest) = entry.rest.filter(|_| entry.shown) else {
            return false;
        };
        let geometry = crate::render::WindowGeometry::new(
            entry,
            rest,
            &state.wm,
            state.resizing.as_ref(),
            state.motion,
            now,
        );
        geometry.frame_hit(pos, false).is_some()
            || entry
                .window
                .bbox_with_popups()
                .to_f64()
                .contains(geometry.surface_point(pos, entry))
    })
}

fn on_motion(state: &mut State, pos: Point<f64, Logical>, time: u32) {
    state.pointer_location = pos;
    crate::core_shell::motion(state, pos);
    let serial = SERIAL_COUNTER.next_serial();
    let hit = under(state, pos);
    // Title-bar button hover.
    let hovered = match &hit {
        Some(Under::Frame(id, FramePart::Button(b))) => Some((id.clone(), *b)),
        _ => None,
    };
    let mut hover_changed = false;
    for entry in &mut state.windows {
        let h = match (&hovered, entry.id.as_deref()) {
            (Some((hid, b)), Some(id)) if hid == id => Some(*b),
            _ => None,
        };
        if entry.hovered != h {
            entry.hovered = h;
            if h.is_none() {
                entry.pressed = None;
            }
            hover_changed = true;
        }
    }
    if hover_changed {
        state.refresh_titles();
    }
    let cursor = match &hit {
        Some(Under::Frame(_, FramePart::Resize(e))) => Some(resize_cursor(*e)),
        Some(Under::Frame(..)) | None => Some(CursorIcon::Default),
        Some(Under::Surface(..)) => None,
    };
    if state.frame_cursor != cursor {
        state.frame_cursor = cursor;
    }
    if state.software_cursor || state.snap_panel.is_some() || state.overview {
        state.needs_redraw = true;
    }
    let focus = match hit {
        Some(Under::Surface(s, loc)) => Some((s, loc)),
        _ => None,
    };
    let pointer = state.pointer.clone();
    pointer.motion(
        state,
        focus,
        &MotionEvent {
            location: pos,
            serial,
            time,
        },
    );
    pointer.frame(state);
    if matches!(state.cursor_status, CursorImageStatus::Surface(_)) {
        state.needs_redraw = true;
    }
}

fn on_button<B: InputBackend>(state: &mut State, event: B::PointerButtonEvent) {
    let serial = SERIAL_COUNTER.next_serial();
    let button = event.button_code();
    let button_state = event.state();
    let time = Event::time_msec(&event);
    state.lone_super = None;
    if button_state == ButtonState::Released && crate::core_shell::button_release(state, button) {
        return;
    }
    if button_state == ButtonState::Released && state.snap_release == Some(button) {
        state.snap_release = None;
        return;
    }
    if !state.locked && state.snap_panel.is_some() && button_state == ButtonState::Pressed {
        state.snap_release = Some(button);
        crate::render::snap_ui::click(state, button == BTN_LEFT);
        return;
    }
    if state.workspace_slide.is_some() && !state.locked {
        return;
    }
    if !state.locked
        && !state.overview
        && button_state == ButtonState::Pressed
        && crate::core_shell::button_press(state, button)
    {
        return;
    }
    if state.overview && !state.locked {
        if button == BTN_LEFT {
            crate::render::overview::click(state, button_state == ButtonState::Pressed);
        }
        return;
    }
    let pointer = state.pointer.clone();

    // A surface may have appeared under a pointer that has not moved since
    // (a fresh session's taskbar): refresh pointer focus first, or the first
    // click goes nowhere.
    if button_state == ButtonState::Pressed && !pointer.is_grabbed() {
        let pos = state.pointer_location;
        let focus_now = match under(state, pos) {
            Some(Under::Surface(s, _)) => Some(s),
            _ => None,
        };
        if pointer.current_focus() != focus_now {
            on_motion(state, pos, time);
        }
    }
    let super_held = state
        .seat
        .get_keyboard()
        .is_some_and(|k| k.modifier_state().logo);
    if state.locked {
        pointer.button(
            state,
            &ButtonEvent {
                button,
                state: button_state,
                serial,
                time,
            },
        );
        pointer.frame(state);
        return;
    }
    if button_state == ButtonState::Pressed && !pointer.is_grabbed() && super_held {
        if let Some(id) = window_at(state, state.pointer_location) {
            if button == BTN_LEFT || button == BTN_RIGHT {
                state.activate_window(&id);
                pointer.button(
                    state,
                    &ButtonEvent {
                        button,
                        state: button_state,
                        serial,
                        time,
                    },
                );
                let seat = state.seat.clone();
                if button == BTN_LEFT {
                    start_move(state, &seat, &id, serial);
                } else if let Some(rest) =
                    state.entry_for_id(&id).and_then(|i| state.windows[i].rest)
                {
                    // Resize from the nearest corner (Sway's floating_modifier).
                    let p = state.pointer_location;
                    let left = p.x < f64::from(rest.x) + f64::from(rest.w) / 2.0;
                    let top = p.y < f64::from(rest.y) + f64::from(rest.h) / 2.0;
                    let edges = Edges {
                        top,
                        bottom: !top,
                        left,
                        right: !left,
                    };
                    start_resize(state, &seat, &id, edges, serial);
                }
                pointer.frame(state);
                return;
            }
        }
    }

    if button_state == ButtonState::Pressed && !pointer.is_grabbed() {
        match under(state, state.pointer_location) {
            Some(Under::Frame(id, part)) => {
                state.activate_window(&id);
                if button == BTN_RIGHT && matches!(part, FramePart::Button(Button::Maximize)) {
                    state.snap_release = Some(button);
                    crate::render::snap_ui::open(state, id);
                    return;
                }
                if button == BTN_LEFT {
                    match part {
                        FramePart::Title => {
                            let double =
                                state.last_title_click.as_ref().is_some_and(|(last, at)| {
                                    *last == id && at.elapsed() < DOUBLE_CLICK
                                });
                            if double {
                                state.last_title_click = None;
                                let maximized = state.wm.get(&id).is_some_and(|w| w.maximized);
                                state.set_maximized(&id, !maximized);
                            } else {
                                state.last_title_click = Some((id.clone(), Instant::now()));
                                pointer.button(
                                    state,
                                    &ButtonEvent {
                                        button,
                                        state: button_state,
                                        serial,
                                        time,
                                    },
                                );
                                let seat = state.seat.clone();
                                start_move(state, &seat, &id, serial);
                                pointer.frame(state);
                                return;
                            }
                        }
                        FramePart::Button(b) => {
                            if let Some(i) = state.entry_for_id(&id) {
                                state.windows[i].pressed = Some(b);
                                state.refresh_titles();
                            }
                        }
                        FramePart::Resize(edges) => {
                            pointer.button(
                                state,
                                &ButtonEvent {
                                    button,
                                    state: button_state,
                                    serial,
                                    time,
                                },
                            );
                            let seat = state.seat.clone();
                            start_resize(state, &seat, &id, edges, serial);
                            pointer.frame(state);
                            return;
                        }
                        FramePart::Client => {}
                    }
                }
            }
            Some(Under::Surface(surface, _)) => {
                let root = root_surface(&surface);
                if let Some(id) = state
                    .entry_for_surface(&root)
                    .and_then(|i| state.windows[i].id.clone())
                {
                    if state.wm.focused() != Some(id.as_str()) {
                        state.activate_window(&id);
                    } else {
                        state.restore_window_keyboard_focus();
                    }
                } else {
                    focus_layer_if_interactive(state, &root, serial);
                }
            }
            None => {
                if button == BTN_RIGHT
                    && empty_desktop_at(state, state.pointer_location)
                    && crate::core_shell::open_desktop_menu(state, button)
                {
                    return;
                }
            }
        }
    }

    if button_state == ButtonState::Released && button == BTN_LEFT {
        // Title-bar button release: act if still over the pressed button.
        let hit = under(state, state.pointer_location);
        let mut act = None;
        for entry in &mut state.windows {
            let pressed = entry.pressed.take();
            if let Some(Under::Frame(id, FramePart::Button(button))) = &hit {
                if pressed == Some(*button) && entry.id.as_ref() == Some(id) {
                    act = Some((id.clone(), *button));
                }
            }
        }
        state.refresh_titles();
        if let Some((id, b)) = act {
            match b {
                Button::Minimize => {
                    state.minimize_window(&id);
                }
                Button::Maximize => {
                    let maximized = state.wm.get(&id).is_some_and(|w| w.maximized);
                    state.set_maximized(&id, !maximized);
                }
                Button::Close => {
                    state.close_window(&id);
                }
            }
        }
    }

    // Only a drag that starts while its button is still down may re-key a
    // popup grab (`rekey_popup_grab`); a late StartDrag after the release
    // would otherwise begin a drag with no button held.
    state.last_press = (button_state == ButtonState::Pressed).then_some(serial);
    pointer.button(
        state,
        &ButtonEvent {
            button,
            state: button_state,
            serial,
            time,
        },
    );
    pointer.frame(state);
    state.restore_popup_grab();
}

fn on_axis<B: InputBackend>(state: &mut State, event: B::PointerAxisEvent) {
    if state.overview && !state.locked {
        return;
    }
    let source = event.source();
    if !state.locked {
        let dy = event
            .amount(Axis::Vertical)
            .or_else(|| event.amount_v120(Axis::Vertical).map(|v| v * 15.0 / 120.0))
            .unwrap_or(0.0);
        if dy != 0.0 && crate::core_shell::axis(state, dy * 2.0) {
            return;
        }
    }
    let mut frame = AxisFrame::new(Event::time_msec(&event)).source(source);
    for axis in [Axis::Horizontal, Axis::Vertical] {
        let amount = event
            .amount(axis)
            .or_else(|| event.amount_v120(axis).map(|v| v * 15.0 / 120.0))
            .unwrap_or(0.0);
        if amount != 0.0 {
            frame = frame.value(axis, amount);
            if let Some(v120) = event.amount_v120(axis) {
                frame = frame.v120(axis, v120 as i32);
            }
        }
        if source == AxisSource::Finger && event.amount(axis) == Some(0.0) {
            frame = frame.stop(axis);
        }
    }
    let pointer = state.pointer.clone();
    pointer.axis(state, frame);
    pointer.frame(state);
}

/// The managed window under `pos` (surface or frame), if any.
fn window_at(state: &State, pos: Point<f64, Logical>) -> Option<String> {
    match under(state, pos)? {
        Under::Frame(id, _) => Some(id),
        Under::Surface(surface, _) => {
            let root = root_surface(&surface);
            state
                .entry_for_surface(&root)
                .and_then(|i| state.windows[i].id.clone())
        }
    }
}

fn root_surface(surface: &WlSurface) -> WlSurface {
    let mut root = surface.clone();
    while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
        root = parent;
    }
    root
}

fn focus_layer_if_interactive(state: &mut State, surface: &WlSurface, serial: Serial) {
    let Some(output) = state.output.clone() else {
        return;
    };
    let interactive = {
        let map = layer_map_for_output(&output);
        map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
            .is_some_and(|l| l.cached_state().keyboard_interactivity != KeyboardInteractivity::None)
    };
    if interactive {
        let keyboard = state.seat.get_keyboard().expect("keyboard");
        keyboard.set_focus(state, Some(surface.clone()), serial);
    }
}

// --- grabs -------------------------------------------------------------------

/// Start an interactive move of window `id` (title bar drag or client
/// `xdg_toplevel.move`).
pub fn start_move(state: &mut State, seat: &Seat<State>, id: &str, serial: Serial) {
    if !state.wm.can_drag(id) {
        return;
    }
    let Some(pointer) = seat.get_pointer() else {
        return;
    };
    let start_data = pointer.grab_start_data().unwrap_or(GrabStartData {
        focus: None,
        button: BTN_LEFT,
        location: pointer.current_location(),
    });
    let Some(i) = state.entry_for_id(id) else {
        return;
    };
    let Some(rest) = state.windows[i].rest else {
        return;
    };
    let Some(managed) = state.wm.get(id).cloned() else {
        return;
    };
    // A maximized window may itself have been snapped. Prefer the
    // original free size in that case. A click alone must not detach it.
    let start = if managed.maximized || managed.restore.is_some() {
        let p = start_data.location;
        let free = managed.restore.unwrap_or(managed.stacking);
        let rel = ((p.x - f64::from(rest.x)) / f64::from(rest.w.max(1))).clamp(0.0, 1.0);
        let grip_y = (p.y - f64::from(rest.y)).clamp(0.0, f64::from(free.h.max(1) - 1));
        Rect::new(
            (p.x - f64::from(free.w) * rel).round() as i32,
            (p.y - grip_y).round() as i32,
            free.w,
            free.h,
        )
    } else {
        rest
    };
    let grab = MoveGrab {
        start_data,
        id: id.to_owned(),
        start,
        moved: false,
    };
    pointer.set_grab(state, grab, serial, Focus::Clear);
}

fn update_snap_preview(state: &mut State, id: &str, window_rect: Rect) {
    let p = state.pointer_location;
    let zone = drag_zone((p.x as i32, p.y as i32), state.wm.work_area());
    let current = state.snap_preview.as_ref().map(|s| s.zone);
    if zone == current {
        return;
    }
    state.needs_redraw = true;
    let Some(zone) = zone else {
        state.snap_preview = None;
        return;
    };
    let target = state.wm.snap_target(id, zone);
    let now = state.now();
    // Grow from the previous preview, or out of the dragged window.
    let from = match &state.snap_preview {
        Some(prev) => prev.sample(now).0,
        None => crate::anim::RectF::from(window_rect),
    };
    state.snap_preview = Some(crate::state::SnapPreview {
        window: id.to_owned(),
        zone,
        target,
        from,
        start: now,
        duration: state.motion.duration(160),
    });
}

/// Start an interactive resize.
pub fn start_resize(state: &mut State, seat: &Seat<State>, id: &str, edges: Edges, serial: Serial) {
    if !state.wm.can_drag(id) {
        return;
    }
    let Some(pointer) = seat.get_pointer() else {
        return;
    };
    let start_data = pointer.grab_start_data().unwrap_or(GrabStartData {
        focus: None,
        button: BTN_LEFT,
        location: pointer.current_location(),
    });
    let Some(rest) = state.entry_for_id(id).and_then(|i| state.windows[i].rest) else {
        return;
    };
    let grab = ResizeGrab {
        start_data,
        id: id.to_owned(),
        edges,
        start: rest,
    };
    pointer.set_grab(state, grab, serial, Focus::Clear);
}

pub struct MoveGrab {
    moved: bool,
    start_data: GrabStartData<State>,
    id: String,
    start: Rect,
}

pub struct ResizeGrab {
    start_data: GrabStartData<State>,
    id: String,
    edges: Edges,
    start: Rect,
}

const MIN_OUTER_W: i32 = 160;
const MIN_OUTER_H: i32 = 80;

macro_rules! passthrough_gestures {
    () => {
        fn relative_motion(
            &mut self,
            data: &mut State,
            handle: &mut PointerInnerHandle<'_, State>,
            _focus: Option<(WlSurface, Point<f64, Logical>)>,
            event: &RelativeMotionEvent,
        ) {
            handle.relative_motion(data, None, event);
        }
        fn axis(
            &mut self,
            data: &mut State,
            handle: &mut PointerInnerHandle<'_, State>,
            details: AxisFrame,
        ) {
            handle.axis(data, details)
        }
        fn frame(&mut self, data: &mut State, handle: &mut PointerInnerHandle<'_, State>) {
            handle.frame(data);
        }
        fn gesture_swipe_begin(
            &mut self,
            data: &mut State,
            handle: &mut PointerInnerHandle<'_, State>,
            event: &GestureSwipeBeginEvent,
        ) {
            handle.gesture_swipe_begin(data, event)
        }
        fn gesture_swipe_update(
            &mut self,
            data: &mut State,
            handle: &mut PointerInnerHandle<'_, State>,
            event: &GestureSwipeUpdateEvent,
        ) {
            handle.gesture_swipe_update(data, event)
        }
        fn gesture_swipe_end(
            &mut self,
            data: &mut State,
            handle: &mut PointerInnerHandle<'_, State>,
            event: &GestureSwipeEndEvent,
        ) {
            handle.gesture_swipe_end(data, event)
        }
        fn gesture_pinch_begin(
            &mut self,
            data: &mut State,
            handle: &mut PointerInnerHandle<'_, State>,
            event: &GesturePinchBeginEvent,
        ) {
            handle.gesture_pinch_begin(data, event)
        }
        fn gesture_pinch_update(
            &mut self,
            data: &mut State,
            handle: &mut PointerInnerHandle<'_, State>,
            event: &GesturePinchUpdateEvent,
        ) {
            handle.gesture_pinch_update(data, event)
        }
        fn gesture_pinch_end(
            &mut self,
            data: &mut State,
            handle: &mut PointerInnerHandle<'_, State>,
            event: &GesturePinchEndEvent,
        ) {
            handle.gesture_pinch_end(data, event)
        }
        fn gesture_hold_begin(
            &mut self,
            data: &mut State,
            handle: &mut PointerInnerHandle<'_, State>,
            event: &GestureHoldBeginEvent,
        ) {
            handle.gesture_hold_begin(data, event)
        }
        fn gesture_hold_end(
            &mut self,
            data: &mut State,
            handle: &mut PointerInnerHandle<'_, State>,
            event: &GestureHoldEndEvent,
        ) {
            handle.gesture_hold_end(data, event)
        }
        fn start_data(&self) -> &GrabStartData<State> {
            &self.start_data
        }
    };
}

impl PointerGrab<State> for MoveGrab {
    fn motion(
        &mut self,
        data: &mut State,
        handle: &mut PointerInnerHandle<'_, State>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        data.pointer_location = event.location;
        if !data.wm.can_drag(&self.id) {
            data.frame_cursor = None;
            data.snap_preview = None;
            data.resizing = None;
            handle.motion(data, None, event);
            return;
        }
        data.frame_cursor = Some(CursorIcon::Grabbing);
        handle.motion(data, None, event);
        let delta = event.location - self.start_data.location;
        if !self.moved && delta.x.hypot(delta.y) < 3.0 {
            return;
        }
        let rect = Rect::new(
            self.start.x + delta.x.round() as i32,
            self.start.y + delta.y.round() as i32,
            self.start.w,
            self.start.h,
        );
        let rect = data.wm.clamp_move(rect);
        let Some(i) = data.entry_for_id(&self.id) else {
            return;
        };
        let now = data.now();
        let entry = &mut data.windows[i];
        if !self.moved {
            self.moved = true;
            data.last_title_click = None;
            // Pick up a snap still in flight at its current visual bounds.
            let source = entry
                .anim
                .filter(|a| !a.is_done(now))
                .map(|a| a.sample(now).rect)
                .unwrap_or_else(|| RectF::from(entry.rest.unwrap_or(self.start)));
            if source.w != f64::from(rect.w) || source.h != f64::from(rect.h) {
                let from = source.shifted(delta.x, delta.y);
                let anim = WindowAnim::unsnap(from, rect, now, &data.motion);
                entry.start_resize(anim, entry.insets(&data.wm), data.backend.as_mut(), now);
            } else {
                entry.anim = None;
                entry.morph = None;
            }
        } else if let Some(anim) = entry.anim.as_mut().filter(|a| a.kind == AnimKind::Unsnap) {
            anim.follow_drag(rect);
        }
        data.wm.drag_geometry(&self.id, rect);
        data.apply_layout(false);
        update_snap_preview(data, &self.id, rect);
    }

    fn button(
        &mut self,
        data: &mut State,
        handle: &mut PointerInnerHandle<'_, State>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
        if handle.current_pressed().is_empty() {
            // Drop onto an edge or corner: snap there (Win7-style Aero snap).
            let p = data.pointer_location;
            data.snap_preview = None;
            if let Some(zone) = drag_zone((p.x as i32, p.y as i32), data.wm.work_area())
                .filter(|_| self.moved && data.wm.can_drag(&self.id))
            {
                info!(id = %self.id, ?zone, "drag snap");
                data.wm.snap(&self.id, zone);
                data.apply_layout(true);
                crate::render::snap_ui::assist(data, &self.id, zone);
            }
            data.frame_cursor = None;
            data.needs_redraw = true;
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn unset(&mut self, _data: &mut State) {}

    passthrough_gestures!();
}

impl PointerGrab<State> for ResizeGrab {
    fn motion(
        &mut self,
        data: &mut State,
        handle: &mut PointerInnerHandle<'_, State>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        data.pointer_location = event.location;
        if !data.wm.can_drag(&self.id) {
            data.frame_cursor = None;
            data.snap_preview = None;
            data.resizing = None;
            handle.motion(data, None, event);
            return;
        }
        data.frame_cursor = Some(resize_cursor(self.edges));
        data.resizing = Some((self.id.clone(), self.edges));
        handle.motion(data, None, event);
        let d = event.location - self.start_data.location;
        let (dx, dy) = (d.x.round() as i32, d.y.round() as i32);
        let s = self.start;
        let (mut x, mut y, mut w, mut h) = (s.x, s.y, s.w, s.h);
        if self.edges.left {
            let nw = (s.w - dx).max(MIN_OUTER_W);
            x = s.x + s.w - nw;
            w = nw;
        }
        if self.edges.right {
            w = (s.w + dx).max(MIN_OUTER_W);
        }
        if self.edges.top {
            let nh = (s.h - dy).max(MIN_OUTER_H);
            y = s.y + s.h - nh;
            h = nh;
        }
        if self.edges.bottom {
            h = (s.h + dy).max(MIN_OUTER_H);
        }
        data.wm.drag_geometry(&self.id, Rect::new(x, y, w, h));
        data.apply_layout(false);
    }

    fn button(
        &mut self,
        data: &mut State,
        handle: &mut PointerInnerHandle<'_, State>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
        if handle.current_pressed().is_empty() {
            data.frame_cursor = None;
            data.resizing = None;
            data.needs_redraw = true;
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn unset(&mut self, _data: &mut State) {}

    passthrough_gestures!();
}

// ---- synthetic input (control socket `test-input`) -------------------------

/// Backend for events injected over the control socket, for automated UI
/// tests. Only button, key and axis events are ever built.
#[derive(Debug)]
pub struct TestBackend;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TestDevice;

impl smithay::backend::input::Device for TestDevice {
    fn id(&self) -> String {
        "glaze-test".into()
    }
    fn name(&self) -> String {
        "Glaze test input".into()
    }
    fn has_capability(&self, c: smithay::backend::input::DeviceCapability) -> bool {
        use smithay::backend::input::DeviceCapability as C;
        matches!(c, C::Keyboard | C::Pointer)
    }
    fn usb_id(&self) -> Option<(u32, u32)> {
        None
    }
    fn syspath(&self) -> Option<std::path::PathBuf> {
        None
    }
}

pub struct TestButton {
    time: u64,
    code: u32,
    pressed: bool,
}
pub struct TestKey {
    time: u64,
    code: u32,
    pressed: bool,
}
pub struct TestAxis {
    time: u64,
    dy: f64,
}

macro_rules! test_event {
    ($t:ty) => {
        impl smithay::backend::input::Event<TestBackend> for $t {
            fn time(&self) -> u64 {
                self.time
            }
            fn device(&self) -> TestDevice {
                TestDevice
            }
        }
    };
}
test_event!(TestButton);
test_event!(TestKey);
test_event!(TestAxis);

impl smithay::backend::input::PointerButtonEvent<TestBackend> for TestButton {
    fn button_code(&self) -> u32 {
        self.code
    }
    fn state(&self) -> smithay::backend::input::ButtonState {
        if self.pressed {
            smithay::backend::input::ButtonState::Pressed
        } else {
            smithay::backend::input::ButtonState::Released
        }
    }
}

impl smithay::backend::input::KeyboardKeyEvent<TestBackend> for TestKey {
    fn key_code(&self) -> smithay::backend::input::Keycode {
        (self.code + 8).into()
    }
    fn state(&self) -> KeyState {
        if self.pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        }
    }
    fn count(&self) -> u32 {
        u32::from(self.pressed)
    }
}

impl smithay::backend::input::PointerAxisEvent<TestBackend> for TestAxis {
    fn amount(&self, axis: smithay::backend::input::Axis) -> Option<f64> {
        (axis == smithay::backend::input::Axis::Vertical).then_some(self.dy * 15.0)
    }
    fn amount_v120(&self, axis: smithay::backend::input::Axis) -> Option<f64> {
        (axis == smithay::backend::input::Axis::Vertical).then_some(self.dy * 120.0)
    }
    fn source(&self) -> smithay::backend::input::AxisSource {
        smithay::backend::input::AxisSource::Wheel
    }
    fn relative_direction(
        &self,
        _axis: smithay::backend::input::Axis,
    ) -> smithay::backend::input::AxisRelativeDirection {
        smithay::backend::input::AxisRelativeDirection::Identical
    }
}

impl InputBackend for TestBackend {
    type Device = TestDevice;
    type KeyboardKeyEvent = TestKey;
    type PointerAxisEvent = TestAxis;
    type PointerButtonEvent = TestButton;
    type PointerMotionEvent = smithay::backend::input::UnusedEvent;
    type PointerMotionAbsoluteEvent = smithay::backend::input::UnusedEvent;
    type GestureSwipeBeginEvent = smithay::backend::input::UnusedEvent;
    type GestureSwipeUpdateEvent = smithay::backend::input::UnusedEvent;
    type GestureSwipeEndEvent = smithay::backend::input::UnusedEvent;
    type GesturePinchBeginEvent = smithay::backend::input::UnusedEvent;
    type GesturePinchUpdateEvent = smithay::backend::input::UnusedEvent;
    type GesturePinchEndEvent = smithay::backend::input::UnusedEvent;
    type GestureHoldBeginEvent = smithay::backend::input::UnusedEvent;
    type GestureHoldEndEvent = smithay::backend::input::UnusedEvent;
    type TouchDownEvent = smithay::backend::input::UnusedEvent;
    type TouchUpEvent = smithay::backend::input::UnusedEvent;
    type TouchMotionEvent = smithay::backend::input::UnusedEvent;
    type TouchCancelEvent = smithay::backend::input::UnusedEvent;
    type TouchFrameEvent = smithay::backend::input::UnusedEvent;
    type TabletToolAxisEvent = smithay::backend::input::UnusedEvent;
    type TabletToolProximityEvent = smithay::backend::input::UnusedEvent;
    type TabletToolTipEvent = smithay::backend::input::UnusedEvent;
    type TabletToolButtonEvent = smithay::backend::input::UnusedEvent;
    type SwitchToggleEvent = smithay::backend::input::UnusedEvent;
    type SpecialEvent = ();
}

/// Feed one synthetic event (control socket `test-input`). Off unless
/// `<config>/glaze/test-input` exists; never while locked.
pub fn inject(
    state: &mut State,
    ev: &crate::control::TestInput,
) -> Result<serde_json::Value, String> {
    if !glaze_common::paths::glaze_config_dir()
        .join("test-input")
        .is_file()
    {
        return Err("test input is off (no test-input file in the config dir)".into());
    }
    if state.locked {
        return Err("session locked".into());
    }
    // Same clock as libinput's event times.
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid out-pointer to a timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    let time = ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000;
    match ev.action.as_str() {
        "swipe-begin" => swipe_begin(state, ev.code.unwrap_or(3)),
        "swipe-update" => swipe_update(state, (ev.x, ev.y).into()),
        "swipe-end" => swipe_end(state, ev.pressed),
        "probe" => return Ok(probe(state, (ev.x, ev.y).into())),
        "motion" => on_motion(state, (ev.x, ev.y).into(), (time / 1000) as u32),
        "button" => on_button::<TestBackend>(
            state,
            TestButton {
                time,
                code: ev.code.unwrap_or(0x110),
                pressed: ev.pressed,
            },
        ),
        "key" => on_key::<TestBackend>(
            state,
            TestKey {
                time,
                code: ev.code.ok_or("key needs code")?,
                pressed: ev.pressed,
            },
        ),
        "scroll" => on_axis::<TestBackend>(state, TestAxis { time, dy: ev.dy }),
        a => return Err(format!("unknown action {a}")),
    }
    state.needs_redraw = true;
    Ok(serde_json::Value::Null)
}

/// Describe what receives the pointer at `pos` (layer namespace, window
/// app id, or frame part) and the current pointer focus.
fn probe(state: &State, pos: Point<f64, Logical>) -> serde_json::Value {
    let describe = |s: &WlSurface| -> String {
        let root = root_surface(s);
        if let Some(o) = state.output.as_ref() {
            let map = layer_map_for_output(o);
            let ns = map
                .layers()
                .find(|l| *l.wl_surface() == root)
                .map(|l| l.namespace().to_owned());
            if let Some(ns) = ns {
                return format!("layer:{ns}");
            }
        }
        for e in &state.windows {
            let ws = smithay::wayland::seat::WaylandFocus::wl_surface(&e.window);
            if ws.is_some_and(|w| *w == root) {
                return format!("window:{}", e.id.as_deref().unwrap_or("?"));
            }
        }
        format!(
            "surface:{}",
            smithay::reexports::wayland_server::Resource::id(&root)
        )
    };
    let under = match under(state, pos) {
        Some(Under::Surface(s, _)) => describe(&s),
        Some(Under::Frame(id, part)) => format!("frame:{id}:{part:?}"),
        None => "none".into(),
    };
    let focus = state
        .seat
        .get_pointer()
        .and_then(|p| p.current_focus())
        .map(|s| describe(&s))
        .unwrap_or_else(|| "none".into());
    serde_json::json!({"under": under, "pointer_focus": focus})
}
