//! End-to-end checks against a real X server (Xvfb). Skipped when Xvfb is
//! not installed. Input is driven with xdotool (XTEST) when it is present.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, NONE};

const W: i32 = 1280;
const H: i32 = 800;
const TITLE_H: i32 = 28;
const BORDER: i32 = 1;

static NEXT: AtomicU32 = AtomicU32::new(0);

fn have(bin: &str) -> bool {
    Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {bin}"))
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    panic!("timed out waiting for {what}");
}

struct X {
    display: String,
    xvfb: Child,
    wm: Option<Child>,
    sock: PathBuf,
    dir: PathBuf,
    conn: RustConnection,
    root: Window,
}

impl Drop for X {
    fn drop(&mut self) {
        if let Some(wm) = &mut self.wm {
            let _ = wm.kill();
            let _ = wm.wait();
        }
        // SIGTERM, so Xvfb removes its /tmp/.X<n>-lock and socket (SIGKILL
        // left hundreds of stale locks that later runs collided with).
        unsafe { libc::kill(self.xvfb.id() as i32, libc::SIGTERM) };
        if self.xvfb.wait().is_err() {
            let _ = self.xvfb.kill();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn atom(conn: &RustConnection, name: &str) -> Atom {
    conn.intern_atom(false, name.as_bytes())
        .unwrap()
        .reply()
        .unwrap()
        .atom
}

impl X {
    /// Start Xvfb only (call `start_wm` after setting up windows).
    fn new() -> Option<X> {
        if !have("Xvfb") {
            eprintln!("Xvfb not installed: skipping");
            return None;
        }
        // A free display: skip numbers another server (or a stale lock) holds.
        let n = loop {
            let n = 40 + (std::process::id() % 300) * 16 + NEXT.fetch_add(1, Ordering::SeqCst);
            if !std::path::Path::new(&format!("/tmp/.X{n}-lock")).exists() {
                break n;
            }
        };
        let display = format!(":{n}");
        let dir = std::env::temp_dir().join(format!("glaze-x11-test-{n}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let xvfb = Command::new("Xvfb")
            .args([
                &display,
                "-screen",
                "0",
                &format!("{W}x{H}x24"),
                "-nolisten",
                "tcp",
            ])
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let t = Instant::now();
        let conn = loop {
            if let Ok((c, _)) = x11rb::connect(Some(&display)) {
                break c;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "Xvfb did not start");
            std::thread::sleep(Duration::from_millis(50));
        };
        let root = conn.setup().roots[0].root;
        Some(X {
            display,
            xvfb,
            wm: None,
            sock: dir.join("compositor.sock"),
            dir,
            conn,
            root,
        })
    }

    fn start_wm(&mut self) {
        self.start_wm_with_terminal(None);
    }

    fn start_wm_with_terminal(&mut self, terminal: Option<&str>) {
        let log = std::fs::File::create(self.dir.join("wm.log")).unwrap();
        let mut wm = Command::new(env!("CARGO_BIN_EXE_glaze-x11"));
        match terminal {
            Some(command) => wm.env("TERMINAL", command),
            None => wm.env_remove("TERMINAL"),
        };
        let wm = wm
            .env("DISPLAY", &self.display)
            .env("GLAZE_COMPOSITOR_SOCKET", &self.sock)
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("GLAZE_LOG", "debug")
            .env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(self.dir.clone())
                        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
                )
                .unwrap(),
            )
            .stderr(log)
            .spawn()
            .unwrap();
        self.wm = Some(wm);
        let sock = self.sock.clone();
        wait_until("control socket", || UnixStream::connect(&sock).is_ok());
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("wm.log")).unwrap_or_default()
    }

    fn wm_alive(&mut self) -> bool {
        self.wm
            .as_mut()
            .is_some_and(|w| w.try_wait().unwrap().is_none())
    }

    /// A plain client window: `WM_DELETE_WINDOW`, a title, mapped.
    fn window(&self, w: u16, h: u16, title: &str) -> Window {
        let c = &self.conn;
        let win = c.generate_id().unwrap();
        c.create_window(
            COPY_DEPTH_FROM_PARENT,
            win,
            self.root,
            10,
            10,
            w,
            h,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new()
                .background_pixel(0x336699)
                .event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::PROPERTY_CHANGE),
        )
        .unwrap();
        let protocols = atom(c, "WM_PROTOCOLS");
        let delete = atom(c, "WM_DELETE_WINDOW");
        c.change_property32(PropMode::REPLACE, win, protocols, AtomEnum::ATOM, &[delete])
            .unwrap();
        c.change_property8(
            PropMode::REPLACE,
            win,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            title.as_bytes(),
        )
        .unwrap();
        c.change_property8(
            PropMode::REPLACE,
            win,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"test\0Test\0",
        )
        .unwrap();
        win
    }

    fn map(&self, win: Window) {
        self.conn.map_window(win).unwrap();
        self.conn.flush().unwrap();
    }

    fn root_prop(&self, name: &str) -> Vec<u32> {
        self.prop(self.root, name)
    }

    fn prop(&self, win: Window, name: &str) -> Vec<u32> {
        let a = atom(&self.conn, name);
        self.conn
            .get_property(false, win, a, AtomEnum::ANY, 0, 1024)
            .unwrap()
            .reply()
            .map(|r| r.value32().map(|v| v.collect()).unwrap_or_default())
            .unwrap_or_default()
    }

    fn parent(&self, win: Window) -> Window {
        self.conn.query_tree(win).unwrap().reply().unwrap().parent
    }

    /// Absolute rect of a window (x, y, w, h).
    fn rect(&self, win: Window) -> (i32, i32, i32, i32) {
        let g = self.conn.get_geometry(win).unwrap().reply().unwrap();
        let t = self
            .conn
            .translate_coordinates(win, self.root, 0, 0)
            .unwrap()
            .reply()
            .unwrap();
        (
            t.dst_x as i32,
            t.dst_y as i32,
            g.width as i32,
            g.height as i32,
        )
    }

    fn xdotool(&self, args: &[&str]) {
        let ok = Command::new("xdotool")
            .args(args)
            .env("DISPLAY", &self.display)
            .status()
            .unwrap()
            .success();
        assert!(ok, "xdotool {args:?}");
        std::thread::sleep(Duration::from_millis(80));
    }

    fn request(&self, line: &str) -> serde_json::Value {
        let mut s = UnixStream::connect(&self.sock).unwrap();
        s.write_all(format!("{line}\n").as_bytes()).unwrap();
        let mut out = String::new();
        BufReader::new(s).read_line(&mut out).unwrap();
        serde_json::from_str(&out).unwrap()
    }

    fn managed(&self, win: Window) -> bool {
        self.root_prop("_NET_CLIENT_LIST").contains(&win)
    }

    fn input_focus(&self) -> Window {
        self.conn.get_input_focus().unwrap().reply().unwrap().focus
    }

    fn set_layer_keyboard(&self, win: Window, keyboard: &str) {
        let spec = serde_json::json!({"namespace": "test-panel", "keyboard": keyboard});
        self.conn
            .change_property8(
                PropMode::REPLACE,
                win,
                atom(&self.conn, "_GLAZE_LAYER"),
                AtomEnum::STRING,
                spec.to_string().as_bytes(),
            )
            .unwrap();
        self.conn.flush().unwrap();
    }

    fn mock_program(&self, name: &str, script: &str) {
        let path = self.dir.join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[test]
fn frames_adoption_focus_and_client_list() {
    let Some(mut x) = X::new() else { return };
    // A window that exists before the window manager starts.
    let early = x.window(300, 200, "early");
    x.map(early);
    x.start_wm();
    let a = x.window(400, 300, "first");
    x.map(a);
    let b = x.window(500, 350, "second");
    x.map(b);
    wait_until("three managed windows", || {
        let l = x.root_prop("_NET_CLIENT_LIST");
        [early, a, b].iter().all(|w| l.contains(w))
    });
    for (win, w, h) in [(early, 300, 200), (a, 400, 300), (b, 500, 350)] {
        let frame = x.parent(win);
        assert_ne!(frame, x.root, "window {win} was not reparented");
        let (_, _, fw, fh) = x.rect(frame);
        assert_eq!(
            (fw, fh),
            (w + 2 * BORDER, h + TITLE_H + BORDER),
            "frame size"
        );
        let (cx, cy, _, _) = x.rect(win);
        let (fx, fy, _, _) = x.rect(frame);
        assert_eq!(
            (cx - fx, cy - fy),
            (BORDER, TITLE_H),
            "client offset in frame"
        );
        assert_eq!(x.prop(win, "WM_STATE").first(), Some(&1));
    }
    wait_until("newest focused", || {
        x.root_prop("_NET_ACTIVE_WINDOW") == vec![b]
    });
    assert_eq!(x.root_prop("_NET_NUMBER_OF_DESKTOPS"), vec![4]);
    let list = x.request(r#"{"kind":"list-windows"}"#);
    let n = list.to_string().matches("\"title\"").count();
    assert_eq!(n, 3, "control socket lists the windows: {list}");
    assert!(x.wm_alive());
}

#[test]
fn destroy_and_withdraw_do_not_hurt_the_wm() {
    let Some(mut x) = X::new() else { return };
    x.start_wm();
    let a = x.window(300, 200, "a");
    x.map(a);
    let b = x.window(300, 200, "b");
    x.map(b);
    wait_until("managed", || x.managed(a) && x.managed(b));
    x.conn.destroy_window(a).unwrap();
    x.conn.unmap_window(b).unwrap();
    x.conn.flush().unwrap();
    wait_until("both gone from the list", || !x.managed(a) && !x.managed(b));
    // Withdrawn: back on the root, WM_STATE withdrawn.
    assert_eq!(x.parent(b), x.root);
    assert_eq!(x.prop(b, "WM_STATE").first(), Some(&0));
    assert!(x.wm_alive(), "{}", x.log());
}

#[test]
fn csd_windows_get_no_frame_and_snap_by_their_visible_edges() {
    let Some(mut x) = X::new() else { return };
    if !have("xdotool") {
        eprintln!("xdotool not installed: skipping");
        return;
    }
    x.start_wm();
    let w = x.window(600, 400, "csd");
    let motif = atom(&x.conn, "_MOTIF_WM_HINTS");
    x.conn
        .change_property32(PropMode::REPLACE, w, motif, motif, &[2, 0, 0, 0, 0])
        .unwrap();
    let ext = atom(&x.conn, "_GTK_FRAME_EXTENTS");
    x.conn
        .change_property32(
            PropMode::REPLACE,
            w,
            ext,
            AtomEnum::CARDINAL,
            &[20, 20, 10, 30],
        )
        .unwrap();
    x.map(w);
    wait_until("managed", || x.managed(w));
    let frame = x.parent(w);
    let (_, _, fw, fh) = x.rect(frame);
    assert_eq!((fw, fh), (600, 400), "no Glaze frame on a CSD window");
    x.xdotool(&["key", "super+Left"]);
    // Left half of the screen (8 px gaps), extended by the shadow extents.
    wait_until("snapped left", || {
        let (cx, _, cw, _) = x.rect(w);
        cx + 20 <= 16 && cw - 40 <= W / 2 && cw - 40 > W / 2 - 40
    });
}

#[test]
fn keys_buttons_and_dragging() {
    let Some(mut x) = X::new() else { return };
    if !have("xdotool") {
        eprintln!("xdotool not installed: skipping");
        return;
    }
    x.start_wm();
    let w = x.window(500, 300, "drag me");
    x.map(w);
    wait_until("managed", || x.managed(w));
    let frame = x.parent(w);

    // Super+Up maximises to the work area (the whole screen, no panel here).
    x.xdotool(&["key", "super+Up"]);
    wait_until("maximised", || x.rect(frame) == (0, 0, W, H));
    let max_v = atom(&x.conn, "_NET_WM_STATE_MAXIMIZED_VERT");
    assert!(x.prop(w, "_NET_WM_STATE").contains(&max_v));
    x.xdotool(&["key", "super+Up"]);
    wait_until("restored", || x.rect(frame).2 == 500 + 2 * BORDER);

    // Drag the title bar to the left edge: snaps to the left half.
    let (fx, fy, fw, _) = x.rect(frame);
    let (tx, ty) = (fx + fw / 3, fy + TITLE_H / 2);
    x.xdotool(&["mousemove", &tx.to_string(), &ty.to_string()]);
    x.xdotool(&["mousedown", "1"]);
    x.xdotool(&["mousemove", "200", "300"]);
    x.xdotool(&["mousemove", "0", "400"]);
    x.xdotool(&["mouseup", "1"]);
    wait_until("snapped to the left half", || {
        let (sx, sy, sw, sh) = x.rect(frame);
        sx <= 8 && sy <= 8 && (W / 2 - 24..=W / 2).contains(&sw) && sh > H - 40
    });

    // The close button sends WM_DELETE_WINDOW.
    let (fx, fy, fw, _) = x.rect(frame);
    let bx = fx + fw - 4 - BORDER - 11;
    x.xdotool(&[
        "mousemove",
        &bx.to_string(),
        &(fy + TITLE_H / 2).to_string(),
    ]);
    x.xdotool(&["click", "1"]);
    let protocols = atom(&x.conn, "WM_PROTOCOLS");
    let delete = atom(&x.conn, "WM_DELETE_WINDOW");
    let t = Instant::now();
    let mut got = false;
    while t.elapsed() < Duration::from_secs(5) && !got {
        while let Some(ev) = x.conn.poll_for_event().unwrap() {
            if let x11rb::protocol::Event::ClientMessage(e) = ev {
                got |= e.type_ == protocols && e.data.as_data32()[0] == delete;
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        got,
        "close button did not send WM_DELETE_WINDOW\n{}",
        x.log()
    );
    let log = x.log();
    assert!(
        log.contains("key binding"),
        "no key binding seen by the WM\n{log}"
    );
}

#[test]
fn workspaces_and_minimise_over_the_socket() {
    let Some(mut x) = X::new() else { return };
    x.start_wm();
    let w = x.window(300, 200, "ws");
    x.map(w);
    wait_until("managed", || x.managed(w));
    let frame = x.parent(w);
    let list = x.request(r#"{"kind":"list-windows"}"#);
    let id = list.to_string();
    let id = id
        .split("\"id\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_owned();
    let r = x.request(&format!(r#"{{"kind":"minimize-window","id":"{id}"}}"#));
    assert_eq!(r["kind"], "ok", "{r}");
    wait_until("frame unmapped", || {
        x.conn
            .get_window_attributes(frame)
            .unwrap()
            .reply()
            .unwrap()
            .map_state
            != MapState::VIEWABLE
    });
    assert_eq!(x.prop(w, "WM_STATE").first(), Some(&3), "iconic");
    // An error lets the panel show its window list instead of a native overview.
    assert_eq!(x.request(r#"{"kind":"toggle-overview"}"#)["kind"], "error");
    let r = x.request(&format!(r#"{{"kind":"restore-window","id":"{id}"}}"#));
    assert_eq!(r["kind"], "ok", "{r}");
    wait_until("frame mapped again", || {
        x.conn
            .get_window_attributes(frame)
            .unwrap()
            .reply()
            .unwrap()
            .map_state
            == MapState::VIEWABLE
    });
    // EWMH desktop switch from a pager: the window leaves the screen.
    let cur = atom(&x.conn, "_NET_CURRENT_DESKTOP");
    let ev = ClientMessageEvent::new(32, x.root, cur, [2u32, 0, 0, 0, 0]);
    x.conn
        .send_event(
            false,
            x.root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            ev,
        )
        .unwrap();
    x.conn.flush().unwrap();
    wait_until("desktop 2", || {
        x.root_prop("_NET_CURRENT_DESKTOP") == vec![2]
    });
    assert_ne!(
        x.conn
            .get_window_attributes(frame)
            .unwrap()
            .reply()
            .unwrap()
            .map_state,
        MapState::VIEWABLE
    );
}

#[test]
fn layer_windows_reserve_the_work_area() {
    let Some(mut x) = X::new() else { return };
    x.start_wm();
    let panel = x.window(200, 48, "panel");
    let layer = atom(&x.conn, "_GLAZE_LAYER");
    let spec = br#"{"namespace":"glaze-panel","layer":"top","anchor":{"bottom":true,"left":true,"right":true},"exclusive":48}"#;
    x.conn
        .change_property8(PropMode::REPLACE, panel, layer, AtomEnum::STRING, spec)
        .unwrap();
    x.map(panel);
    wait_until("panel placed", || x.rect(panel) == (0, H - 48, W, 48));
    assert_eq!(x.parent(panel), x.root, "layer windows are not framed");
    assert!(
        !x.managed(panel),
        "layer windows are not in the client list"
    );
    wait_until("work area", || {
        x.root_prop("_NET_WORKAREA")[..4] == [0, 0, W as u32, (H - 48) as u32]
    });
    let w = x.window(300, 200, "app");
    x.map(w);
    wait_until("managed", || x.managed(w));
    let frame = x.parent(w);
    let r = x.request(r#"{"kind":"list-windows"}"#).to_string();
    let id = r
        .split("\"id\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_owned();
    x.request(&format!(
        r#"{{"kind":"set-maximized","id":"{id}","maximized":true}}"#
    ));
    wait_until("maximised above the panel", || {
        x.rect(frame) == (0, 0, W, H - 48)
    });
}

#[test]
fn keyboard_returns_to_the_app_when_a_layer_menu_closes() {
    let Some(mut x) = X::new() else { return };
    if !have("xdotool") {
        return;
    }
    x.start_wm();
    let panel = x.window(200, 48, "panel");
    x.set_layer_keyboard(panel, "on-demand");
    x.map(panel);
    wait_until("panel mapped", || {
        x.conn
            .get_window_attributes(panel)
            .unwrap()
            .reply()
            .unwrap()
            .map_state
            == MapState::VIEWABLE
    });
    let (px, py, _, _) = x.rect(panel);
    x.xdotool(&[
        "mousemove",
        &(px + 20).to_string(),
        &(py + 20).to_string(),
        "click",
        "1",
    ]);
    wait_until("panel focused by click", || x.input_focus() == panel);

    let app = x.window(300, 200, "app");
    x.map(app);
    wait_until("new app focused after panel click", || {
        x.input_focus() == app
    });

    // A shell may restore on-demand directly, or the WM can observe only
    // that value if the intermediate property write was already replaced.
    for mode in ["on-demand", "none"] {
        x.set_layer_keyboard(panel, "exclusive");
        wait_until("menu focused", || x.input_focus() == panel);
        x.set_layer_keyboard(panel, mode);
        wait_until("app focused after menu closed", || x.input_focus() == app);
    }

    x.set_layer_keyboard(panel, "exclusive");
    wait_until("menu focused", || x.input_focus() == panel);
    x.conn.unmap_window(panel).unwrap().check().unwrap();
    wait_until("app focused after menu unmapped", || x.input_focus() == app);
    x.map(panel);
    wait_until("focus on remapped menu", || x.input_focus() == panel);
    x.conn.destroy_window(app).unwrap().check().unwrap();
    wait_until("app removed", || !x.managed(app));
    x.set_layer_keyboard(panel, "none");
    wait_until("root focused with no app left", || {
        x.input_focus() == x.root
    });
}

#[test]
fn clients_survive_the_wm_exiting() {
    let Some(mut x) = X::new() else { return };
    x.start_wm();
    let w = x.window(300, 200, "survivor");
    x.map(w);
    wait_until("managed", || x.managed(w));
    let pid = x.wm.as_ref().unwrap().id();
    Command::new("kill").arg(pid.to_string()).status().unwrap();
    wait_until("wm exit", || !x.wm_alive());
    assert_eq!(x.parent(w), x.root, "client handed back to the root");
    let a = x.conn.get_window_attributes(w).unwrap().reply().unwrap();
    assert_eq!(a.map_state, MapState::VIEWABLE);
    let _ = NONE;
}

/// Xvfb has Composite, so glaze-x11 composites: it owns `_NET_WM_CM_S0`, and
/// what reaches the screen is its own painting of the redirected windows.
#[test]
fn compositing_draws_the_windows() {
    let Some(mut x) = X::new() else { return };
    x.start_wm();
    wait_until("compositing on", || x.log().contains("compositing on"));
    let cm = atom(&x.conn, "_NET_WM_CM_S0");
    let owner = x
        .conn
        .get_selection_owner(cm)
        .unwrap()
        .reply()
        .unwrap()
        .owner;
    assert_ne!(owner, x11rb::NONE, "nobody owns _NET_WM_CM_S0");
    let win = x.window(300, 200, "painted");
    x.map(win);
    wait_until("managed", || x.managed(win));
    let pixel = |x: &X| -> u32 {
        let (cx, cy, w, h) = x.rect(win);
        let img = x
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                x.root,
                (cx + w / 2) as i16,
                (cy + h / 2) as i16,
                1,
                1,
                !0,
            )
            .unwrap()
            .reply()
            .unwrap();
        u32::from_le_bytes([img.data[0], img.data[1], img.data[2], 0])
    };
    // The open animation fades and scales in, so wait for it to settle.
    wait_until("window colour on screen", || pixel(&x) == 0x336699);
    // A popup menu (override-redirect) over the window must stay on top,
    // on screen too, after the WM restacks for a newly mapped window.
    let (cx, cy, w, h) = x.rect(win);
    let popup = x.conn.generate_id().unwrap();
    x.conn
        .create_window(
            COPY_DEPTH_FROM_PARENT,
            popup,
            x.root,
            (cx + w / 2 - 20) as i16,
            (cy + h / 2 - 20) as i16,
            40,
            40,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new()
                .override_redirect(1)
                .background_pixel(0xaa3300),
        )
        .unwrap();
    x.map(popup);
    let other = x.window(200, 150, "other");
    x.map(other);
    wait_until("other managed", || x.managed(other));
    wait_until("popup drawn above the frames", || pixel(&x) == 0xaa3300);
    x.conn.destroy_window(popup).unwrap();
    x.conn.destroy_window(other).unwrap();
    x.conn.flush().unwrap();
    wait_until("other unmanaged", || !x.managed(other));
    // Minimise (the window flies out as a ghost), restore (flies back in),
    // then close: the animations must not leave the window off screen.
    let list = x.request(r#"{"kind":"list-windows"}"#).to_string();
    let id = list
        .split("\"id\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_owned();
    x.request(&format!(r#"{{"kind":"minimize-window","id":"{id}"}}"#));
    std::thread::sleep(Duration::from_millis(100));
    x.request(&format!(r#"{{"kind":"restore-window","id":"{id}"}}"#));
    wait_until("window back on screen", || pixel(&x) == 0x336699);
    x.conn.destroy_window(win).unwrap();
    x.conn.flush().unwrap();
    wait_until("unmanaged", || !x.managed(win));
    assert!(x.wm_alive());
}

#[test]
fn start_opens_on_super_release_and_super_space_but_not_other_chords() {
    let Some(mut x) = X::new() else { return };
    if !have("xdotool") {
        return;
    }
    x.mock_program(
        "glaze-shell",
        r#"#!/bin/sh
echo "$1" >> "$XDG_RUNTIME_DIR/taps"
"#,
    );
    x.start_wm();
    let taps = || std::fs::read_to_string(x.dir.join("taps")).unwrap_or_default();
    x.xdotool(&["key", "Super_L+Up", "Control_L+Super_L", "Super_L+Super_R"]);
    assert!(taps().is_empty());
    x.xdotool(&["keydown", "Super_L"]);
    assert!(taps().is_empty(), "Start toggled before release");
    x.xdotool(&["keyup", "Super_L"]);
    wait_until("left Super toggle", || taps().lines().count() == 1);
    // Sending the Super_R keysym through xdotool also presses Super_L.
    // Send Xvfb's physical right Super keycode with Caps Lock active.
    x.xdotool(&["key", "Caps_Lock", "134", "Caps_Lock"]);
    wait_until("right Super toggle", || taps().lines().count() == 2);
    x.xdotool(&["keydown", "Super_L", "keydown", "space", "sleep", "0.9"]);
    assert_eq!(taps().lines().count(), 3, "held Space toggled repeatedly");
    x.xdotool(&["keyup", "Super_L", "keyup", "space", "key", "Super_L+space"]);
    wait_until("next Super+Space toggle", || taps().lines().count() == 4);
    assert_eq!(taps(), "--toggle-start\n".repeat(4));
}

#[test]
fn terminal_shortcuts_use_the_override_or_fallback() {
    if !have("xdotool") {
        return;
    }
    for (terminal, expected) in [
        (Some("mock-terminal custom"), "custom\n"),
        (Some("   "), "fallback\n"),
        (None, "fallback\n"),
    ] {
        let Some(mut x) = X::new() else { return };
        let script =
            "#!/bin/sh\nprintf '%s\\n' \"${1:-fallback}\" >> \"$XDG_RUNTIME_DIR/terminal\"\n";
        x.mock_program("mock-terminal", script);
        x.mock_program("x-terminal-emulator", script);
        x.start_wm_with_terminal(terminal);
        let launches = || std::fs::read_to_string(x.dir.join("terminal")).unwrap_or_default();
        x.xdotool(&["key", "super+Return"]);
        wait_until("Super+Enter terminal", || !launches().is_empty());
        x.xdotool(&["key", "ctrl+alt+t"]);
        wait_until("Ctrl+Alt+T terminal", || launches().lines().count() >= 2);
        assert_eq!(launches(), expected.repeat(2));
    }
}
