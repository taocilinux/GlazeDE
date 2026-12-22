//! X event handling: map/unmap/configure, EWMH client messages, keys, and
//! pointer work on frames (focus, buttons, move, resize, drag-to-edge snap).

use std::time::{Duration, Instant};

use glaze_wm::bindings::{comp_binding, drag_zone, CompAction};
use glaze_wm::frame::{self, Button, Edges, FramePart};
use glaze_wm::keybindings::WmAction;
use glaze_wm::wm::Applied;
use glaze_wm::{snap_zone, Rect};
use tracing::{debug, info};
use x11rb::connection::Connection;
use x11rb::protocol::randr;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE};

use crate::client;
use crate::keys::{self, key_of, mods_of};
use crate::layer::Keyboard;
use crate::state::{pixel, Drag, Glaze};

const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const DRAG_THRESHOLD: i32 = 4;
const MIN_W: i32 = 120;
const MIN_H: i32 = 60;
const TOGGLE_START: &str = "glaze-shell --toggle-start";
const TERMINAL_FALLBACK: &str = r#"
for terminal in x-terminal-emulator xfce4-terminal konsole gnome-terminal alacritty kitty xterm; do
    if command -v "$terminal" >/dev/null; then
        exec "$terminal"
    fi
done
echo 'glaze-x11: no terminal found on PATH' >&2
exit 127
"#;

impl Glaze {
    pub fn handle(&mut self, ev: Event) {
        if let Some(c) = self.comp.as_mut() {
            c.on_event(&self.conn, self.root, &ev);
        }
        match ev {
            Event::MapRequest(e) => self.on_map_request(e.window),
            Event::UnmapNotify(e) => self.on_unmap(e),
            Event::DestroyNotify(e) => self.on_destroy(e.window),
            Event::ConfigureRequest(e) => self.on_configure_request(e),
            Event::PropertyNotify(e) => self.on_property(e),
            Event::ClientMessage(e) => self.on_client_message(e),
            Event::KeyPress(e) => {
                self.time = e.time;
                self.on_key(e);
            }
            Event::KeyRelease(e) => {
                self.time = e.time;
                self.on_key_release(e);
            }
            Event::ButtonPress(e) => {
                self.time = e.time;
                self.super_tap = None;
                self.on_button_press(e);
            }
            Event::ButtonRelease(e) => {
                self.time = e.time;
                self.on_button_release(e);
            }
            Event::MotionNotify(e) => {
                self.time = e.time;
                self.on_motion(e);
            }
            Event::LeaveNotify(e) => {
                if self.hover.is_some_and(|(w, _)| w == e.event) {
                    self.hover = None;
                    self.repaint_frame(e.event);
                }
            }
            Event::Expose(e) => {
                if e.count == 0 {
                    if let Some(i) = self.client_by_frame(e.window) {
                        self.clients[i].painted = None;
                        self.paint_title(i);
                    }
                }
            }
            Event::FocusIn(e) => self.on_focus_in(e),
            Event::MappingNotify(_) => {
                self.super_tap = None;
                self.launcher_key = None;
                let _ = self.load_keymap();
                let _ = self.grab_keys();
            }
            Event::RandrScreenChangeNotify(e) => {
                self.screen_size = (e.width as i32, e.height as i32);
                let _ = self.update_output();
                self.apply();
            }
            Event::RandrNotify(e) if e.sub_code == randr::Notify::OUTPUT_CHANGE => {
                let _ = self.update_output();
                self.apply();
            }
            Event::Error(e) => debug!(?e, "X error (ignored)"),
            _ => {}
        }
    }

    fn repaint_frame(&mut self, frame: Window) {
        if let Some(i) = self.client_by_frame(frame) {
            self.paint_title(i);
        }
    }

    // --- structure ------------------------------------------------------------

    fn on_map_request(&mut self, win: Window) {
        if let Some(i) = self.client_index(win) {
            let id = self.clients[i].id.clone();
            self.activate(&id);
        } else if let Some(i) = self.dock_index(win) {
            self.docks[i].mapped = true;
            let _ = self.conn.map_window(win);
            self.relayout_docks();
            self.layer_keyboard_changed(i);
            self.apply();
        } else {
            self.manage(win, false);
        }
    }

    fn on_unmap(&mut self, e: UnmapNotifyEvent) {
        if let Some(i) = self.client_index(e.window) {
            // Only the notification through the frame counts, not the copy
            // the root gets for top-level windows.
            if e.event != self.clients[i].frame {
                return;
            }
            if self.clients[i].ignore_unmaps > 0 {
                self.clients[i].ignore_unmaps -= 1;
                return;
            }
            self.unmanage(i, false);
        } else if let Some(i) = self.dock_index(e.window) {
            if self.docks[i].mapped && (e.event == e.window || e.event == self.root) {
                self.docks[i].mapped = false;
                if self.layer_focus == Some(e.window) {
                    self.layer_focus = None;
                }
                self.relayout_docks();
                self.apply();
            }
        }
    }

    fn on_destroy(&mut self, win: Window) {
        if let Some(i) = self.client_index(win) {
            self.unmanage(i, true);
        } else if let Some(i) = self.dock_index(win) {
            self.remove_dock(i);
        }
    }

    fn on_configure_request(&mut self, e: ConfigureRequestEvent) {
        let m = e.value_mask;
        if let Some(i) = self.client_index(e.window) {
            let id = self.clients[i].id.clone();
            let Some(w) = self.wm.get(&id).cloned() else {
                return;
            };
            let free =
                !w.maximized && !w.fullscreen && w.snapped.is_none() && !self.wm.is_tiled(&id);
            if free
                && m.intersects(
                    ConfigWindow::X | ConfigWindow::Y | ConfigWindow::WIDTH | ConfigWindow::HEIGHT,
                )
            {
                let c = &self.clients[i];
                let insets = client::insets_for(c.framed, false, c.extents);
                let cur = insets.client(w.stacking);
                let (cw, ch) = client::clamp_size(
                    &c.props.hints,
                    if m.contains(ConfigWindow::WIDTH) {
                        e.width as i32
                    } else {
                        cur.w
                    },
                    if m.contains(ConfigWindow::HEIGHT) {
                        e.height as i32
                    } else {
                        cur.h
                    },
                );
                let x = if m.contains(ConfigWindow::X) {
                    e.x as i32
                } else {
                    cur.x
                };
                let y = if m.contains(ConfigWindow::Y) {
                    e.y as i32
                } else {
                    cur.y
                };
                let outer = insets.outer(Rect::new(x, y, cw, ch));
                let outer = self.wm.clamp_move(outer);
                self.wm.drag_geometry(&id, outer);
                self.apply();
            }
            // Always answer, even when nothing changed (ICCCM 4.1.5).
            if let Some(r) = self.clients[i].client_rect {
                self.send_configure_notify(self.clients[i].win, r);
            }
            return;
        }
        if let Some(i) = self.dock_index(e.window) {
            if self.docks[i].spec.is_some() {
                let d = &mut self.docks[i];
                if m.contains(ConfigWindow::WIDTH) {
                    d.size.0 = e.width as i32;
                }
                if m.contains(ConfigWindow::HEIGHT) {
                    d.size.1 = e.height as i32;
                }
                d.rect = Rect::new(0, 0, 0, 0);
                self.relayout_docks();
                self.apply();
                return;
            }
        }
        // Unmanaged (or a plain dock): grant it as asked.
        let mut aux = ConfigureWindowAux::new();
        if m.contains(ConfigWindow::X) {
            aux = aux.x(e.x as i32);
        }
        if m.contains(ConfigWindow::Y) {
            aux = aux.y(e.y as i32);
        }
        if m.contains(ConfigWindow::WIDTH) {
            aux = aux.width(e.width as u32);
        }
        if m.contains(ConfigWindow::HEIGHT) {
            aux = aux.height(e.height as u32);
        }
        if m.contains(ConfigWindow::BORDER_WIDTH) {
            aux = aux.border_width(e.border_width as u32);
        }
        if m.contains(ConfigWindow::SIBLING) {
            aux = aux.sibling(e.sibling);
        }
        if m.contains(ConfigWindow::STACK_MODE) {
            aux = aux.stack_mode(e.stack_mode);
        }
        let _ = self.conn.configure_window(e.window, &aux);
        if let Some(i) = self.dock_index(e.window) {
            let d = &mut self.docks[i];
            d.size = (
                if m.contains(ConfigWindow::WIDTH) {
                    e.width as i32
                } else {
                    d.size.0
                },
                if m.contains(ConfigWindow::HEIGHT) {
                    e.height as i32
                } else {
                    d.size.1
                },
            );
        }
    }

    fn on_property(&mut self, e: PropertyNotifyEvent) {
        let a = self.atoms;
        if let Some(i) = self.client_index(e.window) {
            let win = e.window;
            if e.atom == a._NET_WM_NAME || e.atom == u32::from(AtomEnum::WM_NAME) {
                let title = client::read_title(&self.conn, &self.atoms, win);
                if title != self.clients[i].props.title {
                    self.wm.set_title(&self.clients[i].id, title.clone());
                    self.clients[i].props.title = title;
                    self.paint_title(i);
                    self.ipc_dirty = true;
                }
            } else if e.atom == u32::from(AtomEnum::WM_NORMAL_HINTS) {
                self.clients[i].props.hints = client::read_size_hints(&self.conn, win);
            } else if e.atom == a.WM_PROTOCOLS || e.atom == u32::from(AtomEnum::WM_HINTS) {
                let p = client::read_props(&self.conn, &self.atoms, win);
                let c = &mut self.clients[i];
                c.props.delete = p.delete;
                c.props.take_focus = p.take_focus;
                c.props.ping = p.ping;
                c.props.input = p.input;
            } else if e.atom == a._GTK_FRAME_EXTENTS {
                let ext = client::read_extents(&self.conn, &self.atoms, win);
                if ext != self.clients[i].extents {
                    self.clients[i].extents = ext;
                    self.clients[i].client_rect = None;
                    self.apply();
                }
            }
        } else if let Some(i) = self.dock_index(e.window) {
            if e.atom == a._GLAZE_LAYER {
                let old = self.docks[i].keyboard();
                self.docks[i].spec = self.read_layer(e.window);
                self.docks[i].rect = Rect::new(0, 0, 0, 0);
                self.relayout_docks();
                if self.docks[i].keyboard() != old {
                    self.time = e.time;
                    self.layer_keyboard_changed(i);
                }
                self.apply();
            } else if e.atom == a._NET_WM_STRUT_PARTIAL || e.atom == a._NET_WM_STRUT {
                self.relayout_docks();
                self.apply();
            }
        }
    }

    fn on_focus_in(&mut self, e: FocusInEvent) {
        // A client grabbed focus on its own: keep the window manager's idea of
        // focus in step when it is one of ours.
        if e.mode != NotifyMode::NORMAL || self.layer_focus.is_some() {
            return;
        }
        if let Some(i) = self.client_index(e.event) {
            let id = self.clients[i].id.clone();
            if self.wm.focused() != Some(id.as_str()) && self.clients[i].mapped {
                self.focused_win = Some(e.event);
                self.wm.focus(&id);
                self.apply();
            }
        }
    }

    // --- EWMH client messages ---------------------------------------------------

    fn on_client_message(&mut self, e: ClientMessageEvent) {
        let a = self.atoms;
        let d = e.data.as_data32();
        let id = self
            .client_index(e.window)
            .map(|i| self.clients[i].id.clone());
        let t = e.type_;
        if t == a._NET_CURRENT_DESKTOP {
            if self.wm.switch_workspace(d[0]) {
                self.apply();
            }
        } else if t == a._NET_ACTIVE_WINDOW {
            if let Some(id) = id {
                self.activate(&id);
            } else if let Some(i) = self.dock_index(e.window) {
                // GTK presents layer windows at startup too. On-demand
                // surfaces get keyboard focus from a click.
                let d = &self.docks[i];
                if d.mapped && d.keyboard() == Keyboard::Exclusive {
                    self.focus_layer(d.win);
                }
            }
        } else if t == a._NET_CLOSE_WINDOW {
            if let Some(id) = id {
                self.close(&id);
            }
        } else if t == a.WM_CHANGE_STATE {
            if let (Some(id), 3) = (id, d[0]) {
                if self.wm.minimize(&id) {
                    self.apply();
                }
            }
        } else if t == a._NET_WM_DESKTOP {
            if let Some(id) = id {
                if self.wm.move_to_workspace(&id, d[0]) {
                    self.apply();
                }
            }
        } else if t == a._NET_WM_STATE {
            if let Some(id) = id {
                self.net_wm_state(&id, d[0], [d[1], d[2]]);
            }
        } else if t == a._NET_REQUEST_FRAME_EXTENTS {
            let framed = !client::read_props(&self.conn, &self.atoms, e.window).undecorated;
            let i = if framed {
                frame::Insets::FRAMED
            } else {
                frame::Insets::NONE
            };
            let _ = self.conn.change_property32(
                PropMode::REPLACE,
                e.window,
                a._NET_FRAME_EXTENTS,
                AtomEnum::CARDINAL,
                &[i.left as u32, i.right as u32, i.top as u32, i.bottom as u32],
            );
        } else if t == a._NET_WM_MOVERESIZE {
            if let Some(id) = id {
                self.net_moveresize(&id, d);
            }
        } else if t == a._NET_MOVERESIZE_WINDOW {
            if let Some(i) = self.client_index(e.window) {
                let flags = d[0];
                let ev = ConfigureRequestEvent {
                    response_type: 0,
                    stack_mode: StackMode::ABOVE,
                    sequence: 0,
                    parent: self.root,
                    window: self.clients[i].win,
                    sibling: 0,
                    x: d[1] as i16,
                    y: d[2] as i16,
                    width: d[3] as u16,
                    height: d[4] as u16,
                    border_width: 0,
                    value_mask: ConfigWindow::from(((flags >> 8) & 0xf) as u16),
                };
                self.on_configure_request(ev);
            }
        } else if t == a.WM_PROTOCOLS && d[0] == a._NET_WM_PING {
            // Pong from a client: nothing to do (no hang detection yet).
        }
    }

    fn net_wm_state(&mut self, id: &str, action: u32, props: [u32; 2]) {
        let a = self.atoms;
        let Some(w) = self.wm.get(id).cloned() else {
            return;
        };
        let want = |cur: bool| match action {
            0 => false,
            1 => true,
            _ => !cur,
        };
        let mut changed = false;
        if props.contains(&a._NET_WM_STATE_FULLSCREEN) {
            changed |= self.wm.set_fullscreen(id, want(w.fullscreen));
        }
        if props.contains(&a._NET_WM_STATE_MAXIMIZED_VERT)
            || props.contains(&a._NET_WM_STATE_MAXIMIZED_HORZ)
        {
            changed |= self.wm.set_maximized(id, want(w.maximized));
        }
        if props.contains(&a._NET_WM_STATE_HIDDEN) && want(w.minimized) {
            changed |= self.wm.minimize(id);
        }
        if changed {
            self.apply();
        }
    }

    fn net_moveresize(&mut self, id: &str, d: [u32; 5]) {
        let (x, y, dir) = (d[0] as i32, d[1] as i32, d[2]);
        let edges = |t, b, l, r| Edges {
            top: t,
            bottom: b,
            left: l,
            right: r,
        };
        let resize = match dir {
            0 => Some(edges(true, false, true, false)),
            1 => Some(edges(true, false, false, false)),
            2 => Some(edges(true, false, false, true)),
            3 => Some(edges(false, false, false, true)),
            4 => Some(edges(false, true, false, true)),
            5 => Some(edges(false, true, false, false)),
            6 => Some(edges(false, true, true, false)),
            7 => Some(edges(false, false, true, false)),
            8 => None,
            11 => {
                self.end_drag(false);
                return;
            }
            _ => return,
        };
        self.begin_drag(id, (x, y), resize);
        if let Some(d) = &mut self.drag {
            d.started = true;
        }
    }

    // --- keys -------------------------------------------------------------------

    fn on_key(&mut self, e: KeyPressEvent) {
        let sym = self.keymap.keysym(e.detail);
        if self.super_tap == Some(e.detail) || self.launcher_key == Some(e.detail) {
            return;
        }
        self.super_tap = None;
        let mods = mods_of(e.state);
        if keys::is_super(sym) {
            if !mods.super_ && !mods.shift && !mods.ctrl && !mods.alt && self.locker.is_none() {
                self.super_tap = Some(e.detail);
            }
            return;
        }
        let Some(key) = key_of(sym) else {
            return;
        };
        if let Some(action) = comp_binding(mods, &key) {
            self.comp_action(action);
            return;
        }
        let Some(action) = self.wm.action_for(mods, &key) else {
            return;
        };
        info!(?action, "key binding");
        match self.wm.apply(action) {
            Applied::Relayout => {
                if matches!(action, WmAction::CycleWindows | WmAction::CycleWindowsBack)
                    && !self.cycling_grab
                {
                    // Hold the keyboard until Alt is released, so the release
                    // reaches us and commits the switch.
                    let _ = self.conn.grab_keyboard(
                        false,
                        self.root,
                        CURRENT_TIME,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                    );
                    self.cycling_grab = true;
                }
                self.layer_focus = None;
                self.apply();
            }
            Applied::Close(id) => {
                self.close(&id);
            }
            Applied::Launcher => {
                self.launcher_key = Some(e.detail);
                if self.locker.is_none() {
                    self.spawn(TOGGLE_START);
                }
            }
            Applied::Ignored(reason) => debug!(?action, reason, "action ignored"),
        }
    }

    fn on_key_release(&mut self, e: KeyReleaseEvent) {
        let sym = self.keymap.keysym(e.detail);
        if self.super_tap.take() == Some(e.detail) && self.locker.is_none() {
            self.spawn(TOGGLE_START);
        }
        // The passive grab can end on Super release before the launcher
        // key is released, so clear the latch on either release.
        if self.launcher_key == Some(e.detail) || keys::is_super(sym) {
            self.launcher_key = None;
        }
        if self.cycling_grab && (sym == keys::sym::ALT_L || sym == keys::sym::ALT_R) {
            self.cycling_grab = false;
            let _ = self.conn.ungrab_keyboard(CURRENT_TIME);
            self.wm.end_cycle();
            self.apply();
        }
    }

    pub fn comp_action(&mut self, action: CompAction) {
        info!(?action, "key binding");
        let focused = self.wm.focused().map(str::to_owned);
        match action {
            CompAction::SnapLayouts | CompAction::ToggleOverview => {
                info!(?action, "not available on X11 yet");
            }
            CompAction::Terminal => {
                let term = std::env::var("TERMINAL").unwrap_or_default();
                self.spawn(if term.trim().is_empty() {
                    TERMINAL_FALLBACK
                } else {
                    &term
                });
            }
            CompAction::Exit => self.running = false,
            CompAction::Lock => self.start_locker(),
            CompAction::RestoreLastMinimized => {
                if let Some(id) = self.wm.last_minimized().map(str::to_owned) {
                    self.activate(&id);
                }
            }
            _ => {
                let Some(id) = focused else {
                    return;
                };
                let changed = match action {
                    CompAction::Snap(zone) => self.wm.snap(&id, zone),
                    CompAction::RestoreOrMinimize => self.wm.restore_or_minimize(&id),
                    CompAction::Minimize => self.wm.minimize(&id),
                    CompAction::ToggleFullscreen => {
                        let fs = self.wm.get(&id).is_some_and(|w| w.fullscreen);
                        self.wm.set_fullscreen(&id, !fs)
                    }
                    CompAction::ToggleFloating => self.wm.toggle_floating(&id),
                    _ => false,
                };
                if changed {
                    self.apply();
                }
            }
        }
    }

    // --- pointer ----------------------------------------------------------------

    /// Outer rect of a client as the window manager has it (where it is drawn).
    fn outer_of(&self, id: &str) -> Option<Rect> {
        self.wm
            .targets()
            .into_iter()
            .find(|(t, _)| t == id)
            .map(|(_, r)| r)
    }

    /// Hit-test a point on a frame or its resize band.
    fn part_at(&self, i: usize, root_x: i32, root_y: i32) -> Option<FramePart> {
        let c = &self.clients[i];
        let fr = c.frame_rect?;
        let m = self.wm.get(&c.id)?;
        if !c.framed || m.fullscreen {
            return Some(FramePart::Client);
        }
        let resizable = !c.props.hints.fixed() && !m.maximized && m.snapped.is_none();
        frame::hit_test(fr.w, fr.h, root_x - fr.x, root_y - fr.y, resizable)
    }

    fn on_button_press(&mut self, e: ButtonPressEvent) {
        // Clicks on a client (our passive grab): focus, then let it through.
        if let Some(i) = self.client_index(e.event) {
            let id = self.clients[i].id.clone();
            let sup = e.state.contains(KeyButMask::MOD4);
            if sup && (e.detail == 1 || e.detail == 3) {
                let _ = self.conn.allow_events(Allow::ASYNC_POINTER, e.time);
                self.activate(&id);
                let resize = (e.detail == 3).then(|| {
                    let r = self.outer_of(&id).unwrap_or(Rect::new(0, 0, 1, 1));
                    let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
                    let x = e.root_x as i32;
                    let y = e.root_y as i32;
                    Edges {
                        top: y < cy,
                        bottom: y >= cy,
                        left: x < cx,
                        right: x >= cx,
                    }
                });
                self.begin_drag(&id, (e.root_x as i32, e.root_y as i32), resize);
                if let Some(d) = &mut self.drag {
                    d.started = true;
                }
                return;
            }
            let _ = self.conn.allow_events(Allow::REPLAY_POINTER, e.time);
            if self.wm.focused() != Some(id.as_str()) || self.layer_focus.is_some() {
                self.activate(&id);
            }
            return;
        }
        if let Some(d) = self.dock_index(e.event) {
            // A click on an on-demand layer window (the panel's search box).
            let _ = self.conn.allow_events(Allow::REPLAY_POINTER, e.time);
            let dock = &self.docks[d];
            let win = dock.win;
            if dock.mapped && dock.keyboard() != Keyboard::None && self.layer_focus != Some(win) {
                self.focus_layer(win);
            }
            return;
        }
        let Some(i) = self.client_by_frame(e.event) else {
            return;
        };
        let id = self.clients[i].id.clone();
        let frame_win = self.clients[i].frame;
        self.activate(&id);
        if e.detail != 1 {
            return;
        }
        let (rx, ry) = (e.root_x as i32, e.root_y as i32);
        match self.part_at(i, rx, ry) {
            Some(FramePart::Button(b)) => {
                self.press = Some((frame_win, b));
                self.paint_title(i);
            }
            Some(FramePart::Title) => {
                let double = self
                    .last_click
                    .is_some_and(|(w, t)| w == frame_win && t.elapsed() < DOUBLE_CLICK);
                if double {
                    self.last_click = None;
                    let max = self.wm.get(&id).is_some_and(|w| w.maximized);
                    if self.wm.set_maximized(&id, !max) {
                        self.apply();
                    }
                } else {
                    self.last_click = Some((frame_win, Instant::now()));
                    self.begin_drag(&id, (rx, ry), None);
                }
            }
            Some(FramePart::Resize(edges)) => {
                self.begin_drag(&id, (rx, ry), Some(edges));
                if let Some(d) = &mut self.drag {
                    d.started = true;
                }
            }
            _ => {}
        }
    }

    fn on_button_release(&mut self, e: ButtonReleaseEvent) {
        if let Some((frame_win, b)) = self.press.take() {
            if let Some(i) = self.client_by_frame(frame_win) {
                let hit = self.part_at(i, e.root_x as i32, e.root_y as i32);
                let id = self.clients[i].id.clone();
                if hit == Some(FramePart::Button(b)) {
                    match b {
                        Button::Close => {
                            self.close(&id);
                        }
                        Button::Maximize => {
                            let max = self.wm.get(&id).is_some_and(|w| w.maximized);
                            self.wm.set_maximized(&id, !max);
                        }
                        Button::Minimize => {
                            self.wm.minimize(&id);
                        }
                    }
                }
                self.paint_title(i);
                self.apply();
            }
        }
        if self.drag.is_some() {
            self.end_drag(true);
        }
    }

    fn on_motion(&mut self, e: MotionNotifyEvent) {
        let (rx, ry) = (e.root_x as i32, e.root_y as i32);
        if self.drag.is_some() {
            self.update_drag(rx, ry);
            return;
        }
        let Some(i) = self.client_by_frame(e.event) else {
            return;
        };
        let part = self.part_at(i, rx, ry);
        let frame_win = self.clients[i].frame;
        let hover = match part {
            Some(FramePart::Button(b)) => Some((frame_win, b)),
            _ => None,
        };
        if hover != self.hover {
            self.hover = hover;
            self.paint_title(i);
        }
        let cursor = match part {
            Some(FramePart::Resize(edges)) => self.resize_cursor(edges),
            _ => self.cursors.normal,
        };
        let _ = self
            .conn
            .change_window_attributes(e.event, &ChangeWindowAttributesAux::new().cursor(cursor));
    }

    fn resize_cursor(&self, e: Edges) -> u32 {
        let c = &self.cursors;
        match (e.top, e.bottom, e.left, e.right) {
            (true, _, true, _) | (_, true, _, true) => c.nwse,
            (true, _, _, true) | (_, true, true, _) => c.nesw,
            (true, _, _, _) | (_, true, _, _) => c.ns,
            _ => c.ew,
        }
    }

    // --- move / resize ------------------------------------------------------------

    pub fn begin_drag(&mut self, id: &str, start: (i32, i32), resize: Option<Edges>) {
        if !self.wm.can_drag(id) {
            return;
        }
        let Some(start_rect) = self.outer_of(id) else {
            return;
        };
        if resize.is_some() && self.wm.get(id).is_some_and(|w| w.maximized || w.fullscreen) {
            return;
        }
        let cursor = match resize {
            Some(e) => self.resize_cursor(e),
            None => self.cursors.moving,
        };
        let _ = self.conn.grab_pointer(
            false,
            self.root,
            EventMask::POINTER_MOTION | EventMask::BUTTON_RELEASE,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
            NONE,
            cursor,
            CURRENT_TIME,
        );
        self.drag = Some(Drag {
            id: id.to_owned(),
            resize,
            start,
            start_rect,
            started: false,
            zone: None,
        });
    }

    fn update_drag(&mut self, px: i32, py: i32) {
        let Some(mut d) = self.drag.clone() else {
            return;
        };
        if !self.wm.can_drag(&d.id) {
            self.end_drag(false);
            return;
        }
        let (dx, dy) = (px - d.start.0, py - d.start.1);
        if !d.started {
            if dx.abs() < DRAG_THRESHOLD && dy.abs() < DRAG_THRESHOLD {
                return;
            }
            d.started = true;
            self.last_click = None;
            // Dragging a maximised or snapped window off brings back its free
            // size under the pointer.
            if let Some(w) = self.wm.get(&d.id).cloned() {
                if w.maximized || w.snapped.is_some() {
                    let free = w.restore.unwrap_or(w.stacking);
                    let cur = d.start_rect;
                    let ratio = (d.start.0 - cur.x) as f32 / cur.w.max(1) as f32;
                    let nx = d.start.0 - (ratio * free.w as f32) as i32;
                    let r = Rect::new(nx, cur.y, free.w, free.h);
                    self.wm.drag_geometry(&d.id, r);
                    d.start_rect = r;
                }
            }
        }
        let r0 = d.start_rect;
        match d.resize {
            None => {
                let r = self
                    .wm
                    .clamp_move(Rect::new(r0.x + dx, r0.y + dy, r0.w, r0.h));
                self.wm.drag_geometry(&d.id, r);
                let zone = drag_zone((px, py), self.wm.work_area());
                if zone != d.zone {
                    d.zone = zone;
                    self.show_snap_preview(zone);
                }
            }
            Some(e) => {
                let (min_w, min_h) = self.min_outer(&d.id);
                let mut r = r0;
                if e.left {
                    let nx = (r0.x + dx).min(r0.x + r0.w - min_w);
                    r.w = r0.x + r0.w - nx;
                    r.x = nx;
                }
                if e.right {
                    r.w = (r0.w + dx).max(min_w);
                }
                if e.top {
                    let ny = (r0.y + dy).min(r0.y + r0.h - min_h);
                    r.h = r0.y + r0.h - ny;
                    r.y = ny;
                }
                if e.bottom {
                    r.h = (r0.h + dy).max(min_h);
                }
                self.wm.drag_geometry(&d.id, r);
            }
        }
        self.drag = Some(d);
        self.apply();
    }

    fn min_outer(&self, id: &str) -> (i32, i32) {
        let Some(c) = self.client_by_id(id).map(|i| &self.clients[i]) else {
            return (MIN_W, MIN_H);
        };
        let i = client::insets_for(c.framed, false, c.extents);
        let (mw, mh) = c.props.hints.min.unwrap_or((1, 1));
        (
            (mw + i.left + i.right).max(MIN_W),
            (mh + i.top + i.bottom).max(MIN_H),
        )
    }

    pub fn end_drag(&mut self, commit: bool) {
        let _ = self.conn.ungrab_pointer(CURRENT_TIME);
        let Some(d) = self.drag.take() else {
            return;
        };
        self.show_snap_preview(None);
        if commit && d.started && self.wm.can_drag(&d.id) {
            if let Some(zone) = d.zone {
                self.wm.snap(&d.id, zone);
            }
        }
        self.apply();
    }

    /// A paper-coloured outline where the window will land.
    fn show_snap_preview(&mut self, zone: Option<glaze_wm::SnapZone>) {
        let Some(zone) = zone else {
            if let Some(w) = self.snap_preview.take() {
                let _ = self.conn.destroy_window(w);
                self.stack.clear();
            }
            return;
        };
        let r = if zone == glaze_wm::SnapZone::Maximize {
            self.wm.work_area()
        } else {
            snap_zone(zone, self.wm.work_area(), glaze_wm::wm::SNAP_GAP)
        };
        let win = match self.snap_preview {
            Some(w) => w,
            None => {
                let Ok(w) = self.conn.generate_id() else {
                    return;
                };
                let _ = self.conn.create_window(
                    COPY_DEPTH_FROM_PARENT,
                    w,
                    self.root,
                    r.x as i16,
                    r.y as i16,
                    r.w.max(1) as u16,
                    r.h.max(1) as u16,
                    3,
                    WindowClass::INPUT_OUTPUT,
                    0,
                    &CreateWindowAux::new()
                        .override_redirect(1)
                        .background_pixel(pixel(self.palette.title_bg_inactive))
                        .border_pixel(pixel(self.palette.accent)),
                );
                let _ = self.conn.map_window(w);
                self.snap_preview = Some(w);
                if let Some(c) = self.comp.as_mut() {
                    c.translucent = vec![w];
                }
                w
            }
        };
        let _ = self.conn.configure_window(
            win,
            &ConfigureWindowAux::new()
                .x(r.x)
                .y(r.y)
                .width((r.w - 6).max(1) as u32)
                .height((r.h - 6).max(1) as u32),
        );
        self.stack.clear();
    }
}
