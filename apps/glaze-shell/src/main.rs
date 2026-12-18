//! `glaze-shell` — the Glaze desktop shell for a Wayland session.
//!
//! GTK4 view layer. Behaviour lives in `glaze-shell-core` (taskbar model,
//! start-menu model, clock, status feed) and tokens/CSS in `glaze-design`;
//! this binary wires them to widgets, the compositor backend and the service.
//!
//! - [`shell`]: config + live reload, CSS, one taskbar per output, the
//!   compositor event stream.
//! - [`panel_ui`]: the taskbar (mockup taskbar-v2).
//! - [`launcher`]: the start menu.
//! - [`anim`]: the frame-clock spring animation engine.
//! - [`icons`] / [`ink`]: ink icons (agent C's SVG set, cairo fallback).
//!
//! Honest limitations: hover cards list window titles (no thumbnails: needs
//! screencopy); volume is shown only when `wpctl` works; battery only when
//! sysfs has one; the lock action needs a locker (`loginctl lock-session`).

mod anim;
mod backend;
mod catcher;
mod classic_menu;
mod desktop_icons;
mod desktop_ui;
mod dragsnap;
mod ghost;
mod icons;
mod ink;
mod keybindings;
mod launcher;
mod menu;
mod mobile_ui;
mod panel_ui;
mod shell;
mod slide;
mod start_pane;
mod surface;
mod swayipc;
mod toast;
mod wincontrols;

use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use crate::surface::Edge;
use glaze_common::config::GlazeConfig;
use glaze_common::model::WindowInfo;
use glaze_common::paths;
use glaze_common::theme::{CssOptions, ThemeTokens};
use glaze_common::wallpaper::{self, Orientation};
use glaze_service::registry::{AppRegistry, DiscoverOptions};
use glaze_shell_core::form_factor::{pref_from_env, DisplayInfo, FormFactor};
use glaze_wm::keybindings::Keymap;
use gtk4::gdk;
use gtk4::prelude::*;

/// Reverse-DNS application id (`docs/adr/ADR-0001-architecture.md`).
const APP_ID: &str = "org.glaze.Shell";

/// Parsed command-line options.
#[derive(Debug, Default)]
struct Args {
    /// Force a normal window instead of a layer-shell surface.
    windowed: bool,
    /// Ask the running shell to toggle its Start menu, then exit.
    toggle_start: bool,
    /// Ask the running shell to minimise a window (Sway con id, or the
    /// focused window), with its animation, then exit.
    minimise: Option<String>,
    help: bool,
    version: bool,
}

fn parse_args<I: Iterator<Item = String>>(args: I) -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--windowed" => parsed.windowed = true,
            "--toggle-start" => parsed.toggle_start = true,
            "--minimise" | "--minimize" => {
                let id = match args.peek() {
                    Some(n) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => {
                        args.next().unwrap_or_default()
                    }
                    _ => String::new(),
                };
                parsed.minimise = Some(id);
            }
            "-h" | "--help" => parsed.help = true,
            "-V" | "--version" => parsed.version = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(parsed)
}

fn print_help() {
    println!(
        "glaze-shell {version}\n\n\
         Usage: glaze-shell [OPTIONS]\n\n\
         Options:\n  \
         --windowed      Force a normal decorated window (skip gtk4-layer-shell)\n  \
         --toggle-start  Toggle the launcher of the running shell and exit\n  \
         --minimise [ID] Minimise window ID (default: the focused one) through\n                  \
         the running shell, animated, and exit\n  \
         -h, --help      Print this help and exit\n  \
         -V, --version   Print the version and exit\n\n\
         Configuration is read from {config} and reloaded live.",
        version = glaze_shell_core::VERSION,
        config = paths::config_file().display(),
    );
}

/// Lock: ask glaze-compositor to start its screen locker (ext-session-lock)
/// over its control socket when it runs the session, else logind.
pub const LOCK_SH: &str = "if [ -n \"$GLAZE_COMPOSITOR_SOCKET\" ] && [ -S \"$GLAZE_COMPOSITOR_SOCKET\" ]; then python3 -c 'import os,socket; s=socket.socket(socket.AF_UNIX); s.connect(os.environ[\"GLAZE_COMPOSITOR_SOCKET\"]); s.sendall(b\"{\\\"kind\\\":\\\"lock\\\"}\\n\"); s.recv(64)'; else loginctl lock-session; fi";

/// Log out: ask glaze-compositor to exit over its control socket when it runs
/// the session, else `swaymsg exit` (Sway session).
pub const LOGOUT_SH: &str = "if [ -n \"$GLAZE_COMPOSITOR_SOCKET\" ] && [ -S \"$GLAZE_COMPOSITOR_SOCKET\" ]; then python3 -c 'import os,socket; s=socket.socket(socket.AF_UNIX); s.connect(os.environ[\"GLAZE_COMPOSITOR_SOCKET\"]); s.sendall(b\"{\\\"kind\\\":\\\"exit\\\"}\\n\"); s.recv(64)'; else swaymsg exit; fi";

/// Machine power through systemd when it is PID 1, else logind's `loginctl`
/// (elogind on OpenRC systems such as KediLinux, which have no `systemctl`).
pub const SUSPEND_SH: &str =
    "if command -v systemctl >/dev/null 2>&1; then systemctl suspend; else loginctl suspend; fi";
pub const REBOOT_SH: &str =
    "if command -v systemctl >/dev/null 2>&1; then systemctl reboot; else loginctl reboot; fi";
pub const POWEROFF_SH: &str =
    "if command -v systemctl >/dev/null 2>&1; then systemctl poweroff; else loginctl poweroff; fi";

fn main() -> ExitCode {
    let started = std::time::Instant::now();
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("glaze-shell: {e}");
            eprintln!("Try 'glaze-shell --help'.");
            return ExitCode::from(2);
        }
    };
    if args.help {
        print_help();
        return ExitCode::SUCCESS;
    }
    if args.version {
        println!("glaze-shell {}", glaze_shell_core::VERSION);
        return ExitCode::SUCCESS;
    }
    if args.toggle_start {
        return signal_running_shell(SIGNAL_TOGGLE_START, "toggle");
    }
    if let Some(id) = args.minimise.as_deref() {
        if let Err(e) = std::fs::write(minimise_request_path(), id) {
            eprintln!("glaze-shell: cannot pass the request on: {e}");
            return ExitCode::FAILURE;
        }
        return signal_running_shell(SIGNAL_MINIMISE, "minimise through");
    }
    // Before GTK starts: an early lone-Super tap must not kill the shell
    // (SIGUSR1 defaults to terminate).
    #[cfg(unix)]
    unsafe {
        signal(libc::SIGUSR1, on_toggle_signal);
        signal(libc::SIGUSR2, on_minimise_signal);
    }
    if let Err(e) = gtk4::init() {
        eprintln!("glaze-shell: failed to initialise GTK4: {e}");
        eprintln!("glaze-shell: is a display available (WAYLAND_DISPLAY or DISPLAY)?");
        return ExitCode::FAILURE;
    }
    eprintln!(
        "[glaze-shell] app id {APP_ID}, version {}",
        glaze_shell_core::VERSION
    );
    glaze_i18n::install_from_env();
    eprintln!("[glaze-shell] locale: {}", glaze_i18n::active_locale());

    shell::migrate_to_current_look(&paths::config_file());
    let loaded = shell::load_config();
    let cfg = shell::with_effective_scheme(loaded.config.clone());

    let pref = pref_from_env(std::env::var("GLAZE_FORM_FACTOR").ok().as_deref())
        .unwrap_or(cfg.shell.form_factor);
    let display_info = primary_display_info();
    let form = FormFactor::resolve(pref, &display_info);
    eprintln!(
        "[glaze-shell] form factor: {} (preference {}, output {}x{})",
        form.slug(),
        pref.slug(),
        display_info.width_px,
        display_info.height_px,
    );
    let wallpaper_path = wallpaper::resolve(
        &cfg,
        cfg.appearance.scheme,
        Orientation::for_size(display_info.width_px, display_info.height_px),
        &wallpaper::search_dirs(),
    );
    match &wallpaper_path {
        Some(p) => eprintln!("[glaze-shell] wallpaper: {}", p.display()),
        None => eprintln!("[glaze-shell] wallpaper: none (theme canvas colour)"),
    }

    let registry = Rc::new(AppRegistry::discover(DiscoverOptions::default()));
    eprintln!(
        "[glaze-shell] discovered {} installed application(s)",
        registry.len()
    );

    if form.is_mobile() {
        let tokens = shell::load_tokens(&cfg);
        install_basic_css(&cfg, &tokens);
        return run_mobile(
            &cfg,
            &tokens,
            registry,
            args.windowed,
            &display_info,
            wallpaper_path,
        );
    }

    let attached = backend::attach(&cfg);
    eprintln!(
        "[glaze-shell] compositor backend: {}",
        attached.summary().note
    );
    if cfg.session.restore_apps && std::env::var_os("GLAZE_LIVE_RESTART").is_none() {
        restore_session(&registry);
    }

    let shell = shell::Shell::new(
        loaded,
        registry.clone(),
        attached.backend.clone(),
        attached.windows.clone(),
        args.windowed,
    );
    shell.build_panels();
    shell.start_window_events();
    shell.start_controls_tracking();
    install_minimise_handler(&shell);
    shell.watch_config();
    shell.watch_auto_scheme();
    spawn_status_poller(shell.clone());

    if let Some(window) = shell.first_window() {
        let keymap = Rc::new(Keymap::default_glaze());
        let n = keybindings::install(&window, keymap, || {
            eprintln!(
                "[glaze-shell] launcher keybinding pressed (global binding needs the compositor)"
            );
        });
        eprintln!("[glaze-shell] loaded {n} Glaze keybinding(s) on the panel");
    }

    if glaze_shell_core::panel::desktop_surface_requested(&cfg) {
        let (desktop_content, wall_stack) = desktop_ui::build(
            registry.clone(),
            &cfg,
            wallpaper_path.as_deref(),
            cfg.desktop.show_icons,
        );
        shell.set_desktop(
            wall_stack,
            wallpaper_path.clone(),
            Orientation::for_size(display_info.width_px, display_info.height_px),
        );
        let desktop_window = create_desktop_window(args.windowed, &desktop_content);
        desktop_window.present();
    }

    let main_loop = Rc::new(glib::MainLoop::new(None, false));
    install_signal_handlers(&main_loop);
    eprintln!(
        "[glaze-shell] shell presented ({}) in {} ms",
        shell.tokens().label(),
        started.elapsed().as_millis()
    );
    {
        // First frame actually on screen: the first tick of the bar's clock.
        let t = started;
        if let Some(w) = shell.first_window() {
            w.add_tick_callback(move |_, _| {
                eprintln!(
                    "[glaze-shell] first frame after {} ms",
                    t.elapsed().as_millis()
                );
                glib::ControlFlow::Break
            });
        }
    }
    main_loop.run();
    eprintln!("[glaze-shell] main loop exited");
    shell.finish_effects();
    record_session(shell.windows().as_deref());
    ExitCode::SUCCESS
}

/// CSS for the mobile layout (no live reload there yet).
fn install_basic_css(cfg: &GlazeConfig, tokens: &ThemeTokens) {
    let css = tokens.to_gtk_css_with(CssOptions {
        reduced_motion: cfg.appearance.reduced_motion,
        ..CssOptions::default()
    });
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(&css);
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_USER,
        );
    }
}

/// Keep socket waits off the GTK thread and avoid overlapping polls.
#[cfg(unix)]
fn spawn_status_poller(shell: Rc<shell::Shell>) {
    use glaze_shell_core::socket_client::UnixSocketClient;
    use glaze_shell_core::status_feed::poll_status;
    glib::spawn_future_local(async move {
        let mut announced = false;
        loop {
            match gtk4::gio::spawn_blocking(|| poll_status(&mut UnixSocketClient::new())).await {
                Ok(Ok(snapshot)) => {
                    shell.apply_status(snapshot);
                    announced = false;
                }
                Ok(Err(e)) if !announced => {
                    eprintln!("[glaze-shell] status feed unavailable: {e}");
                    announced = true;
                }
                _ => {}
            }
            glib::timeout_future(std::time::Duration::from_millis(if announced {
                2000
            } else {
                700
            }))
            .await;
        }
    });
}

#[cfg(not(unix))]
fn spawn_status_poller(_shell: Rc<shell::Shell>) {}

/// Measure the primary output and input devices for form-factor detection.
fn primary_display_info() -> DisplayInfo {
    let mut info = DisplayInfo {
        width_px: 1920,
        height_px: 1080,
        scale: 1.0,
        has_touch: false,
        has_pointer: true,
    };
    if let Some(display) = gdk::Display::default() {
        // GDK monitor geometry is already in logical px; scale stays 1.0.
        if let Some(m) = display
            .monitors()
            .item(0)
            .and_then(|o| o.downcast::<gdk::Monitor>().ok())
        {
            let g = m.geometry();
            info.width_px = g.width();
            info.height_px = g.height();
        }
        if let Some(seat) = display.default_seat() {
            let caps = seat.capabilities();
            info.has_touch = caps.contains(gdk::SeatCapabilities::TOUCH);
            info.has_pointer = caps.contains(gdk::SeatCapabilities::POINTER);
        }
    }
    info
}

/// Run the mobile layout: wallpaper surface, bottom nav bar, app-grid launcher.
fn run_mobile(
    cfg: &GlazeConfig,
    tokens: &ThemeTokens,
    registry: Rc<AppRegistry>,
    windowed: bool,
    display: &DisplayInfo,
    wallpaper_path: Option<std::path::PathBuf>,
) -> ExitCode {
    // No desktop icons on the touch home screen: apps live in the grid.
    let (desktop_content, _wall) =
        desktop_ui::build(registry.clone(), cfg, wallpaper_path.as_deref(), false);
    let desktop_window = create_desktop_window(windowed, &desktop_content);
    desktop_window.present();

    let shell = mobile_ui::build(
        cfg,
        tokens,
        registry,
        windowed,
        (display.width_px, display.height_px),
    );
    shell.nav.present();
    // The grid starts hidden; the Apps button shows it.
    let _keep_grid_alive = &shell.grid;

    let main_loop = Rc::new(glib::MainLoop::new(None, false));
    install_signal_handlers(&main_loop);
    eprintln!(
        "[glaze-shell] mobile shell presented (theme {})",
        tokens.label()
    );
    main_loop.run();
    eprintln!("[glaze-shell] main loop exited");
    ExitCode::SUCCESS
}

/// Replay the applications the last session was running (`session.restore_apps`).
///
/// Only applications that are **still installed** are launched; a recorded id
/// that no longer resolves is reported and skipped (`glaze-session::restore`).
fn restore_session(registry: &AppRegistry) {
    let path = glaze_session::restore::RunningApps::default_path();
    let stored = glaze_session::restore::RunningApps::load_from(&path);
    if stored.is_empty() {
        eprintln!(
            "[glaze-shell] session restore: nothing recorded in {}",
            path.display()
        );
        return;
    }

    let plan = glaze_session::restore::restore_plan(
        &stored,
        registry,
        glaze_session::restore::DEFAULT_MAX_RESTORE,
    );
    eprintln!(
        "[glaze-shell] session restore: {} of {} recorded application(s) still installed",
        plan.len(),
        stored.len()
    );
    for id in plan {
        match registry.get(&id) {
            Some(app) => match glaze_service::launch::launch(app) {
                Ok(_child) => eprintln!("[glaze-shell] restored {id}"),
                Err(error) => eprintln!("[glaze-shell] could not restore {id}: {error}"),
            },
            None => eprintln!("[glaze-shell] restore skipped {id}: no longer installed"),
        }
    }
}

/// Record the applications the session was running, for the next login.
///
/// Written **only** when a compositor backend actually reported windows: with no
/// backend Glaze knows nothing about what was open, and must not invent a list to
/// restore later.
fn record_session(windows: Option<&[WindowInfo]>) {
    let Some(windows) = windows else {
        eprintln!(
            "[glaze-shell] session record: no compositor backend reported windows; nothing recorded"
        );
        return;
    };
    let running = glaze_session::restore::RunningApps::new(
        windows.iter().filter_map(|w| w.app_id.as_deref()),
    );
    let path = glaze_session::restore::RunningApps::default_path();
    match running.save_to(&path) {
        Ok(()) => eprintln!(
            "[glaze-shell] session record: {} application(s) saved to {}",
            running.len(),
            path.display()
        ),
        Err(error) => eprintln!("[glaze-shell] session record: could not save: {error}"),
    }
}

/// Create the desktop surface window: a layer-shell **background** surface when
/// available (never covering windows), else a plain windowed fallback.
fn create_desktop_window(force_windowed: bool, content: &gtk4::Widget) -> gtk4::Window {
    let window = gtk4::Window::new();
    window.set_title(Some("Glaze Desktop"));
    window.set_child(Some(content));
    window.set_decorated(false);

    if !force_windowed && crate::surface::is_supported() {
        use crate::surface::{KeyboardMode, Layer, LayerShell};
        window.init_layer_shell();
        window.set_namespace(Some("glaze-desktop"));
        window.set_layer(Layer::Background);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::OnDemand);
        eprintln!("[glaze-shell] desktop surface: layer-shell background layer");
    } else {
        window.set_default_size(1280, 800);
        eprintln!(
            "[glaze-shell] desktop surface: windowed ({})",
            if force_windowed {
                "--windowed"
            } else {
                "layer-shell unavailable"
            }
        );
    }
    window
}

/// Quit the GLib main loop cleanly on SIGINT / SIGTERM.
///
/// glib 0.22 removed `source::unix_signal_add` (it existed in 0.20), so the
/// handlers set an atomic flag that a small main-loop timeout polls — the same
/// portable pattern `glaze-session` uses for its signal handling.
fn install_signal_handlers(main_loop: &Rc<glib::MainLoop>) {
    #[cfg(unix)]
    unsafe {
        signal(libc::SIGINT, on_signal);
        signal(libc::SIGTERM, on_signal);
    }
    // Lone-Super tap (`glaze-shell --toggle-start`, SIGUSR1): toggle Start.
    // Every tap counts (no coalescing into one flag) and is polled every 8 ms.
    glib::timeout_add_local(Duration::from_millis(8), || {
        for _ in 0..TOGGLE_START.swap(0, Ordering::SeqCst).min(16) {
            launcher::toggle_start();
        }
        glib::ControlFlow::Continue
    });
    let main_loop = main_loop.clone();
    glib::timeout_add_local(Duration::from_millis(200), move || {
        if SHUTDOWN.load(Ordering::Relaxed) {
            eprintln!("[glaze-shell] termination signal received; shutting down");
            main_loop.quit();
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

/// Set by the SIGUSR1 handler; polled by the main loop.
static TOGGLE_START: AtomicU32 = AtomicU32::new(0);

#[cfg(unix)]
extern "C" fn on_toggle_signal(_sig: i32) {
    TOGGLE_START.fetch_add(1, Ordering::SeqCst);
}

#[cfg(unix)]
const SIGNAL_TOGGLE_START: i32 = libc::SIGUSR1;
#[cfg(unix)]
const SIGNAL_MINIMISE: i32 = libc::SIGUSR2;
#[cfg(not(unix))]
const SIGNAL_TOGGLE_START: i32 = 10;
#[cfg(not(unix))]
const SIGNAL_MINIMISE: i32 = 12;

/// Set by the SIGUSR2 handler; polled by the main loop.
static MINIMISE: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_minimise_signal(_sig: i32) {
    MINIMISE.store(true, Ordering::SeqCst);
}

/// Where `glaze-shell --minimise ID` leaves the window id for the running
/// shell (the signal itself carries nothing).
fn minimise_request_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("glaze-shell-minimise.request")
}

/// The value of `key` in process `pid`'s environment.
#[cfg(unix)]
fn proc_env(pid: u32, key: &str) -> Option<String> {
    let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    raw.split(|b| *b == 0).find_map(|kv| {
        let kv = std::str::from_utf8(kv).ok()?;
        kv.strip_prefix(key)?.strip_prefix('=').map(str::to_string)
    })
}

/// Signal the glaze-shell of **this** session (same Wayland or X display), not
/// every glaze-shell of the user: a Glaze compositor test session on
/// another VT runs its own shell.
fn signal_running_shell(sig: i32, what: &str) -> ExitCode {
    #[cfg(unix)]
    {
        let me = std::process::id();
        // The Wayland display, or the X display in the X11 session.
        let var = if std::env::var("WAYLAND_DISPLAY").is_ok_and(|d| !d.is_empty()) {
            "WAYLAND_DISPLAY"
        } else {
            "DISPLAY"
        };
        let my_display = std::env::var(var).ok().filter(|d| !d.is_empty());
        let mut sent = false;
        if let Ok(dir) = std::fs::read_dir("/proc") {
            for e in dir.flatten() {
                let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                    continue;
                };
                if pid == me {
                    continue;
                }
                let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
                if comm.trim() != "glaze-shell" {
                    continue;
                }
                if let (Some(mine), Some(theirs)) = (&my_display, proc_env(pid, var)) {
                    if *mine != theirs {
                        continue;
                    }
                }
                if unsafe { libc::kill(pid as i32, sig) } == 0 {
                    sent = true;
                }
            }
        }
        if sent {
            return ExitCode::SUCCESS;
        }
        eprintln!("glaze-shell: no running shell to {what}");
    }
    #[cfg(not(unix))]
    let _ = (sig, what);
    ExitCode::FAILURE
}

/// Poll the `--minimise` request flag and minimise through the shell's
/// backend (animated on Sway).
fn install_minimise_handler(shell: &Rc<shell::Shell>) {
    let shell = Rc::downgrade(shell);
    glib::timeout_add_local(Duration::from_millis(40), move || {
        let Some(s) = shell.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if MINIMISE.swap(false, Ordering::SeqCst) {
            let path = minimise_request_path();
            let id = std::fs::read_to_string(&path).unwrap_or_default();
            let _ = std::fs::remove_file(&path);
            s.minimise_request(id.trim());
        }
        glib::ControlFlow::Continue
    });
}

/// Set by the raw signal handler; polled by the main loop.
static SHUTDOWN: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_signal(_sig: i32) {
    // Async-signal-safe: only an atomic store.
    SHUTDOWN.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
extern "C" {
    // Declared with a real function-pointer type to avoid an `as usize` cast.
    fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
}
