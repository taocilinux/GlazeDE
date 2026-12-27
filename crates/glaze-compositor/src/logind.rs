//! Laptop lid and sleep, through logind on the system bus (DRM session only).
//!
//! Glaze takes a `handle-lid-switch` block inhibitor, so logind leaves the lid
//! to Glaze (as KDE and GNOME do) and Glaze applies Settings > Power: sleep,
//! hibernate, shut down or nothing. With an external monitor connected the
//! lid never acts: the laptop panel is just turned off
//! ([`crate::backend::udev::scan_connectors`]).
//!
//! It also takes a `sleep` delay inhibitor and locks the screen when logind
//! announces `PrepareForSleep`, so the desktop is never shown unlocked on
//! wake, whoever started the sleep. `loginctl lock-session` locks too, through
//! the `Lock` signal of this session.
//!
//! Without a system bus or logind (elogind) nothing is held and logind, if
//! any, keeps its own lid policy. If the compositor dies its inhibitors close
//! with it and logind takes the lid back.

use std::sync::mpsc;
use std::time::Duration;

use calloop::channel::{Channel, Sender};
use calloop::timer::{TimeoutAction, Timer};
use glaze_common::config::{GlazeConfig, LidAction};
use tracing::{info, warn};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedFd, OwnedObjectPath};

use crate::state::State;

const DEST: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
/// How long sleep waits for the lock (logind's InhibitDelayMaxSec is 5 s).
const LOCK_WAIT: Duration = Duration::from_secs(3);
/// Time for the first locked frame to reach the screen before sleep.
const LOCKED_FRAME: Duration = Duration::from_millis(250);

/// From the logind thread to the compositor.
pub enum Event {
    /// The machine is about to sleep. Send on the channel once locked.
    PrepareForSleep(mpsc::Sender<()>),
    /// `loginctl lock-session`, or anything else that asks logind for a lock.
    Lock,
}

pub struct Logind {
    conn: Connection,
    /// Held for the compositor's lifetime: logind leaves the lid to Glaze.
    lid_inhibitor: Option<OwnedFd>,
}

impl Logind {
    /// Connect, take the lid inhibitor and start the sleep watcher. `None`
    /// without a system bus.
    pub fn start(events: Sender<Event>) -> Option<Logind> {
        let conn = match Connection::system() {
            Ok(c) => c,
            Err(e) => {
                warn!(%e, "no system bus: logind keeps its own lid policy, no lock before sleep");
                return None;
            }
        };
        let lid_inhibitor = Proxy::new(&conn, DEST, PATH, MANAGER).ok().and_then(|p| {
            inhibit(
                &p,
                "handle-lid-switch",
                "Glaze applies Settings > Power",
                "block",
            )
        });
        if lid_inhibitor.is_some() {
            info!("logind: Glaze handles the laptop lid");
        }
        let (lock_conn, lock_events) = (conn.clone(), events.clone());
        let spawned = std::thread::Builder::new()
            .name("glaze-logind-lock".into())
            .spawn(move || watch_lock(&lock_conn, &lock_events));
        if let Err(e) = spawned {
            warn!(%e, "logind: cannot start the lock watcher");
        }
        let thread_conn = conn.clone();
        let spawned = std::thread::Builder::new()
            .name("glaze-logind".into())
            .spawn(move || watch_sleep(&thread_conn, &events));
        if let Err(e) = spawned {
            warn!(%e, "logind: cannot start the sleep watcher");
        }
        Some(Logind {
            conn,
            lid_inhibitor,
        })
    }

    /// Glaze, not logind, acts on the lid.
    pub fn owns_lid(&self) -> bool {
        self.lid_inhibitor.is_some()
    }

    /// Run a logind power method (`Suspend`, `Hibernate`, `PowerOff`) off
    /// the compositor thread: logind answers only after the sleep inhibitors
    /// are done, and those wait for the compositor.
    fn power(&self, method: &'static str) {
        let conn = self.conn.clone();
        let _ = std::thread::Builder::new()
            .name("glaze-logind-power".into())
            .spawn(move || {
                let res = Proxy::new(&conn, DEST, PATH, MANAGER)
                    .and_then(|p| p.call::<_, _, ()>(method, &(false,)));
                match res {
                    Ok(()) => info!(method, "logind: lid action"),
                    Err(e) => warn!(method, %e, "logind: lid action failed"),
                }
            });
    }
}

/// Take an inhibitor lock; it lasts while the returned fd is open.
fn inhibit(proxy: &Proxy<'_>, what: &str, why: &str, mode: &str) -> Option<OwnedFd> {
    match proxy.call::<_, _, OwnedFd>("Inhibit", &(what, "Glaze", why, mode)) {
        Ok(fd) => Some(fd),
        Err(e) => {
            warn!(what, mode, %e, "logind: inhibitor refused");
            None
        }
    }
}

/// The logind session of this process: `XDG_SESSION_ID` when logind knows it
/// (glaze-session makes one up when there is none), else the one it runs in.
fn session_path(manager: &Proxy<'_>, id: Option<&str>) -> zbus::Result<OwnedObjectPath> {
    if let Some(path) = id.and_then(|id| manager.call("GetSession", &(id,)).ok()) {
        return Ok(path);
    }
    manager.call("GetSessionByPID", &(std::process::id(),))
}

/// The lock watcher thread: pass on the `Lock` signals of this session.
fn watch_lock(conn: &Connection, events: &Sender<Event>) {
    let id = std::env::var("XDG_SESSION_ID").ok();
    let signals = Proxy::new(conn, DEST, PATH, MANAGER)
        .and_then(|manager| session_path(&manager, id.as_deref()))
        .and_then(|path| Proxy::new(conn, DEST, path, SESSION))
        .and_then(|session| session.receive_signal("Lock"));
    match signals {
        Ok(signals) => {
            for _ in signals {
                if events.send(Event::Lock).is_err() {
                    break; // compositor gone
                }
            }
        }
        Err(e) => warn!(%e, "logind: cannot watch for lock requests"),
    }
}

/// The sleep watcher thread: hold a delay inhibitor, and on `PrepareForSleep`
/// ask the compositor to lock, wait for it (bounded), then let sleep go.
fn watch_sleep(conn: &Connection, events: &Sender<Event>) {
    let proxy = match Proxy::new(conn, DEST, PATH, MANAGER) {
        Ok(p) => p,
        Err(e) => {
            warn!(%e, "logind: no manager proxy; no lock before sleep");
            return;
        }
    };
    let signals = match proxy.receive_signal("PrepareForSleep") {
        Ok(s) => s,
        Err(e) => {
            warn!(%e, "logind: cannot watch PrepareForSleep; no lock before sleep");
            return;
        }
    };
    let why = "Glaze locks the screen first";
    let mut delay = inhibit(&proxy, "sleep", why, "delay");
    for msg in signals {
        let Ok(going) = msg.body().deserialize::<bool>() else {
            continue;
        };
        if going {
            let (ack, locked) = mpsc::channel();
            if events.send(Event::PrepareForSleep(ack)).is_err() {
                break; // compositor gone
            }
            if locked.recv_timeout(LOCK_WAIT).is_err() {
                warn!("logind: the screen did not lock in time; sleeping anyway");
            }
            drop(delay.take());
        } else if delay.is_none() {
            delay = inhibit(&proxy, "sleep", why, "delay");
        }
    }
}

/// DRM connector names of built-in panels.
pub fn is_internal(output_name: &str) -> bool {
    ["eDP", "LVDS", "DSI"]
        .iter()
        .any(|p| output_name.starts_with(p))
}

impl State {
    /// Start logind and feed its events into the loop (DRM session).
    pub fn start_logind(&mut self) {
        let (tx, rx): (Sender<Event>, Channel<Event>) = calloop::channel::channel();
        let Some(logind) = Logind::start(tx) else {
            return;
        };
        let res = self.loop_handle.insert_source(rx, |ev, _, state| match ev {
            calloop::channel::Event::Msg(Event::PrepareForSleep(ack)) => {
                state.prepare_for_sleep(ack);
            }
            calloop::channel::Event::Msg(Event::Lock) => {
                info!("logind asks for a lock");
                state.start_locker();
            }
            calloop::channel::Event::Closed => {}
        });
        if let Err(e) = res {
            warn!(%e, "logind: event source");
            return;
        }
        self.logind = Some(logind);
    }

    fn prepare_for_sleep(&mut self, ack: mpsc::Sender<()>) {
        info!("going to sleep: locking the screen");
        if self.locked {
            let _ = ack.send(());
            return;
        }
        self.sleep_acks.push(ack);
        if !self.start_locker() {
            self.release_sleep();
        }
    }

    /// Let logind sleep once the locked frame is on screen. Called on lock.
    pub fn release_sleep(&mut self) {
        if self.sleep_acks.is_empty() {
            return;
        }
        let mut acks = std::mem::take(&mut self.sleep_acks);
        let res =
            self.loop_handle
                .insert_source(Timer::from_duration(LOCKED_FRAME), move |_, _, _| {
                    for a in acks.drain(..) {
                        let _ = a.send(());
                    }
                    TimeoutAction::Drop
                });
        if let Err(e) = res {
            warn!(%e, "logind: sleep release timer; sleep waits for the timeout");
        }
    }

    /// An external monitor is driven (the laptop panel then never matters).
    fn docked(&self) -> bool {
        self.outputs.iter().any(|o| !is_internal(&o.name()))
    }

    /// The lid opened or closed.
    pub fn on_lid(&mut self, closed: bool) {
        if self.lid_closed == closed {
            return;
        }
        self.lid_closed = closed;
        info!(closed, "laptop lid");
        // Docked: the panel goes off (closed) or comes back (open).
        crate::backend::udev::scan_connectors(self);
        self.lid_docked = self.docked();
        if closed && !self.lid_docked {
            self.lid_action();
        }
    }

    /// Monitors changed. Unplugging the last external monitor with the lid
    /// closed acts as closing the lid (as logind does).
    pub fn lid_after_hotplug(&mut self) {
        if !self.lid_closed {
            return;
        }
        let was = self.lid_docked;
        self.lid_docked = self.docked();
        if was && !self.lid_docked {
            self.lid_action();
        }
    }

    fn lid_action(&mut self) {
        let Some(logind) = self.logind.as_ref().filter(|l| l.owns_lid()) else {
            return; // logind applies its own policy
        };
        let action = GlazeConfig::load_from(&glaze_common::paths::config_file())
            .map(|c| c.power.lid())
            .unwrap_or(LidAction::Sleep);
        info!(action = action.id(), "lid closed");
        match action {
            LidAction::Sleep => logind.power("Suspend"),
            LidAction::Hibernate => logind.power("Hibernate"),
            LidAction::ShutDown => logind.power("PowerOff"),
            LidAction::Nothing => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use zbus::blocking::connection;
    use zbus::zvariant::ObjectPath;

    const MINE: &str = "/org/freedesktop/login1/session/_7";

    struct FakeManager;

    #[zbus::interface(name = "org.freedesktop.login1.Manager")]
    impl FakeManager {
        fn get_session(&self, id: &str) -> zbus::fdo::Result<ObjectPath<'static>> {
            match id {
                "7" => Ok(ObjectPath::from_static_str_unchecked(MINE)),
                _ => Err(zbus::fdo::Error::Failed("no such session".into())),
            }
        }

        #[zbus(name = "GetSessionByPID")]
        fn get_session_by_pid(&self, _pid: u32) -> ObjectPath<'static> {
            ObjectPath::from_static_str_unchecked("/org/freedesktop/login1/session/by_pid")
        }
    }

    struct Bus(Child);

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn a_lock_request_for_this_session_reaches_the_compositor() {
        let daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn();
        let Ok(mut daemon) = daemon.map(Bus) else {
            eprintln!("dbus-daemon is not installed; skipped");
            return;
        };
        let out = BufReader::new(daemon.0.stdout.take().unwrap());
        let address = out.lines().next().unwrap().unwrap();
        let logind = connection::Builder::address(address.as_str())
            .unwrap()
            .name(DEST)
            .unwrap()
            .serve_at(PATH, FakeManager)
            .unwrap()
            .build()
            .unwrap();
        let conn = connection::Builder::address(address.as_str())
            .unwrap()
            .build()
            .unwrap();

        let manager = Proxy::new(&conn, DEST, PATH, MANAGER).unwrap();
        assert_eq!(session_path(&manager, Some("7")).unwrap().as_str(), MINE);
        // The id glaze-session makes up is unknown to logind.
        for id in [Some("glaze-123"), None] {
            assert!(session_path(&manager, id)
                .unwrap()
                .as_str()
                .ends_with("by_pid"));
        }

        let (tx, rx) = calloop::channel::channel();
        let watched = session_path(&manager, None).unwrap();
        std::thread::spawn(move || watch_lock(&conn, &tx));
        // Repeat until the watcher has subscribed. Another session's request
        // goes first each time and must not count.
        let mut locked = false;
        for _ in 0..50 {
            for path in ["/org/freedesktop/login1/session/other", watched.as_str()] {
                logind
                    .emit_signal(None::<&str>, path, SESSION, "Lock", &())
                    .unwrap();
            }
            std::thread::sleep(Duration::from_millis(100));
            if matches!(rx.try_recv(), Ok(Event::Lock)) {
                locked = true;
                break;
            }
        }
        assert!(locked);
    }

    #[test]
    fn internal_panels_by_connector_name() {
        assert!(is_internal("eDP-1"));
        assert!(is_internal("LVDS-1"));
        assert!(is_internal("DSI-1"));
        assert!(!is_internal("HDMI-A-1"));
        assert!(!is_internal("DP-2"));
        assert!(!is_internal("Virtual-1"));
    }
}
