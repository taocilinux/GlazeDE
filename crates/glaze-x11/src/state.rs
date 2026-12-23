//! The window manager: connection, clients, and `apply()`, which mirrors
//! `glaze_wm::wm::WindowManager` onto X windows the way glaze-compositor's
//! `State::apply_layout()` mirrors it onto Wayland surfaces.

use std::collections::HashMap;
use std::process::Child;
use std::time::Instant;

use ab_glyph::FontVec;
use glaze_wm::frame::{self, Palette, TitleState, TITLE_H};
use glaze_wm::wm::WindowManager;
use glaze_wm::{Rect, SnapZone};
use tracing::{debug, info, warn};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE};

use crate::atoms::Atoms;
use crate::client::{self, Client, Kind};
use crate::composite::{self, Comp, Hide, Show};
use crate::keys::{self, KeyMap};
use crate::layer::{self, Keyboard, Layer, LayerSpec, Strut};

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// The user's config, for frame colours until the shell pushes its own.
fn startup_config() -> glaze_common::config::GlazeConfig {
    let path = glaze_common::paths::glaze_config_dir().join("config.toml");
    glaze_common::config::GlazeConfig::load_from(&path).unwrap_or_default()
}

/// An unframed window placed by its own rules: glaze-shell layer windows,
/// EWMH docks, desktop windows and notifications.
#[derive(Debug)]
pub struct Dock {
    pub win: Window,
    pub kind: Kind,
    pub spec: Option<LayerSpec>,
    pub size: (i32, i32),
    pub rect: Rect,
    pub strut: Strut,
    pub mapped: bool,
}

impl Dock {
    pub fn keyboard(&self) -> Keyboard {
        self.spec.as_ref().map_or(Keyboard::None, |s| s.keyboard)
    }

    fn layer(&self) -> Layer {
        match (&self.spec, self.kind) {
            (Some(s), _) => s.layer,
            (None, Kind::Desktop) => Layer::Background,
            (None, Kind::Notification) => Layer::Overlay,
            _ => Layer::Top,
        }
    }
}

/// A move or resize in progress.
#[derive(Debug, Clone)]
pub struct Drag {
    pub id: String,
    pub resize: Option<frame::Edges>,
    pub start: (i32, i32),
    pub start_rect: Rect,
    pub started: bool,
    pub zone: Option<SnapZone>,
}

/// Cursor shapes.
#[derive(Debug, Default, Clone, Copy)]
pub struct Cursors {
    pub normal: u32,
    pub moving: u32,
    pub ns: u32,
    pub ew: u32,
    pub nwse: u32,
    pub nesw: u32,
}

pub struct Glaze {
    pub conn: RustConnection,
    pub root: Window,
    pub root_depth: u8,
    pub screen_size: (i32, i32),
    pub lsb_first: bool,
    pub atoms: Atoms,
    pub check_win: Window,
    pub gc: Gcontext,
    pub wm: WindowManager,
    pub clients: Vec<Client>,
    pub docks: Vec<Dock>,
    pub palette: Palette,
    pub font: Option<FontVec>,
    pub keymap: KeyMap,
    pub cursors: Cursors,
    pub output: Rect,
    pub output_name: String,
    pub drag: Option<Drag>,
    /// Frame button pressed: (frame window, button).
    pub press: Option<(Window, frame::Button)>,
    pub hover: Option<(Window, frame::Button)>,
    pub last_click: Option<(Window, Instant)>,
    pub snap_preview: Option<Window>,
    /// The layer window holding keyboard focus (Start, menus), if any.
    pub layer_focus: Option<Window>,
    pub focused_win: Option<Window>,
    pub stack: Vec<Window>,
    pub time: u32,
    pub running: bool,
    pub locker: Option<Child>,
    pub children: Vec<Child>,
    pub minimize_rects: HashMap<String, Rect>,
    pub ipc_dirty: bool,
    pub ipc_new: Vec<String>,
    pub ipc_last: String,
    pub control: crate::control::Server,
    pub super_tap: Option<u8>,
    pub launcher_key: Option<u8>,
    pub cycling_grab: bool,
    /// The compositor, when the server can composite.
    pub comp: Option<Comp>,
    last_ws: u32,
    last_net: Vec<u8>,
}

impl Glaze {
    /// Connect, become the window manager and adopt existing windows.
    pub fn start(display: Option<&str>) -> Res<Self> {
        let (conn, screen_num) = x11rb::connect(display)?;
        let screen = conn.setup().roots[screen_num].clone();
        let root = screen.root;
        let lsb_first = conn.setup().image_byte_order == ImageOrder::LSB_FIRST;
        let mask = EventMask::SUBSTRUCTURE_REDIRECT
            | EventMask::SUBSTRUCTURE_NOTIFY
            | EventMask::STRUCTURE_NOTIFY
            | EventMask::PROPERTY_CHANGE;
        if conn
            .change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(mask))?
            .check()
            .is_err()
        {
            return Err("another window manager is already running on this display".into());
        }
        let atoms = Atoms::new(&conn)?.reply()?;

        let check_win = conn.generate_id()?;
        conn.create_window(
            0,
            check_win,
            root,
            -1,
            -1,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().override_redirect(1),
        )?;
        let gc = conn.generate_id()?;
        conn.create_gc(gc, root, &CreateGCAux::new().graphics_exposures(0))?;

        let font = frame::load_title_font().map(|(f, path)| {
            info!(%path, "title font");
            f
        });
        if font.is_none() {
            warn!("no title font found; frames draw without titles");
        }
        let cursors = load_cursors(&conn, screen_num)?;
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().cursor(cursors.normal),
        )?;

        let screen_size = (
            screen.width_in_pixels as i32,
            screen.height_in_pixels as i32,
        );
        let output = Rect::new(0, 0, screen_size.0, screen_size.1);
        let mut g = Self {
            conn,
            root,
            root_depth: screen.root_depth,
            screen_size,
            lsb_first,
            atoms,
            check_win,
            gc,
            wm: WindowManager::new(output),
            clients: Vec::new(),
            docks: Vec::new(),
            palette: Palette::for_config(&startup_config(), false),
            font,
            keymap: KeyMap::default(),
            cursors,
            output,
            output_name: "screen".into(),
            drag: None,
            press: None,
            hover: None,
            last_click: None,
            snap_preview: None,
            layer_focus: None,
            focused_win: None,
            stack: Vec::new(),
            time: CURRENT_TIME,
            running: true,
            locker: None,
            children: Vec::new(),
            minimize_rects: HashMap::new(),
            ipc_dirty: true,
            ipc_new: Vec::new(),
            ipc_last: String::new(),
            control: Default::default(),
            super_tap: None,
            launcher_key: None,
            cycling_grab: false,
            comp: None,
            last_ws: 0,
            last_net: Vec::new(),
        };
        g.set_supported()?;
        g.paint_root();
        match Comp::start(&g.conn, screen_num, g.check_win, g.palette.desktop) {
            Ok(c) => {
                info!("compositing on");
                g.comp = Some(c);
            }
            Err(e) => info!(reason = %e, "compositing off"),
        }
        if g.conn
            .extension_information(randr::X11_EXTENSION_NAME)?
            .is_some()
        {
            g.conn.randr_select_input(
                root,
                randr::NotifyMask::SCREEN_CHANGE | randr::NotifyMask::OUTPUT_CHANGE,
            )?;
        }
        g.update_output()?;
        if let Err(e) = keys::enable_detectable_repeat(&g.conn) {
            debug!(%e, "could not enable detectable key repeat");
        }
        g.load_keymap()?;
        g.grab_keys()?;
        g.adopt_existing()?;
        g.apply();
        g.conn.flush()?;
        Ok(g)
    }

    fn set_supported(&self) -> Res<()> {
        let a = &self.atoms;
        let supported = [
            a._NET_SUPPORTED,
            a._NET_SUPPORTING_WM_CHECK,
            a._NET_WM_NAME,
            a._NET_CLIENT_LIST,
            a._NET_CLIENT_LIST_STACKING,
            a._NET_ACTIVE_WINDOW,
            a._NET_NUMBER_OF_DESKTOPS,
            a._NET_CURRENT_DESKTOP,
            a._NET_DESKTOP_NAMES,
            a._NET_DESKTOP_GEOMETRY,
            a._NET_DESKTOP_VIEWPORT,
            a._NET_WM_DESKTOP,
            a._NET_WORKAREA,
            a._NET_FRAME_EXTENTS,
            a._NET_REQUEST_FRAME_EXTENTS,
            a._NET_CLOSE_WINDOW,
            a._NET_WM_MOVERESIZE,
            a._NET_MOVERESIZE_WINDOW,
            a._NET_WM_STRUT,
            a._NET_WM_STRUT_PARTIAL,
            a._NET_WM_ALLOWED_ACTIONS,
            a._NET_WM_STATE,
            a._NET_WM_STATE_MAXIMIZED_VERT,
            a._NET_WM_STATE_MAXIMIZED_HORZ,
            a._NET_WM_STATE_FULLSCREEN,
            a._NET_WM_STATE_HIDDEN,
            a._NET_WM_STATE_FOCUSED,
            a._NET_WM_WINDOW_TYPE,
            a._NET_WM_WINDOW_TYPE_NORMAL,
            a._NET_WM_WINDOW_TYPE_DIALOG,
            a._NET_WM_WINDOW_TYPE_UTILITY,
            a._NET_WM_WINDOW_TYPE_SPLASH,
            a._NET_WM_WINDOW_TYPE_DOCK,
            a._NET_WM_WINDOW_TYPE_DESKTOP,
            a._NET_WM_WINDOW_TYPE_NOTIFICATION,
            a._GLAZE_LAYER,
        ];
        let c = &self.conn;
        c.change_property32(
            PropMode::REPLACE,
            self.root,
            a._NET_SUPPORTED,
            AtomEnum::ATOM,
            &supported,
        )?;
        for w in [self.root, self.check_win] {
            c.change_property32(
                PropMode::REPLACE,
                w,
                a._NET_SUPPORTING_WM_CHECK,
                AtomEnum::WINDOW,
                &[self.check_win],
            )?;
        }
        c.change_property8(
            PropMode::REPLACE,
            self.check_win,
            a._NET_WM_NAME,
            a.UTF8_STRING,
            b"Glaze",
        )?;
        c.change_property32(
            PropMode::REPLACE,
            self.root,
            a._NET_DESKTOP_VIEWPORT,
            AtomEnum::CARDINAL,
            &[0, 0],
        )?;
        Ok(())
    }

    // --- outputs --------------------------------------------------------------

    /// The primary monitor (RandR 1.5 monitors), or the whole screen.
    pub fn update_output(&mut self) -> Res<()> {
        let mut out = Rect::new(0, 0, self.screen_size.0, self.screen_size.1);
        let mut name = "screen".to_owned();
        if let Ok(Ok(r)) = self
            .conn
            .randr_get_monitors(self.root, true)
            .map(|c| c.reply())
        {
            let pick = r.monitors.iter().find(|m| m.primary).or(r.monitors.first());
            if let Some(m) = pick {
                out = Rect::new(m.x as i32, m.y as i32, m.width as i32, m.height as i32);
                name = self.atom_name(m.name);
            }
        }
        if out != self.output || name != self.output_name {
            info!(%name, x = out.x, y = out.y, w = out.w, h = out.h, "output");
        }
        self.output = out;
        self.output_name = name;
        self.relayout_docks();
        Ok(())
    }

    pub fn atom_name(&self, atom: Atom) -> String {
        self.conn
            .get_atom_name(atom)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.name).into_owned())
            .unwrap_or_default()
    }

    /// Outputs in the `wlr-randr --json` shape the Settings app reads.
    pub fn outputs_json(&self) -> serde_json::Value {
        let mut list = Vec::new();
        if let Ok(Ok(r)) = self
            .conn
            .randr_get_monitors(self.root, true)
            .map(|c| c.reply())
        {
            for m in &r.monitors {
                list.push(serde_json::json!({
                    "name": self.atom_name(m.name),
                    "description": "",
                    "enabled": true,
                    "primary": m.primary,
                    "modes": [{"width": m.width, "height": m.height, "refresh": 0.0, "current": true, "preferred": true}],
                    "position": {"x": m.x, "y": m.y},
                    "transform": "normal",
                    "scale": 1.0,
                }));
            }
        }
        serde_json::Value::Array(list)
    }

    // --- keyboard ---------------------------------------------------------------

    pub fn load_keymap(&mut self) -> Res<()> {
        let setup = self.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let r = self
            .conn
            .get_keyboard_mapping(min, max - min + 1)?
            .reply()?;
        self.keymap = KeyMap {
            min_keycode: min,
            per_keycode: r.keysyms_per_keycode,
            syms: r.keysyms,
        };
        Ok(())
    }

    pub fn grab_keys(&self) -> Res<()> {
        let c = &self.conn;
        c.ungrab_key(Grab::ANY, self.root, ModMask::ANY)?;
        for mods in keys::super_grab_mods() {
            for lock in keys::lock_variants() {
                c.grab_key(
                    true,
                    self.root,
                    mods | lock,
                    Grab::ANY,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                )?;
            }
        }
        for (sym, mods) in keys::extra_grabs() {
            for code in self.keymap.keycodes(sym) {
                for lock in keys::lock_variants() {
                    c.grab_key(
                        true,
                        self.root,
                        mods | lock,
                        code,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                    )?;
                }
            }
        }
        Ok(())
    }

    // --- managing windows -------------------------------------------------------

    fn adopt_existing(&mut self) -> Res<()> {
        let tree = self.conn.query_tree(self.root)?.reply()?;
        for win in tree.children {
            if win == self.check_win {
                continue;
            }
            let Ok(Ok(a)) = self.conn.get_window_attributes(win).map(|c| c.reply()) else {
                continue;
            };
            if a.override_redirect || a.map_state != MapState::VIEWABLE {
                continue;
            }
            self.manage(win, true);
        }
        Ok(())
    }

    pub fn client_index(&self, win: Window) -> Option<usize> {
        self.clients.iter().position(|c| c.win == win)
    }

    pub fn client_by_frame(&self, win: Window) -> Option<usize> {
        self.clients
            .iter()
            .position(|c| c.frame == win || c.handle == win)
    }

    pub fn client_by_id(&self, id: &str) -> Option<usize> {
        self.clients.iter().position(|c| c.id == id)
    }

    /// Start managing `win` (from a MapRequest, or at startup when `adopt`).
    pub fn manage(&mut self, win: Window, adopt: bool) {
        if let Err(e) = self.try_manage(win, adopt) {
            debug!(win, %e, "could not manage window");
        }
    }

    fn try_manage(&mut self, win: Window, adopt: bool) -> Res<()> {
        let attrs = self.conn.get_window_attributes(win)?.reply()?;
        if attrs.override_redirect {
            if !adopt {
                self.conn.map_window(win)?;
            }
            return Ok(());
        }
        let geo = self.conn.get_geometry(win)?.reply()?;
        let props = client::read_props(&self.conn, &self.atoms, win);
        if !props.kind.managed() {
            return self.manage_dock(win, props.kind, (geo.width as i32, geo.height as i32));
        }
        let framed = !props.undecorated && props.kind != Kind::Splash;
        let extents = client::read_extents(&self.conn, &self.atoms, win);
        let (cw, ch) = client::clamp_size(&props.hints, geo.width as i32, geo.height as i32);
        let insets = client::insets_for(framed, false, extents);
        let outer = insets.outer(Rect::new(geo.x as i32, geo.y as i32, cw, ch));
        let pinned = props.kind != Kind::Normal || props.hints.fixed();
        let id = self.wm.add_window(
            props.app_id.clone(),
            props.title.clone(),
            (outer.w, outer.h),
            pinned,
        );
        if adopt || props.hints.user_position {
            self.wm.drag_geometry(&id, self.wm.clamp_move(outer));
        } else if let Some(parent) = props.transient_for.and_then(|p| self.client_index(p)) {
            let p = self.wm.get(&self.clients[parent].id).map(|w| w.stacking);
            if let Some(p) = p {
                let r = Rect::new(
                    p.x + (p.w - outer.w) / 2,
                    p.y + (p.h - outer.h) / 2,
                    outer.w,
                    outer.h,
                );
                self.wm.drag_geometry(&id, self.wm.clamp_move(r));
            }
        }

        let c = &self.conn;
        let frame = c.generate_id()?;
        c.create_window(
            COPY_DEPTH_FROM_PARENT,
            frame,
            self.root,
            outer.x as i16,
            outer.y as i16,
            outer.w.max(1) as u16,
            outer.h.max(1) as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &self
                .frame_background()
                .event_mask(
                    EventMask::SUBSTRUCTURE_REDIRECT
                        | EventMask::SUBSTRUCTURE_NOTIFY
                        | EventMask::BUTTON_PRESS
                        | EventMask::BUTTON_RELEASE
                        | EventMask::POINTER_MOTION
                        | EventMask::LEAVE_WINDOW
                        | EventMask::EXPOSURE,
                )
                .cursor(self.cursors.normal),
        )?;
        // Invisible resize band around the frame, stacked right below it.
        let handle = c.generate_id()?;
        c.create_window(
            0,
            handle,
            self.root,
            outer.x as i16,
            outer.y as i16,
            outer.w.max(1) as u16,
            outer.h.max(1) as u16,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().event_mask(
                EventMask::BUTTON_PRESS
                    | EventMask::BUTTON_RELEASE
                    | EventMask::POINTER_MOTION
                    | EventMask::LEAVE_WINDOW,
            ),
        )?;
        c.change_save_set(SetMode::INSERT, win)?;
        c.change_window_attributes(
            win,
            &ChangeWindowAttributesAux::new()
                .event_mask(EventMask::PROPERTY_CHANGE | EventMask::FOCUS_CHANGE)
                .border_pixel(0),
        )?;
        c.configure_window(win, &ConfigureWindowAux::new().border_width(0))?;
        let mut ignore_unmaps = 0;
        if attrs.map_state == MapState::VIEWABLE {
            ignore_unmaps = 1;
        }
        c.reparent_window(win, frame, insets.left as i16, insets.top as i16)?;
        // Click to focus: clicks on the client are held until we focus it.
        for button in [ButtonIndex::M1, ButtonIndex::M2, ButtonIndex::M3] {
            c.grab_button(
                false,
                win,
                EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION,
                GrabMode::SYNC,
                GrabMode::ASYNC,
                NONE,
                NONE,
                button,
                ModMask::ANY,
            )?;
        }
        c.map_window(win)?;
        self.set_wm_state(win, 1)?;
        let fullscreen = props.fullscreen;
        let maximized = props.maximized;
        info!(%id, win, title = %props.title, app_id = ?props.app_id, framed, kind = ?props.kind, "manage");
        self.clients.push(Client {
            id: id.clone(),
            win,
            frame,
            handle,
            props,
            framed,
            extents,
            frame_rect: None,
            client_rect: None,
            mapped: false,
            shown_once: false,
            minimized: false,
            ignore_unmaps,
            painted: None,
            net_state: Vec::new(),
        });
        if fullscreen {
            self.wm.set_fullscreen(&id, true);
        } else if maximized {
            self.wm.set_maximized(&id, true);
        }
        self.wm.focus(&id);
        // A new app gets the keyboard after a desktop or panel click. A menu
        // holding exclusive focus keeps it until the shell dismisses it.
        if self
            .layer_focus
            .and_then(|win| self.dock_index(win))
            .is_some_and(|i| self.docks[i].keyboard() == Keyboard::OnDemand)
        {
            self.layer_focus = None;
        }
        self.ipc_new.push(id);
        self.apply();
        Ok(())
    }

    fn manage_dock(&mut self, win: Window, kind: Kind, size: (i32, i32)) -> Res<()> {
        let spec = self.read_layer(win);
        let mut d = Dock {
            win,
            kind,
            spec,
            size,
            rect: Rect::new(0, 0, size.0, size.1),
            strut: Strut::default(),
            mapped: true,
        };
        d.strut = self.dock_strut(&d);
        let wants_focus = d
            .spec
            .as_ref()
            .is_some_and(|s| s.keyboard == Keyboard::Exclusive);
        if d.spec
            .as_ref()
            .is_some_and(|s| s.keyboard != Keyboard::None)
        {
            // On-demand keyboard: a click focuses it (then goes through).
            self.conn.grab_button(
                false,
                win,
                EventMask::BUTTON_PRESS,
                GrabMode::SYNC,
                GrabMode::ASYNC,
                NONE,
                NONE,
                ButtonIndex::M1,
                ModMask::ANY,
            )?;
        }
        info!(win, ?kind, namespace = ?d.spec.as_ref().map(|s| &s.namespace), "dock");
        self.conn.change_window_attributes(
            win,
            &ChangeWindowAttributesAux::new()
                .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
        )?;
        self.docks.push(d);
        self.relayout_docks();
        self.conn.map_window(win)?;
        if wants_focus {
            self.focus_layer(win);
        }
        self.apply();
        Ok(())
    }

    /// Frames keep their old pixels when compositing (so a closing window
    /// can fade out with its last contents); otherwise they clear to the
    /// border colour.
    fn frame_background(&self) -> CreateWindowAux {
        if self.comp.is_some() {
            CreateWindowAux::new().background_pixmap(NONE)
        } else {
            CreateWindowAux::new().background_pixel(pixel(self.palette.stroke))
        }
    }

    pub fn read_layer(&self, win: Window) -> Option<LayerSpec> {
        let r = self
            .conn
            .get_property(false, win, self.atoms._GLAZE_LAYER, AtomEnum::ANY, 0, 1024)
            .ok()?
            .reply()
            .ok()?;
        LayerSpec::parse(&r.value)
    }

    fn dock_strut(&self, d: &Dock) -> Strut {
        if let Some(s) = &d.spec {
            return s.reserve().unwrap_or_default();
        }
        for atom in [self.atoms._NET_WM_STRUT_PARTIAL, self.atoms._NET_WM_STRUT] {
            if let Ok(Ok(r)) = self
                .conn
                .get_property(false, d.win, atom, AtomEnum::CARDINAL, 0, 12)
                .map(|c| c.reply())
            {
                if let Some(v) = r.value32() {
                    let v: Vec<u32> = v.collect();
                    if v.len() >= 4 {
                        return Strut::from_ewmh(&v, self.screen_size, self.output);
                    }
                }
            }
        }
        Strut::default()
    }

    /// Place layer windows and recompute the work area.
    pub fn relayout_docks(&mut self) {
        let out = self.output;
        for i in 0..self.docks.len() {
            let strut = self.dock_strut(&self.docks[i]);
            let d = &mut self.docks[i];
            d.strut = strut;
            if let Some(spec) = &d.spec {
                let r = spec.place(out, d.size);
                if r != d.rect {
                    d.rect = r;
                    let _ = self.conn.configure_window(
                        d.win,
                        &ConfigureWindowAux::new()
                            .x(r.x)
                            .y(r.y)
                            .width(r.w.max(1) as u32)
                            .height(r.h.max(1) as u32),
                    );
                }
            }
        }
        let struts: Vec<Strut> = self
            .docks
            .iter()
            .filter(|d| d.mapped)
            .map(|d| d.strut)
            .collect();
        let area = layer::work_area(out, &struts);
        if area != self.wm.work_area() || out != self.wm.output() {
            info!(x = area.x, y = area.y, w = area.w, h = area.h, "work area");
            self.wm.set_output(out, area);
        }
    }

    pub fn dock_index(&self, win: Window) -> Option<usize> {
        self.docks.iter().position(|d| d.win == win)
    }

    pub fn remove_dock(&mut self, idx: usize) {
        let d = self.docks.remove(idx);
        if self.layer_focus == Some(d.win) {
            self.layer_focus = None;
        }
        self.relayout_docks();
        self.apply();
    }

    /// A layer window changed its keyboard mode: take or give back focus.
    pub fn layer_keyboard_changed(&mut self, idx: usize) {
        let d = &self.docks[idx];
        if d.mapped && d.keyboard() == Keyboard::Exclusive {
            self.focus_layer(d.win);
        } else if self.layer_focus == Some(d.win) {
            self.layer_focus = None;
        }
    }

    /// Give a layer window (Start, a menu) the keyboard. Glaze's own key
    /// grabs stay active, so Super and Alt+Tab still work.
    pub fn focus_layer(&mut self, win: Window) {
        self.layer_focus = Some(win);
        let _ = self
            .conn
            .set_input_focus(InputFocus::POINTER_ROOT, win, CURRENT_TIME);
        self.focused_win = Some(win);
    }

    /// Stop managing a client. `destroyed`: the window is already gone.
    pub fn unmanage(&mut self, idx: usize, destroyed: bool) {
        let c = self.clients.remove(idx);
        info!(id = %c.id, win = c.win, destroyed, "unmanage");
        self.wm.remove_window(&c.id);
        self.minimize_rects.remove(&c.id);
        if let (Some(comp), true, Some(r)) = (self.comp.as_mut(), c.mapped, c.frame_rect) {
            comp.hide(&self.conn, c.frame, r, Hide::Close);
        }
        let conn = &self.conn;
        if !destroyed {
            let pos = c.client_rect.unwrap_or(Rect::new(0, 0, 1, 1));
            let _ = conn.reparent_window(c.win, self.root, pos.x as i16, pos.y as i16);
            let _ = conn.change_save_set(SetMode::DELETE, c.win);
            let _ = self.set_wm_state(c.win, 0);
            let _ = conn.delete_property(c.win, self.atoms._NET_WM_STATE);
            let _ = conn.delete_property(c.win, self.atoms._NET_WM_DESKTOP);
        }
        let _ = conn.destroy_window(c.frame);
        let _ = conn.destroy_window(c.handle);
        if self.focused_win == Some(c.win) {
            self.focused_win = None;
        }
        if self.drag.as_ref().is_some_and(|d| d.id == c.id) {
            self.end_drag(false);
        }
        self.stack.retain(|w| *w != c.frame && *w != c.handle);
        self.apply();
    }

    pub fn set_wm_state(&self, win: Window, state: u32) -> Res<()> {
        self.conn.change_property32(
            PropMode::REPLACE,
            win,
            self.atoms.WM_STATE,
            self.atoms.WM_STATE,
            &[state, 0],
        )?;
        Ok(())
    }

    /// Ask a client to close (WM_DELETE_WINDOW, or kill it when unsupported).
    pub fn close(&mut self, id: &str) -> bool {
        let Some(i) = self.client_by_id(id) else {
            return false;
        };
        let c = &self.clients[i];
        if c.props.delete {
            let _ = self.send_protocol(c.win, self.atoms.WM_DELETE_WINDOW);
        } else {
            let _ = self.conn.kill_client(c.win);
        }
        true
    }

    pub fn send_protocol(&self, win: Window, protocol: Atom) -> Res<()> {
        let ev = ClientMessageEvent::new(
            32,
            win,
            self.atoms.WM_PROTOCOLS,
            [protocol, self.time, 0, 0, 0],
        );
        self.conn.send_event(false, win, EventMask::NO_EVENT, ev)?;
        Ok(())
    }

    // --- apply ----------------------------------------------------------------

    /// Mirror the window manager's decisions onto X windows.
    pub fn apply(&mut self) {
        let targets = self.wm.targets();
        let focused = self.wm.focused().map(str::to_owned);
        let ws = self.wm.active_workspace();
        let ws_dir = (ws as i32 - self.last_ws as i32).signum();
        self.last_ws = ws;
        let dragging = self
            .drag
            .as_ref()
            .filter(|d| d.started)
            .map(|d| d.id.clone());
        for i in 0..self.clients.len() {
            let id = self.clients[i].id.clone();
            let target = targets.iter().find(|(t, _)| *t == id).map(|(_, r)| *r);
            let m = self.wm.get(&id).cloned();
            match target {
                Some(outer) => {
                    let fullscreen = m.as_ref().is_some_and(|w| w.fullscreen);
                    let before = self.clients[i].frame_rect;
                    let was_mapped = self.clients[i].mapped;
                    self.place_client(i, outer, fullscreen);
                    let after = self.clients[i].frame_rect.unwrap_or(outer);
                    if let Some(comp) = self.comp.as_mut() {
                        let c = &self.clients[i];
                        if !was_mapped {
                            let how = if !c.shown_once {
                                Show::Open
                            } else if ws_dir != 0 && !c.minimized {
                                Show::Slide(ws_dir)
                            } else {
                                let from =
                                    self.minimize_rects.get(&id).copied().unwrap_or_else(|| {
                                        composite::default_minimize_target(after, self.output)
                                    });
                                Show::Restore(from)
                            };
                            comp.show(&self.conn, c.frame, after, how);
                        } else if before.is_some_and(|b| b != after)
                            && dragging.as_deref() != Some(id.as_str())
                        {
                            comp.glide(c.frame, before.unwrap_or(after), after);
                        }
                    }
                    if !self.clients[i].mapped {
                        let c = &mut self.clients[i];
                        c.mapped = true;
                        c.shown_once = true;
                        c.minimized = false;
                        let _ = self.conn.map_window(c.handle);
                        let _ = self.conn.map_window(c.frame);
                        let win = c.win;
                        let _ = self.set_wm_state(win, 1);
                    }
                    self.paint_title(i);
                }
                None => {
                    if self.clients[i].mapped {
                        let minimized = m.as_ref().is_some_and(|w| w.minimized);
                        if let (Some(comp), Some(r)) =
                            (self.comp.as_mut(), self.clients[i].frame_rect)
                        {
                            let how = if minimized {
                                let to =
                                    self.minimize_rects.get(&id).copied().unwrap_or_else(|| {
                                        composite::default_minimize_target(r, self.output)
                                    });
                                Some(Hide::Minimize(to))
                            } else if ws_dir != 0 {
                                Some(Hide::Slide(ws_dir))
                            } else {
                                None
                            };
                            if let Some(how) = how {
                                comp.hide(&self.conn, self.clients[i].frame, r, how);
                            }
                        }
                        let c = &mut self.clients[i];
                        c.minimized = minimized;
                        c.mapped = false;
                        let _ = self.conn.unmap_window(c.frame);
                        let _ = self.conn.unmap_window(c.handle);
                        let (win, minimized) = (c.win, m.as_ref().is_some_and(|w| w.minimized));
                        let _ = self.set_wm_state(win, if minimized { 3 } else { 1 });
                    }
                }
            }
            self.write_net_state(i, focused.as_deref() == Some(id.as_str()));
        }
        self.restack(&targets, focused.as_deref());
        self.sync_focus(focused.as_deref());
        self.write_root_props();
        self.ipc_dirty = true;
    }

    fn place_client(&mut self, i: usize, outer: Rect, fullscreen: bool) {
        let (framed, extents, fixed) = {
            let c = &self.clients[i];
            (c.framed, c.extents, c.props.hints.fixed())
        };
        let maximized = self
            .wm
            .get(&self.clients[i].id)
            .is_some_and(|w| w.maximized || w.snapped.is_some());
        let insets = client::insets_for(framed, fullscreen, extents);
        let crect = insets.client(outer);
        let decorated = framed && !fullscreen;
        let frame_rect = if decorated { outer } else { crect };
        let band = client::grab_band(decorated, !fixed, maximized, fullscreen);
        let c = &mut self.clients[i];
        let conn = &self.conn;
        if c.frame_rect != Some(frame_rect) {
            let _ = conn.configure_window(
                c.frame,
                &ConfigureWindowAux::new()
                    .x(frame_rect.x)
                    .y(frame_rect.y)
                    .width(frame_rect.w.max(1) as u32)
                    .height(frame_rect.h.max(1) as u32),
            );
            let _ = conn.configure_window(
                c.handle,
                &ConfigureWindowAux::new()
                    .x(frame_rect.x - band)
                    .y(frame_rect.y - band)
                    .width((frame_rect.w + 2 * band).max(1) as u32)
                    .height((frame_rect.h + 2 * band).max(1) as u32),
            );
            if c.frame_rect.map(|r| (r.w, r.h)) != Some((frame_rect.w, frame_rect.h)) {
                c.painted = None;
            }
            c.frame_rect = Some(frame_rect);
        }
        if c.client_rect != Some(crect) {
            let _ = conn.configure_window(
                c.win,
                &ConfigureWindowAux::new()
                    .x(crect.x - frame_rect.x)
                    .y(crect.y - frame_rect.y)
                    .width(crect.w.max(1) as u32)
                    .height(crect.h.max(1) as u32),
            );
            c.client_rect = Some(crect);
            let (win, r) = (c.win, crect);
            let _ = conn.change_property32(
                PropMode::REPLACE,
                win,
                self.atoms._NET_FRAME_EXTENTS,
                AtomEnum::CARDINAL,
                &[
                    insets.left.max(0) as u32,
                    insets.right.max(0) as u32,
                    insets.top.max(0) as u32,
                    insets.bottom.max(0) as u32,
                ],
            );
            self.send_configure_notify(win, r);
        }
    }

    /// ICCCM 4.1.5: tell the client where it is in root coordinates.
    pub fn send_configure_notify(&self, win: Window, r: Rect) {
        let ev = ConfigureNotifyEvent {
            response_type: CONFIGURE_NOTIFY_EVENT,
            sequence: 0,
            event: win,
            window: win,
            above_sibling: NONE,
            x: r.x as i16,
            y: r.y as i16,
            width: r.w.max(1) as u16,
            height: r.h.max(1) as u16,
            border_width: 0,
            override_redirect: false,
        };
        let _ = self
            .conn
            .send_event(false, win, EventMask::STRUCTURE_NOTIFY, ev);
    }

    fn restack(&mut self, targets: &[(String, Rect)], focused: Option<&str>) {
        // Top to bottom: overlay docks, a focused fullscreen window, top docks,
        // normal windows (wm order), bottom docks, background docks.
        let mut order: Vec<Window> = Vec::new();
        let docks_in = |l: Layer| -> Vec<Window> {
            self.docks
                .iter()
                .filter(|d| d.mapped && d.layer() == l)
                .map(|d| d.win)
                .collect()
        };
        order.extend(docks_in(Layer::Overlay));
        let fs_focused = focused
            .and_then(|f| self.wm.get(f))
            .filter(|w| w.fullscreen)
            .map(|w| w.id.clone());
        let push_client = |order: &mut Vec<Window>, id: &str| {
            if let Some(c) = self.clients.iter().find(|c| c.id == id) {
                order.push(c.frame);
                order.push(c.handle);
            }
        };
        if let Some(id) = &fs_focused {
            push_client(&mut order, id);
        }
        if let Some(p) = self.snap_preview {
            order.push(p);
        }
        order.extend(docks_in(Layer::Top));
        let mut normal: Vec<&str> = targets.iter().map(|(id, _)| id.as_str()).collect();
        normal.reverse();
        for id in normal {
            if fs_focused.as_deref() != Some(id) {
                push_client(&mut order, id);
            }
        }
        order.extend(docks_in(Layer::Bottom));
        order.extend(docks_in(Layer::Background));
        // During a drag the preview sits right under the dragged window.
        if let (Some(p), Some(d)) = (self.snap_preview, self.drag.as_ref()) {
            if let Some(c) = self.clients.iter().find(|c| c.id == d.id) {
                order.retain(|w| *w != p);
                if let Some(pos) = order.iter().position(|w| *w == c.handle) {
                    order.insert(pos + 1, p);
                }
            }
        }
        if order == self.stack {
            return;
        }
        let mut prev: Option<Window> = None;
        for &w in &order {
            let aux = match prev {
                None => ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                Some(p) => ConfigureWindowAux::new()
                    .sibling(p)
                    .stack_mode(StackMode::BELOW),
            };
            let _ = self.conn.configure_window(w, &aux);
            prev = Some(w);
        }
        self.stack = order;
        self.raise_popups();
    }

    /// Menus, tooltips and popovers are override-redirect windows the
    /// clients stack themselves; a restack must never bury them under a
    /// frame (GTK's Start menu showed up under the terminal).
    fn raise_popups(&self) {
        let Ok(Ok(tree)) = self.conn.query_tree(self.root).map(|c| c.reply()) else {
            return;
        };
        let cookies: Vec<_> = tree
            .children
            .iter()
            .filter(|w| Some(**w) != self.snap_preview && **w != self.check_win)
            .filter_map(|w| self.conn.get_window_attributes(*w).ok().map(|c| (*w, c)))
            .collect();
        for (w, c) in cookies {
            if let Ok(a) = c.reply() {
                if a.override_redirect && a.map_state == MapState::VIEWABLE {
                    let _ = self.conn.configure_window(
                        w,
                        &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                    );
                }
            }
        }
    }

    fn sync_focus(&mut self, focused: Option<&str>) {
        if self.layer_focus.is_some() {
            return;
        }
        let target = focused.and_then(|id| self.clients.iter().find(|c| c.id == id && c.mapped));
        let win = target.map_or(self.root, |c| c.win);
        if Some(win) == self.focused_win {
            return;
        }
        match target {
            Some(c) => {
                if c.props.input {
                    let _ =
                        self.conn
                            .set_input_focus(InputFocus::POINTER_ROOT, c.win, CURRENT_TIME);
                }
                if c.props.take_focus {
                    let _ = self.send_protocol(c.win, self.atoms.WM_TAKE_FOCUS);
                }
            }
            None => {
                let _ = self
                    .conn
                    .set_input_focus(InputFocus::POINTER_ROOT, win, CURRENT_TIME);
            }
        }
        self.focused_win = Some(win);
    }

    fn write_net_state(&mut self, i: usize, focused: bool) {
        let a = &self.atoms;
        let Some(m) = self.wm.get(&self.clients[i].id) else {
            return;
        };
        let mut st = Vec::new();
        if m.maximized {
            st.push(a._NET_WM_STATE_MAXIMIZED_VERT);
            st.push(a._NET_WM_STATE_MAXIMIZED_HORZ);
        }
        if m.fullscreen {
            st.push(a._NET_WM_STATE_FULLSCREEN);
        }
        if !self.clients[i].mapped {
            st.push(a._NET_WM_STATE_HIDDEN);
        }
        if focused {
            st.push(a._NET_WM_STATE_FOCUSED);
        }
        let desktop = m.workspace;
        let c = &mut self.clients[i];
        if c.net_state != st {
            let _ = self.conn.change_property32(
                PropMode::REPLACE,
                c.win,
                a._NET_WM_STATE,
                AtomEnum::ATOM,
                &st,
            );
            let _ = self.conn.change_property32(
                PropMode::REPLACE,
                c.win,
                a._NET_WM_DESKTOP,
                AtomEnum::CARDINAL,
                &[desktop],
            );
            let actions = [
                a._NET_WM_ACTION_MOVE,
                a._NET_WM_ACTION_RESIZE,
                a._NET_WM_ACTION_MINIMIZE,
                a._NET_WM_ACTION_MAXIMIZE_HORZ,
                a._NET_WM_ACTION_MAXIMIZE_VERT,
                a._NET_WM_ACTION_FULLSCREEN,
                a._NET_WM_ACTION_CHANGE_DESKTOP,
                a._NET_WM_ACTION_CLOSE,
            ];
            let _ = self.conn.change_property32(
                PropMode::REPLACE,
                c.win,
                a._NET_WM_ALLOWED_ACTIONS,
                AtomEnum::ATOM,
                &actions,
            );
            c.net_state = st;
        }
    }

    fn write_root_props(&mut self) {
        let a = &self.atoms;
        let list: Vec<u32> = self.clients.iter().map(|c| c.win).collect();
        let stacking: Vec<u32> = self
            .wm
            .windows()
            .iter()
            .filter_map(|w| self.clients.iter().find(|c| c.id == w.id).map(|c| c.win))
            .collect();
        let active = self
            .wm
            .focused()
            .and_then(|id| self.clients.iter().find(|c| c.id == id))
            .map(|c| c.win)
            .unwrap_or(0);
        let n = self.wm.workspace_count();
        let wa = self.wm.work_area();
        let workarea: Vec<u32> = (0..n)
            .flat_map(|_| [wa.x as u32, wa.y as u32, wa.w as u32, wa.h as u32])
            .collect();
        let names: Vec<u8> = (1..=n)
            .flat_map(|i| format!("{i}\0").into_bytes())
            .collect();
        // Only write when something changed (cheap fingerprint).
        let mut key = Vec::new();
        for v in list.iter().chain(&stacking).chain(&workarea) {
            key.extend_from_slice(&v.to_le_bytes());
        }
        key.extend_from_slice(&[active as u8, n as u8, self.wm.active_workspace() as u8]);
        key.extend_from_slice(&active.to_le_bytes());
        if key == self.last_net {
            return;
        }
        self.last_net = key;
        let c = &self.conn;
        let r = self.root;
        let _ = c.change_property32(
            PropMode::REPLACE,
            r,
            a._NET_CLIENT_LIST,
            AtomEnum::WINDOW,
            &list,
        );
        let _ = c.change_property32(
            PropMode::REPLACE,
            r,
            a._NET_CLIENT_LIST_STACKING,
            AtomEnum::WINDOW,
            &stacking,
        );
        let _ = c.change_property32(
            PropMode::REPLACE,
            r,
            a._NET_ACTIVE_WINDOW,
            AtomEnum::WINDOW,
            &[active],
        );
        let _ = c.change_property32(
            PropMode::REPLACE,
            r,
            a._NET_NUMBER_OF_DESKTOPS,
            AtomEnum::CARDINAL,
            &[n],
        );
        let _ = c.change_property32(
            PropMode::REPLACE,
            r,
            a._NET_CURRENT_DESKTOP,
            AtomEnum::CARDINAL,
            &[self.wm.active_workspace()],
        );
        let _ = c.change_property32(
            PropMode::REPLACE,
            r,
            a._NET_WORKAREA,
            AtomEnum::CARDINAL,
            &workarea,
        );
        let _ = c.change_property32(
            PropMode::REPLACE,
            r,
            a._NET_DESKTOP_GEOMETRY,
            AtomEnum::CARDINAL,
            &[self.screen_size.0 as u32, self.screen_size.1 as u32],
        );
        let _ = c.change_property8(
            PropMode::REPLACE,
            r,
            a._NET_DESKTOP_NAMES,
            a.UTF8_STRING,
            &names,
        );
    }

    // --- painting ---------------------------------------------------------------

    /// Repaint a title bar if its look changed.
    pub fn paint_title(&mut self, i: usize) {
        let c = &self.clients[i];
        let Some(fr) = c.frame_rect else {
            return;
        };
        let Some(m) = self.wm.get(&c.id) else {
            return;
        };
        if !c.framed || m.fullscreen || !matches!(self.root_depth, 24 | 32) {
            return;
        }
        let state = TitleState {
            width: fr.w,
            title: c.props.title.clone(),
            focused: self.wm.focused() == Some(c.id.as_str()),
            hovered: self.hover.filter(|(w, _)| *w == c.frame).map(|(_, b)| b),
            pressed: self.press.filter(|(w, _)| *w == c.frame).map(|(_, b)| b),
            maximized: m.maximized,
        };
        if c.painted.as_ref() == Some(&state) {
            return;
        }
        // Hairline border on the sides and bottom (the frame background may be
        // None when compositing, so it is drawn rather than inherited).
        let stroke = pixel(self.palette.stroke);
        let _ = self
            .conn
            .change_gc(self.gc, &ChangeGCAux::new().foreground(stroke));
        let b = frame::BORDER as u16;
        let _ = self.conn.poly_fill_rectangle(
            c.frame,
            self.gc,
            &[
                Rectangle {
                    x: 0,
                    y: 0,
                    width: b,
                    height: fr.h as u16,
                },
                Rectangle {
                    x: (fr.w - frame::BORDER) as i16,
                    y: 0,
                    width: b,
                    height: fr.h as u16,
                },
                Rectangle {
                    x: 0,
                    y: (fr.h - frame::BORDER) as i16,
                    width: fr.w as u16,
                    height: b,
                },
            ],
        );
        let canvas = frame::paint_title_bar(&state, &self.palette, self.font.as_ref());
        let bg = if state.focused {
            self.palette.title_bg
        } else {
            self.palette.title_bg_inactive
        };
        let data = flatten(&canvas.data, bg, self.lsb_first);
        let frame = c.frame;
        let w = canvas.width as usize;
        let rows_per = (200_000 / (w * 4)).max(1);
        let mut y = 0usize;
        while y < canvas.height as usize {
            let rows = rows_per.min(canvas.height as usize - y);
            let chunk = &data[y * w * 4..(y + rows) * w * 4];
            let _ = self.conn.put_image(
                ImageFormat::Z_PIXMAP,
                frame,
                self.gc,
                w as u16,
                rows as u16,
                0,
                y as i16,
                0,
                self.root_depth,
                chunk,
            );
            y += rows;
        }
        self.clients[i].painted = Some(state);
    }

    pub fn repaint_all(&mut self) {
        for i in 0..self.clients.len() {
            self.clients[i].painted = None;
            if self.clients[i].mapped {
                self.paint_title(i);
            }
        }
    }

    /// Desktop colour behind everything when no wallpaper client runs.
    pub fn paint_root(&self) {
        let _ = self.conn.change_window_attributes(
            self.root,
            &ChangeWindowAttributesAux::new().background_pixel(pixel(self.palette.desktop)),
        );
        let _ = self.conn.clear_area(false, self.root, 0, 0, 0, 0);
    }

    pub fn set_palette(&mut self, p: Palette) {
        self.palette = p;
        self.paint_root();
        if let Some(c) = self.comp.as_mut() {
            c.set_desktop(self.palette.desktop);
        }
        for c in &self.clients {
            if self.comp.is_none() {
                let _ = self.conn.change_window_attributes(
                    c.frame,
                    &ChangeWindowAttributesAux::new().background_pixel(pixel(self.palette.stroke)),
                );
            }
            let _ = self.conn.clear_area(true, c.frame, 0, TITLE_H as i16, 0, 0);
        }
        self.repaint_all();
    }

    // --- actions ----------------------------------------------------------------

    pub fn activate(&mut self, id: &str) -> bool {
        if self.client_by_id(id).is_none() || !self.wm.focus(id) {
            return false;
        }
        self.layer_focus = None;
        self.focused_win = None;
        self.apply();
        true
    }

    pub fn spawn(&mut self, command: &str) {
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c").arg(command);
        cmd.env("XDG_SESSION_TYPE", "x11");
        cmd.env("XDG_CURRENT_DESKTOP", "Glaze");
        cmd.env_remove("WAYLAND_DISPLAY");
        if let Some(p) = &self.control.path {
            cmd.env(glaze_wm::control::SOCKET_ENV, p);
        }
        match cmd.spawn() {
            Ok(child) => {
                info!(command, pid = child.id(), "spawned");
                self.children.push(child);
            }
            Err(e) => warn!(command, %e, "spawn failed"),
        }
    }

    /// Start xsecurelock unless it is already running.
    pub fn start_locker(&mut self) {
        if self.locker.is_some() {
            return;
        }
        let cmd = std::env::var("GLAZE_X11_LOCKER").unwrap_or_else(|_| "xsecurelock".into());
        let mut c = std::process::Command::new(&cmd);
        c.env("XSECURELOCK_SAVER", "saver_blank")
            .env("XSECURELOCK_SHOW_USERNAME", "1")
            .env("XSECURELOCK_SHOW_HOSTNAME", "0")
            .env("XSECURELOCK_BACKGROUND_COLOR", hex(self.palette.desktop))
            .env(
                "XSECURELOCK_AUTH_BACKGROUND_COLOR",
                hex(self.palette.desktop),
            )
            .env("XSECURELOCK_AUTH_FOREGROUND_COLOR", hex(self.palette.text))
            .env("XSECURELOCK_FONT", "Noto Sans:size=14");
        match c.spawn() {
            Ok(child) => {
                info!(locker = %cmd, pid = child.id(), "locked");
                self.locker = Some(child);
                self.ipc_dirty = true;
            }
            Err(e) => warn!(locker = %cmd, %e, "could not start the screen locker"),
        }
    }

    /// Reap finished children; returns true when the locker exited.
    pub fn reap(&mut self) -> bool {
        self.children
            .retain_mut(|c| !matches!(c.try_wait(), Ok(Some(_))));
        if let Some(l) = &mut self.locker {
            if let Ok(Some(status)) = l.try_wait() {
                info!(?status, "unlocked");
                self.locker = None;
                return true;
            }
        }
        false
    }

    /// Put every client back on the root window so it survives us.
    pub fn shutdown(&mut self) {
        if let Some(c) = self.comp.take() {
            c.stop(&self.conn, self.root);
        }
        for c in &self.clients {
            let pos = c.client_rect.unwrap_or(Rect::new(0, 0, 1, 1));
            let _ = self
                .conn
                .reparent_window(c.win, self.root, pos.x as i16, pos.y as i16);
            let _ = self.conn.map_window(c.win);
            let _ = self.conn.change_save_set(SetMode::DELETE, c.win);
            let _ = self.conn.destroy_window(c.frame);
            let _ = self.conn.destroy_window(c.handle);
        }
        let _ = self
            .conn
            .delete_property(self.root, self.atoms._NET_SUPPORTING_WM_CHECK);
        let _ = self.conn.flush();
        self.control.remove_socket();
    }
}

/// Composite premultiplied BGRA over an opaque colour, giving BGRX bytes in
/// the server's byte order.
pub fn flatten(src: &[u8], bg: frame::Rgba, lsb_first: bool) -> Vec<u8> {
    let (br, bgc, bb) = (bg.r * 255.0, bg.g * 255.0, bg.b * 255.0);
    let mut out = Vec::with_capacity(src.len());
    for px in src.as_chunks::<4>().0 {
        let a = px[3] as f32 / 255.0;
        let b = (px[0] as f32 + bb * (1.0 - a)).round().min(255.0) as u8;
        let g = (px[1] as f32 + bgc * (1.0 - a)).round().min(255.0) as u8;
        let r = (px[2] as f32 + br * (1.0 - a)).round().min(255.0) as u8;
        if lsb_first {
            out.extend_from_slice(&[b, g, r, 0xff]);
        } else {
            out.extend_from_slice(&[0xff, r, g, b]);
        }
    }
    out
}

/// A 24-bit TrueColor pixel value.
pub fn pixel(c: frame::Rgba) -> u32 {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (ch(c.r) << 16) | (ch(c.g) << 8) | ch(c.b)
}

fn hex(c: frame::Rgba) -> String {
    format!("#{:06x}", pixel(c))
}

fn load_cursors(conn: &RustConnection, screen: usize) -> Res<Cursors> {
    let db = x11rb::resource_manager::new_from_default(conn)?;
    let handle = x11rb::cursor::Handle::new(conn, screen, &db)?.reply()?;
    let load = |names: &[&str]| -> u32 {
        names
            .iter()
            .find_map(|n| handle.load_cursor(conn, n).ok().filter(|c| *c != 0))
            .unwrap_or(0)
    };
    Ok(Cursors {
        normal: load(&["left_ptr", "default"]),
        moving: load(&["fleur", "move", "grabbing"]),
        ns: load(&["sb_v_double_arrow", "ns-resize"]),
        ew: load(&["sb_h_double_arrow", "ew-resize"]),
        nwse: load(&["bottom_right_corner", "nwse-resize"]),
        nesw: load(&["bottom_left_corner", "nesw-resize"]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatten_blends_over_background() {
        // A fully transparent pixel becomes the background; opaque stays.
        let bg = frame::Rgba::hex(0x102030);
        let out = flatten(&[0, 0, 0, 0, 10, 20, 30, 255], bg, true);
        assert_eq!(&out[..4], &[0x30, 0x20, 0x10, 0xff]);
        assert_eq!(&out[4..], &[10, 20, 30, 0xff]);
        assert_eq!(pixel(bg), 0x102030);
    }
}
