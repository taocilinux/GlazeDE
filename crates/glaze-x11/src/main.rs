//! glaze-x11: GlazeDE's window manager for Xorg.
//!
//! Same windows, frames, keys and control socket as glaze-compositor; the
//! policy lives in `glaze-wm` and this binary mirrors it onto X windows.

#[cfg(unix)]
mod atoms;
#[cfg(unix)]
mod client;
#[cfg(unix)]
mod composite;
#[cfg(unix)]
mod control;
#[cfg(unix)]
mod events;
#[cfg(unix)]
mod keys;
#[cfg_attr(not(unix), allow(dead_code))]
mod layer;
#[cfg(unix)]
mod state;

use std::process::ExitCode;

#[cfg(not(unix))]
fn main() -> ExitCode {
    eprintln!("glaze-x11: needs a Unix system with an X server");
    ExitCode::FAILURE
}

#[cfg(unix)]
use std::os::unix::io::AsRawFd;
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(unix)]
use tracing::{error, info};
#[cfg(unix)]
use x11rb::connection::Connection;

#[cfg(unix)]
static STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("GLAZE_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();
    if std::env::args().any(|a| a == "--version") {
        println!("glaze-x11 {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if std::env::args().nth(1).as_deref() == Some("lock") {
        return lock_request();
    }
    unsafe {
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, on_signal as *const () as libc::sighandler_t);
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e}");
            eprintln!("glaze-x11: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(unix)]
fn run() -> state::Res<()> {
    let mut g = state::Glaze::start(None)?;
    g.control = control::Server::bind()?;
    info!("running");
    let xfd = g.conn.stream().as_raw_fd();
    while g.running && !STOP.load(Ordering::SeqCst) {
        while let Some(ev) = g.conn.poll_for_event()? {
            g.handle(ev);
        }
        g.serve_control();
        if g.reap() {
            g.ipc_dirty = true;
        }
        g.flush_ipc_events();
        let mut frame_due = false;
        if let Some(c) = g.comp.as_mut() {
            if !c.paint(&g.conn) {
                let c = g.comp.take().expect("checked");
                c.stop(&g.conn, g.root);
                g.paint_root();
                g.repaint_all();
            } else {
                frame_due = c.dirty || c.animating();
            }
        }
        g.conn.flush()?;
        if !g.running {
            break;
        }
        let mut fds: Vec<libc::pollfd> = std::iter::once(xfd)
            .chain(g.control.fds())
            .map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        // Wake now and then to reap children (the locker, spawned apps).
        let timeout = if frame_due {
            composite::FRAME.as_millis() as i32
        } else if g.locker.is_some() || !g.children.is_empty() {
            250
        } else {
            2000
        };
        let r = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if r < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                return Err(err.into());
            }
        }
    }
    info!("exiting");
    g.shutdown();
    Ok(())
}

/// `glaze-x11 lock`: ask the running window manager to lock the screen.
/// xss-lock runs this before suspend and on `loginctl lock-session`.
#[cfg(unix)]
fn lock_request() -> ExitCode {
    use std::io::{BufRead, BufReader, Write};
    let path = std::env::var_os(glaze_wm::control::SOCKET_ENV)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(glaze_wm::control::default_socket_path);
    let reply = (|| -> std::io::Result<String> {
        let mut s = std::os::unix::net::UnixStream::connect(&path)?;
        s.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
        s.write_all(b"{\"kind\":\"lock\"}\n")?;
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line)?;
        Ok(line)
    })();
    match reply {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("glaze-x11: cannot reach {}: {e}", path.display());
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn lock_request() -> ExitCode {
    ExitCode::FAILURE
}
