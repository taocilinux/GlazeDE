//! `glaze-session` command line entry point.
//!
//! Subcommands:
//! - `env`     — print the session environment exports.
//! - `check`   — verify that the components a session needs are present.
//! - `run`     — apply the environment and supervise the component graph.
//! - `status`  — (dev aid) print a JSON status snapshot of a running session.
//!
//! Developer-mode only: it never edits a login manager or system file, and the
//! nested compositor path runs inside a window (`GLAZE.md` §2 "Install safety").

use std::process::ExitCode;
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use glaze_session::{
    default_components, default_components_with, glaze_sway_config, SessionPlan, Supervisor,
};

const USAGE: &str = "\
glaze-session — Glaze Wayland session launcher

USAGE:
    glaze-session env [--backend <auto|sway|glaze|x11|none>]
    glaze-session check [--backend <...>]
    glaze-session run [--backend <...>] [--profile <auto|full|core>] [--nested]

  run --backend glaze starts glaze-compositor on this tty and falls back to Sway
  (logged with the reason) when it is missing, produces no Wayland socket
  within GLAZE_COMPOSITOR_TIMEOUT seconds (default 20), dies right away, or
  crashed in the last 10 minutes (~/.local/state/glaze/compositor-failed).
  Without Sway installed the session ends instead.
  run without --backend does the same, or starts no compositor inside a running
  Wayland session.
  run --x11 (same as --backend x11) is the Xorg session: glaze-x11 manages the
  display the display manager started, and is restarted once if it crashes.
    glaze-session status

OPTIONS:
    --backend <name>  Compositor backend to plan for (default: auto)
    --profile <name>  auto, full or core (default: `profile` in config.toml).
                      core runs glaze-compositor with its own shell, no
                      glaze-shell process, lazy Xwayland and no portal-wlr
    --nested          Run the compositor nested inside the current session
    -h, --help        Show this help
";

fn parse_backend(args: &[String]) -> String {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--backend" {
            if let Some(v) = it.next() {
                return v.clone();
            }
        }
    }
    "auto".to_string()
}

fn parse_flag(args: &[String], flag: &str) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == flag {
            return it.next().cloned();
        }
    }
    None
}

/// The profile for this session: `--profile`, else config.toml, with `auto`
/// resolved from the machine.
fn session_profile(args: &[String]) -> glaze_common::config::Profile {
    use glaze_common::config::{GlazeConfig, Profile};
    let p = parse_flag(args, "--profile")
        .and_then(|v| Profile::parse(&v))
        .unwrap_or_else(|| {
            GlazeConfig::load_from(&glaze_common::paths::config_file())
                .map(|c| c.profile)
                .unwrap_or_default()
        });
    let (soft, mem) = glaze_session::machine_profile_inputs();
    p.resolve(soft, mem)
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn cmd_env(args: &[String]) -> ExitCode {
    let backend = parse_backend(args);
    let plan = SessionPlan::build(std::env::var("XDG_SESSION_ID").ok(), &backend);
    print!("{}", plan.to_export_shell());
    ExitCode::SUCCESS
}

fn cmd_check(args: &[String]) -> ExitCode {
    let backend = parse_backend(args);
    let mut ok = true;
    let mut seen: Vec<(String, bool)> = Vec::new();

    // Wayland display must be reachable for the shell.
    let wayland = std::env::var("WAYLAND_DISPLAY")
        .ok()
        .filter(|s| !s.is_empty());
    seen.push(("WAYLAND_DISPLAY".into(), wayland.is_some()));

    for comp in default_components(&backend) {
        let found = glaze_service::registry::program_exists(&comp.program);
        seen.push((comp.program.clone(), found));
    }

    for (name, found) in &seen {
        let mark = if *found { "ok  " } else { "MISS" };
        println!("[{mark}] {name}");
        if !*found {
            // The compositor may legitimately be absent in nested mode; still
            // report it so the user can see what is missing.
            ok = false;
        }
    }
    if !ok {
        eprintln!(
            "\nglaze-session: one or more components are missing. \
             Install them or choose another --backend."
        );
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// PolicyKit authentication agents Glaze can start, most preferred first.
/// Distributions ship different ones (Taoci: MATE, Kedi: LXQt).
const POLKIT_AGENTS: &[&str] = &[
    "/usr/libexec/polkit-mate-authentication-agent-1",
    "/usr/lib/mate-polkit/polkit-mate-authentication-agent-1",
    "/usr/bin/lxqt-policykit-agent",
    "/usr/libexec/polkit-gnome-authentication-agent-1",
    "/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1",
    "/usr/libexec/polkit-kde-authentication-agent-1",
    "/usr/lib/x86_64-linux-gnu/libexec/polkit-kde-authentication-agent-1",
];

/// The first installed agent, if any.
fn polkit_agent(exists: impl Fn(&str) -> bool) -> Option<&'static str> {
    POLKIT_AGENTS.iter().copied().find(|p| exists(p))
}

/// Seconds to wait for glaze-compositor's Wayland socket before falling back
/// to Sway (`GLAZE_COMPOSITOR_TIMEOUT`, default 20).
fn compositor_timeout() -> Duration {
    let secs = std::env::var("GLAZE_COMPOSITOR_TIMEOUT")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|s| (1..=120).contains(s))
        .unwrap_or(20);
    Duration::from_secs(secs)
}

/// `~/.local/state/glaze/compositor-failed`: written when glaze-compositor
/// dies abnormally during a session, so the next login falls back to Sway
/// instead of looping on a crashing compositor.
fn crash_marker() -> std::path::PathBuf {
    glaze_common::paths::state_home()
        .join("glaze")
        .join("compositor-failed")
}

/// A crash marker younger than 10 minutes, with its text.
fn recent_crash() -> Option<String> {
    let path = crash_marker();
    let age = std::fs::metadata(&path)
        .ok()?
        .modified()
        .ok()?
        .elapsed()
        .ok()?;
    if age > Duration::from_secs(600) {
        return None;
    }
    Some(
        std::fs::read_to_string(&path)
            .unwrap_or_default()
            .trim()
            .to_owned(),
    )
}

fn write_crash_marker(reason: &str) {
    let path = crash_marker();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, format!("{reason}\n"));
}

/// Sway is optional: KediLinux does not package it.
fn sway_installed() -> bool {
    glaze_service::registry::program_exists("sway")
}

/// `auto` in a fresh login (no display yet) is the Glaze compositor. Inside a
/// running Wayland session it stays `auto`: no compositor is started.
fn resolve_backend(backend: String, display: Option<&str>) -> String {
    if backend == "auto" && display.is_none_or(str::is_empty) {
        "glaze".to_string()
    } else {
        backend
    }
}

/// The sway config of a nested run: its own file when packaged, else the one
/// the full session uses.
fn nested_sway_config() -> Option<std::path::PathBuf> {
    let own = std::path::PathBuf::from("/usr/share/glaze/sway-nested.conf");
    own.is_file().then_some(own).or_else(glaze_sway_config)
}

/// Let the session find the programs installed next to it. A display manager
/// does not put `~/.local/bin` on PATH, and components are started by name.
fn add_own_dir_to_path() {
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
    else {
        return;
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<_> = std::env::split_paths(&path).collect();
    if dirs.contains(&dir) {
        return;
    }
    dirs.push(dir);
    if let Ok(path) = std::env::join_paths(dirs) {
        std::env::set_var("PATH", path);
    }
}

/// Try to bring up glaze-compositor as the session compositor. `Err` carries
/// the reason, logged before falling back to Sway.
fn start_glaze_compositor(supervisor: &mut Supervisor) -> Result<String, String> {
    // Without Sway there is nothing else to start, so try again.
    if let Some(why) = recent_crash().filter(|_| sway_installed()) {
        return Err(format!(
            "it failed less than 10 minutes ago ({why}); remove {} to retry now",
            crash_marker().display()
        ));
    }
    if !glaze_service::registry::program_exists("glaze-compositor") {
        return Err("glaze-compositor is not installed (not on PATH)".into());
    }
    let spec = default_components("glaze")
        .into_iter()
        .find(|c| c.name == "glaze-compositor")
        .expect("glaze backend has a compositor component");
    supervisor.start_compositor(spec, compositor_timeout(), Duration::from_millis(1500))
}

/// Create Documents, Downloads and the other user folders. GNOME and KDE do it
/// from their own autostart, which a Glaze session does not run.
fn create_user_dirs() {
    if !glaze_service::registry::program_exists("xdg-user-dirs-update") {
        return;
    }
    if let Err(error) = std::process::Command::new("xdg-user-dirs-update").status() {
        eprintln!("glaze-session: xdg-user-dirs-update not run: {error}");
    }
}

fn cmd_run(args: &[String]) -> ExitCode {
    let mut backend = parse_backend(args);
    if has_flag(args, "--x11") {
        backend = "x11".to_string();
    }
    let nested = has_flag(args, "--nested");
    add_own_dir_to_path();
    if backend == "x11" {
        return run_x11();
    }
    backend = resolve_backend(backend, std::env::var("WAYLAND_DISPLAY").ok().as_deref());
    let profile = session_profile(args);
    let core = profile == glaze_common::config::Profile::Core;
    if core {
        // Glaze Core: the shell is drawn by glaze-compositor itself.
        backend = "glaze".to_string();
    }
    eprintln!("glaze-session: profile {}", profile.id());
    if !nested {
        create_user_dirs();
    }

    let mut plan = SessionPlan::build(std::env::var("XDG_SESSION_ID").ok(), &backend);
    plan.apply();

    let mut supervisor = Supervisor::new();
    // Hand the session identity to every child explicitly (not only through
    // this process's environment), so e.g. `XDG_SESSION_TYPE=wayland` wins over
    // the `tty` value a getty login starts with.
    supervisor.extend_env(
        std::iter::once(("XDG_SESSION_ID".to_string(), plan.session_id.clone()))
            .chain(plan.vars.iter().map(|(k, v)| (k.clone(), v.clone()))),
    );
    supervisor.update_activation_env = !nested;
    supervisor.extend_env([("GLAZE_PROFILE".to_string(), profile.id().to_string())]);
    if core {
        supervisor.extend_env([("GLAZE_XWAYLAND".to_string(), "lazy".to_string())]);
        if !nested {
            glaze_session::mask_portal_wlr();
        }
    }

    // `--backend glaze`: the Glaze compositor owns the session. Sway is the
    // fallback when glaze-compositor is missing, produces no Wayland socket in
    // time, dies right after starting, or crashed in the last 10 minutes.
    let mut compositor_up = false;
    if backend == "glaze" && !nested {
        let control = glaze_common::paths::runtime_dir()
            .join("glaze")
            .join("compositor.sock");
        supervisor.extend_env([(
            "GLAZE_COMPOSITOR_SOCKET".to_string(),
            control.display().to_string(),
        )]);
        eprintln!(
            "glaze-session: starting glaze-compositor (timeout {:?})",
            compositor_timeout()
        );
        let xdisplay_file = glaze_common::paths::runtime_dir()
            .join("glaze")
            .join("xwayland-display");
        let _ = std::fs::remove_file(&xdisplay_file);
        match start_glaze_compositor(&mut supervisor) {
            Ok(name) => {
                eprintln!("glaze-session: Glaze compositor is the session compositor ({name})");
                compositor_up = true;
                // XWayland: the compositor writes its X display once ready;
                // hand it to the shell (and so to every app it launches).
                let t0 = std::time::Instant::now();
                while t0.elapsed() < Duration::from_secs(10) {
                    if let Ok(d) = std::fs::read_to_string(&xdisplay_file) {
                        let d = d.trim().to_string();
                        if !d.is_empty() {
                            eprintln!("glaze-session: XWayland is ready: DISPLAY={d}");
                            supervisor.extend_env([("DISPLAY".to_string(), d)]);
                            break;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            Err(reason) => {
                eprintln!("glaze-session: Glaze compositor unavailable: {reason}");
                if !sway_installed() {
                    eprintln!("glaze-session: Sway is not installed; ending the session");
                    return ExitCode::FAILURE;
                }
                eprintln!("glaze-session: FALLING BACK TO SWAY");
                backend = "sway".to_string();
                plan = SessionPlan::build(std::env::var("XDG_SESSION_ID").ok(), &backend);
                plan.apply();
                std::env::remove_var("GLAZE_COMPOSITOR_SOCKET");
                supervisor.extend_env([
                    ("GLAZE_COMPOSITOR_BACKEND".to_string(), backend.clone()),
                    ("GLAZE_COMPOSITOR_SOCKET".to_string(), String::new()),
                    (
                        "XDG_CURRENT_DESKTOP".to_string(),
                        plan.vars["XDG_CURRENT_DESKTOP"].clone(),
                    ),
                ]);
            }
        }
    }

    // Glaze owns the sway config (`-c`), so `/etc/sway/config` (its `bar {}`
    // block and swaybg) never runs in a Glaze session. Nested mode below adds
    // its own config instead.
    let sway_config = if nested { None } else { glaze_sway_config() };
    if backend == "sway" && !nested {
        match &sway_config {
            Some(path) => eprintln!("glaze-session: sway config {}", path.display()),
            None => eprintln!(
                "glaze-session: no sway.conf in ~/.config/glaze or /usr/share/glaze; \
                 sway falls back to its distribution config"
            ),
        }
    }
    let mut components = default_components_with(&backend, sway_config.as_deref());
    if compositor_up {
        components.retain(|c| c.name != "glaze-compositor");
    }
    if nested {
        // The lock signal is for the session around this window.
        components.retain(|c| c.name != "swayidle");
    }
    if core && backend == "glaze" {
        components.retain(|c| c.name != "glaze-shell");
    }
    let agent = polkit_agent(|p| std::path::Path::new(p).is_file());
    if let (false, Some(agent)) = (nested, agent) {
        // Start after the display and before the shell so the Store and
        // installer can request administrator access through PolicyKit.
        // Glaze Core has no glaze-shell component: the agent goes last.
        let before_shell = components
            .iter()
            .position(|c| c.name == "glaze-shell")
            .unwrap_or(components.len());
        components.insert(
            before_shell,
            glaze_session::Component::new("polkit-agent", agent).no_respawn(),
        );
    }
    if nested {
        // Ensure the compositor is asked to run nested when the backend
        // supports it; the argument is harmless for the others.
        for c in components.iter_mut() {
            if c.name == "sway" {
                if let Some(config) = nested_sway_config() {
                    c.args.push("-c".into());
                    c.args.push(config.display().to_string());
                }
            }
            if c.name == "glaze-compositor" {
                c.args = vec!["--backend".into(), "winit".into()];
            }
        }
        eprintln!("glaze-session: nested developer mode (host session untouched)");
    }

    let failed = supervisor.start(components);
    for name in &failed {
        eprintln!("glaze-session: failed to start component '{name}'");
    }
    let compositor_name = if backend == "glaze" {
        "glaze-compositor"
    } else {
        "sway"
    };
    if failed.iter().any(|name| name == compositor_name) {
        eprintln!("glaze-session: no compositor, so nothing can be shown; ending the session");
        return ExitCode::FAILURE;
    }
    if !supervisor.any_running() {
        eprintln!("glaze-session: no components started; refusing to idle");
        return ExitCode::FAILURE;
    }

    install_signal_handlers();

    println!("glaze-session: session started (id {})", plan.session_id);
    while !shutdown_requested() && supervisor.any_running() {
        let events = supervisor.poll();
        let mut compositor_gone = false;
        for (name, status) in events {
            eprintln!("glaze-session: component '{name}' exited with {status:?}");
            if name == compositor_name {
                compositor_gone = true;
                if name == "glaze-compositor" && !status.success() && !shutdown_requested() {
                    let reason = format!("glaze-compositor exited with {status} during a session");
                    write_crash_marker(&reason);
                    if sway_installed() {
                        eprintln!(
                            "glaze-session: {reason}; the next login within 10 minutes uses Sway \
                             (marker {})",
                            crash_marker().display()
                        );
                    } else {
                        eprintln!("glaze-session: {reason}");
                    }
                }
            }
        }
        if compositor_gone {
            eprintln!("glaze-session: the compositor is gone; ending the session");
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    supervisor.stop_all();
    println!("glaze-session: session stopped");
    ExitCode::SUCCESS
}

/// The Xorg session: glaze-x11 first (it owns the control socket the shell
/// attaches to), then the usual components on X11. A crash restarts
/// glaze-x11 once; clients survive because it reparents them on exit and
/// they are in its save-set. A second crash within a minute ends the session.
#[cfg(not(unix))]
fn run_x11() -> ExitCode {
    eprintln!("glaze-session: the X11 session needs a Unix system");
    ExitCode::FAILURE
}

#[cfg(unix)]
fn run_x11() -> ExitCode {
    if std::env::var("DISPLAY").is_ok_and(|d| d.is_empty()) || std::env::var_os("DISPLAY").is_none()
    {
        eprintln!("glaze-session: --x11 needs an X display (DISPLAY is not set)");
        return ExitCode::FAILURE;
    }
    if !glaze_service::registry::program_exists("glaze-x11") {
        eprintln!("glaze-session: glaze-x11 is not installed (not on PATH)");
        return ExitCode::FAILURE;
    }
    create_user_dirs();
    let plan = SessionPlan::build(std::env::var("XDG_SESSION_ID").ok(), "x11");
    plan.apply();
    let control = glaze_common::paths::runtime_dir()
        .join("glaze")
        .join("compositor.sock");
    let mut supervisor = Supervisor::new();
    supervisor.extend_env(
        std::iter::once(("XDG_SESSION_ID".to_string(), plan.session_id.clone()))
            .chain(plan.vars.iter().map(|(k, v)| (k.clone(), v.clone())))
            .chain(std::iter::once((
                "GLAZE_COMPOSITOR_SOCKET".to_string(),
                control.display().to_string(),
            ))),
    );
    supervisor.update_activation_env = true;

    let wm = glaze_session::Component::new("glaze-x11", "glaze-x11").no_respawn();
    if !supervisor.start(vec![wm]).is_empty() {
        eprintln!("glaze-session: glaze-x11 failed to start");
        return ExitCode::FAILURE;
    }
    let t0 = std::time::Instant::now();
    while !std::os::unix::net::UnixStream::connect(&control).is_ok() {
        if t0.elapsed() > Duration::from_secs(10) || !supervisor.any_running() {
            eprintln!(
                "glaze-session: glaze-x11 did not open {} in time",
                control.display()
            );
            return ExitCode::FAILURE;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    eprintln!("glaze-session: glaze-x11 is up ({})", control.display());

    let mut components = default_components("x11");
    if !glaze_service::registry::program_exists("xss-lock") {
        eprintln!("glaze-session: xss-lock is not installed; no lock before suspend");
        components.retain(|c| c.name != "xss-lock");
    }
    if let Some(agent) = polkit_agent(|p| std::path::Path::new(p).is_file()) {
        let before_shell = components
            .iter()
            .position(|c| c.name == "glaze-shell")
            .unwrap();
        components.insert(
            before_shell,
            glaze_session::Component::new("polkit-agent", agent).no_respawn(),
        );
    }
    for name in supervisor.start(components) {
        eprintln!("glaze-session: failed to start component '{name}'");
    }
    install_signal_handlers();
    println!(
        "glaze-session: X11 session started (id {})",
        plan.session_id
    );

    let mut last_crash: Option<std::time::Instant> = None;
    'session: while !shutdown_requested() {
        for (name, status) in supervisor.poll() {
            eprintln!("glaze-session: component '{name}' exited with {status:?}");
            if name != "glaze-x11" {
                continue;
            }
            if status.success() || shutdown_requested() {
                break 'session;
            }
            if x11_should_restart(last_crash.map(|t| t.elapsed())) {
                last_crash = Some(std::time::Instant::now());
                eprintln!("glaze-session: glaze-x11 crashed ({status}); restarting it once");
                if supervisor.restart("glaze-x11") {
                    continue;
                }
            }
            eprintln!("glaze-session: glaze-x11 crashed again ({status}); ending the session");
            break 'session;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    supervisor.stop_all();
    println!("glaze-session: session stopped");
    ExitCode::SUCCESS
}

/// Restart glaze-x11 unless it already crashed less than a minute ago.
#[cfg_attr(not(unix), allow(dead_code))]
fn x11_should_restart(since_last_crash: Option<Duration>) -> bool {
    since_last_crash.is_none_or(|d| d >= Duration::from_secs(60))
}

/// Install best-effort SIGINT/SIGTERM handling so `run` shuts components down
/// cleanly. On non-Unix platforms we simply rely on process termination.
#[cfg(unix)]
fn install_signal_handlers() {
    unsafe {
        signal(SIGINT, handle_signal);
        signal(SIGTERM, handle_signal);
    }
}

#[cfg(unix)]
extern "C" fn handle_signal(_sig: i32) {
    // Async-signal-safe: only an atomic store.
    SHUTDOWN.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
static SHUTDOWN: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
fn shutdown_requested() -> bool {
    SHUTDOWN.load(Ordering::Relaxed)
}

#[cfg(unix)]
const SIGINT: i32 = 2;
#[cfg(unix)]
const SIGTERM: i32 = 15;

#[cfg(unix)]
extern "C" {
    // True function-pointer type avoids an `as usize` cast (and its lint).
    fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
}

#[cfg(not(unix))]
fn install_signal_handlers() {}

#[cfg(not(unix))]
fn shutdown_requested() -> bool {
    false
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || has_flag(&args, "-h") || has_flag(&args, "--help") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    for dir in glaze_common::paths::migrate_legacy_dirs() {
        eprintln!(
            "[glaze-session] migrated legacy FeDe settings into {}",
            dir.display()
        );
    }
    match args[0].as_str() {
        "env" => cmd_env(&args[1..]),
        "check" => cmd_check(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "status" => {
            // Without a live supervisor in this process, report the environment.
            let plan = SessionPlan::build(std::env::var("XDG_SESSION_ID").ok(), "auto");
            let json = serde_json::json!({
                "session_id": plan.session_id,
                "vars": plan.vars,
            });
            println!("{}", serde_json::to_string_pretty(&json).unwrap());
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("glaze-session: unknown subcommand '{other}'\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod polkit_tests {
    use super::polkit_agent;
    use super::resolve_backend;
    use super::x11_should_restart;
    use std::time::Duration;

    #[test]
    fn auto_starts_a_compositor_only_without_a_display() {
        let auto = |display| resolve_backend("auto".into(), display);
        assert_eq!(auto(None), "glaze");
        assert_eq!(auto(Some("")), "glaze");
        assert_eq!(auto(Some("wayland-1")), "auto");
        assert_eq!(resolve_backend("sway".into(), None), "sway");
        assert_eq!(resolve_backend("none".into(), None), "none");
    }

    #[test]
    fn glaze_x11_restarts_once_per_minute() {
        assert!(x11_should_restart(None));
        assert!(!x11_should_restart(Some(Duration::from_secs(20))));
        assert!(x11_should_restart(Some(Duration::from_secs(61))));
    }

    #[test]
    fn prefers_mate_then_falls_back() {
        assert_eq!(polkit_agent(|_| false), None);
        assert_eq!(
            polkit_agent(|p| p.ends_with("lxqt-policykit-agent")),
            Some("/usr/bin/lxqt-policykit-agent")
        );
        assert_eq!(
            polkit_agent(|_| true),
            Some("/usr/libexec/polkit-mate-authentication-agent-1")
        );
    }
}
