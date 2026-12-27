//! `glaze-session run` with stand-in components, on a system without Sway.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("glaze-run-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["bin", "run", "home"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    // The components that live as long as the session.
    program(&dir, "glaze-service", "exec /bin/sleep 60");
    program(&dir, "glaze-shell", "exec /bin/sleep 60");
    dir
}

fn program(dir: &Path, name: &str, body: &str) {
    let path = dir.join("bin").join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Run a session that must end by itself. `None` when it was still there after 15 s.
fn run(dir: &Path, args: &[&str]) -> Option<ExitStatus> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_glaze-session"))
        .arg("run")
        .args(["--profile", "full"])
        .args(args)
        .env_clear()
        .env("PATH", dir.join("bin"))
        .env("HOME", dir.join("home"))
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // SIGTERM, so the session stops its components too.
    let _ = Command::new("/bin/kill")
        .arg(child.id().to_string())
        .status();
    let _ = child.wait();
    None
}

#[test]
fn ends_when_the_compositor_fails_and_sway_is_missing() {
    let dir = scratch("no-sway");
    program(&dir, "glaze-compositor", "exit 1");
    let status = run(&dir, &["--backend", "glaze"]).expect("the session stayed without a display");
    assert!(!status.success());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_recent_crash_does_not_lock_out_a_system_without_sway() {
    let dir = scratch("marker");
    let state = dir.join("home/.local/state/glaze");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("compositor-failed"), "crashed\n").unwrap();
    program(&dir, "glaze-compositor", "echo > \"$HOME/started\"; exit 1");
    run(&dir, &["--backend", "glaze"]).expect("the session stayed without a display");
    assert!(
        dir.join("home/started").exists(),
        "the compositor was not tried"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_missing_sway_ends_the_sway_session() {
    let dir = scratch("sway");
    let status = run(&dir, &["--backend", "sway"]).expect("the session stayed without a display");
    assert!(!status.success());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_login_without_a_backend_starts_the_glaze_compositor() {
    let dir = scratch("auto");
    program(&dir, "glaze-compositor", "echo > \"$HOME/started\"; exit 1");
    run(&dir, &[]).expect("the session stayed without a display");
    assert!(
        dir.join("home/started").exists(),
        "no compositor was started"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
