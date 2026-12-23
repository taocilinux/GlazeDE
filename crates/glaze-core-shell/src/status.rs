//! What the taskbar flyouts show, and the thread that reads and changes it.
//!
//! Everything here can block (a D-Bus call, `wpctl`, the service socket), so
//! it runs away from the compositor's loop. The thread reads often while a
//! flyout is open and rarely otherwise, and only reports a real change.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use glaze_common::ipc::Request;
use glaze_common::model::NotificationInfo;
use glaze_service::tray::TrayStatus;
#[cfg(unix)]
use glaze_shell_core::status_feed::poll_status;
use glaze_shell_core::tray::TrayItem;

const SINK: &str = "@DEFAULT_AUDIO_SINK@";
const IDLE: Duration = Duration::from_secs(5);
const OPEN: Duration = Duration::from_secs(1);
/// `wpctl` is a new process each time, so the idle taskbar asks less often.
const IDLE_VOLUME_EVERY: u32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub wireless: bool,
    /// Connection name when NetworkManager gives one.
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// How many [`Control`]s were handled before this was read.
    pub ack: u64,
    /// Percent and muted. `None` without a sound device.
    pub volume: Option<(u32, bool)>,
    pub brightness: Option<u32>,
    /// Percent and charging. `None` without a battery.
    pub battery: Option<(u32, bool)>,
    pub network: Option<Link>,
    /// Radio on or off. `None` without the hardware.
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    pub tray: Vec<TrayItem>,
    /// Oldest first, as the service stores them.
    pub notifications: Vec<NotificationInfo>,
    pub unread: usize,
    /// `None` when the notification service is not running.
    pub dnd: Option<bool>,
}

/// A change asked for in a flyout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    Volume(u32),
    Mute(bool),
    Brightness(u32),
    Wifi(bool),
    Bluetooth(bool),
    DoNotDisturb(bool),
    /// Remove one notification, or all of them.
    Dismiss(Option<u32>),
    /// Run a notification's default action.
    Open(u32),
    MarkRead,
    /// Activate a tray item by id.
    Tray(String),
    /// A flyout opened or closed: read more or less often.
    Watch(bool),
}

/// Start the thread. It ends when the returned sender is dropped or `report`
/// returns false.
pub fn start(
    mut report: impl FnMut(Status) -> bool + Send + 'static,
) -> std::io::Result<mpsc::Sender<Control>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("core-status".into())
        .spawn(move || {
            let mut last: Option<Status> = None;
            let (mut ack, mut open, mut turn) = (0, false, 0u32);
            loop {
                let mut now = read(open, last.as_ref().filter(|_| turn != 0));
                now.ack = ack;
                turn = (turn + 1) % IDLE_VOLUME_EVERY;
                if last.as_ref() != Some(&now) {
                    if !report(now.clone()) {
                        return;
                    }
                    last = Some(now);
                }
                let first = match rx.recv_timeout(if open { OPEN } else { IDLE }) {
                    Ok(c) => c,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                let batch: Vec<_> = std::iter::once(first).chain(rx.try_iter()).collect();
                ack += batch.len() as u64;
                turn = 0;
                for c in latest(batch) {
                    if let Control::Watch(on) = c {
                        open = on;
                    }
                    apply(&c);
                }
            }
        })?;
    Ok(tx)
}

/// A drag queues many levels. Only the last one of each kind matters.
fn latest(batch: Vec<Control>) -> Vec<Control> {
    let level = |c: &Control| {
        matches!(c, Control::Volume(_) | Control::Brightness(_)).then(|| std::mem::discriminant(c))
    };
    let mut out: Vec<Control> = Vec::new();
    for c in batch {
        if let Some(kind) = level(&c) {
            out.retain(|o| level(o) != Some(kind));
        }
        out.push(c);
    }
    out
}

fn output(tool: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(tool)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn text(path: impl AsRef<Path>) -> Option<String> {
    Some(std::fs::read_to_string(path).ok()?.trim().to_owned())
}

fn number(path: impl AsRef<Path>) -> Option<u64> {
    text(path)?.parse().ok()
}

fn dirs(path: &str) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(path)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// `keep` is the last reading while idle: its volume is reused.
fn read(open: bool, keep: Option<&Status>) -> Status {
    let mut s = Status {
        volume: match keep.filter(|_| !open) {
            Some(k) => k.volume,
            None => volume().or_else(|| {
                // PipeWire can miss one request on a busy machine, which would show as muted.
                std::thread::sleep(Duration::from_millis(200));
                volume()
            }),
        },
        brightness: brightness(),
        battery: battery(),
        network: network(open, keep),
        wifi: radio("wlan"),
        bluetooth: radio("bluetooth"),
        ..Status::default()
    };
    if let Ok(feed) = service() {
        s.unread = feed.badge.unread_count();
        s.dnd = Some(feed.dnd);
        s.tray = feed
            .tray
            .iter()
            .filter(|t| t.status != TrayStatus::Passive)
            .cloned()
            .collect();
        s.notifications = feed.notifications;
    }
    s
}

#[cfg(unix)]
fn service() -> Result<glaze_shell_core::status_feed::StatusSnapshot, String> {
    let mut client = glaze_shell_core::socket_client::UnixSocketClient::new();
    poll_status(&mut client).map_err(|e| e.to_string())
}

#[cfg(unix)]
fn ask(request: Request) {
    let _ =
        glaze_service::ipc_server::request_once(&glaze_common::paths::control_socket(), &request);
}

#[cfg(not(unix))]
fn service() -> Result<glaze_shell_core::status_feed::StatusSnapshot, String> {
    Err("no control socket".into())
}

#[cfg(not(unix))]
fn ask(_: Request) {}

fn volume() -> Option<(u32, bool)> {
    parse_volume(&output("wpctl", &["get-volume", SINK])?)
}

/// `Volume: 0.45 [MUTED]`
fn parse_volume(out: &str) -> Option<(u32, bool)> {
    let v: f64 = out.split_whitespace().nth(1)?.parse().ok()?;
    Some((
        (v * 100.0).round().clamp(0.0, 100.0) as u32,
        out.contains("MUTED"),
    ))
}

fn brightness() -> Option<u32> {
    dirs("/sys/class/backlight").iter().find_map(|d| {
        let max = number(d.join("max_brightness")).filter(|m| *m > 0)?;
        Some((number(d.join("brightness"))? * 100 / max).min(100) as u32)
    })
}

fn battery() -> Option<(u32, bool)> {
    dirs("/sys/class/power_supply").iter().find_map(|d| {
        // A mouse or a headset is a battery too, with scope "Device".
        if text(d.join("type"))? != "Battery"
            || text(d.join("scope")).is_some_and(|s| s == "Device")
        {
            return None;
        }
        let percent = number(d.join("capacity"))?.min(100) as u32;
        let charging = text(d.join("status")).is_some_and(|s| s == "Charging" || s == "Full");
        Some((percent, charging))
    })
}

/// The first physical interface with a link, cable before Wi-Fi.
fn network(open: bool, keep: Option<&Status>) -> Option<Link> {
    let up: Vec<_> = dirs("/sys/class/net")
        .into_iter()
        .filter(|d| {
            d.join("device").exists() && text(d.join("operstate")).is_some_and(|s| s == "up")
        })
        .collect();
    let wireless = |d: &Path| d.join("wireless").exists() || d.join("phy80211").exists();
    let dev = up.iter().find(|d| !wireless(d)).or(up.first())?;
    let is_wireless = wireless(dev);
    let name = if open {
        let device = dev.file_name()?.to_str()?;
        output(
            "nmcli",
            &["-g", "GENERAL.CONNECTION", "device", "show", device],
        )
        .map(|n| n.replace("\\:", ":").replace("\\\\", "\\"))
        .filter(|n| !n.is_empty())
    } else {
        keep.and_then(|k| k.network.as_ref())
            .filter(|l| l.wireless == is_wireless)
            .and_then(|l| l.name.clone())
    };
    Some(Link {
        wireless: is_wireless,
        name,
    })
}

/// Whether any radio of this kind is on, from the kernel's rfkill switches.
fn radio(kind: &str) -> Option<bool> {
    dirs("/sys/class/rfkill")
        .iter()
        .filter(|d| text(d.join("type")).is_some_and(|t| t == kind))
        .map(|d| [d.join("soft"), d.join("hard")].map(|p| number(p) == Some(0)) == [true, true])
        .reduce(|a, b| a || b)
}

/// One `struct rfkill_event`: change every radio of `kind` (1 Wi-Fi, 2 Bluetooth).
fn rfkill_event(kind: u8, on: bool) -> [u8; 8] {
    const CHANGE_ALL: u8 = 3;
    [0, 0, 0, 0, kind, CHANGE_ALL, u8::from(!on), 0]
}

fn set_radio(kind: u8, on: bool) {
    use std::io::Write;
    // logind lets the person at the screen write here. When it doesn't, the
    // next reading puts the switch back.
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open("/dev/rfkill") {
        let _ = f.write_all(&rfkill_event(kind, on));
    }
}

/// Split a tray id into its bus name and object path. Both come from another
/// program, so anything that isn't plainly one of each is refused.
fn tray_address(id: &str) -> Option<(&str, &str)> {
    let at = id.find(":/")?;
    let (name, path) = (&id[..at], &id[at + 1..]);
    let ok = |s: &str, extra: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    (!name.is_empty() && !name.starts_with('-') && ok(name, ":._-") && ok(path, "/_"))
        .then_some((name, path))
}

fn apply(c: &Control) {
    let percent = |v: &u32| format!("{}%", v.min(&100));
    match c {
        Control::Volume(v) => {
            output("wpctl", &["set-volume", SINK, &percent(v)]);
            output("wpctl", &["set-mute", SINK, "0"]);
        }
        Control::Mute(on) => {
            output("wpctl", &["set-mute", SINK, if *on { "1" } else { "0" }]);
        }
        Control::Brightness(v) => {
            output(
                "brightnessctl",
                &["-c", "backlight", "-n", "set", &percent(v)],
            );
        }
        Control::Wifi(on) => set_radio(1, *on),
        Control::Bluetooth(on) => set_radio(2, *on),
        Control::DoNotDisturb(enabled) => ask(Request::SetDoNotDisturb { enabled: *enabled }),
        Control::Dismiss(id) => ask(Request::DismissNotifications { id: *id }),
        Control::Open(id) => ask(Request::InvokeNotificationAction {
            id: *id,
            key: "default".into(),
        }),
        Control::MarkRead => ask(Request::MarkNotificationsRead),
        Control::Tray(id) => {
            if let Some((name, path)) = tray_address(id) {
                output(
                    "busctl",
                    &[
                        "--user",
                        "--timeout=2",
                        "call",
                        name,
                        path,
                        "org.kde.StatusNotifierItem",
                        "Activate",
                        "ii",
                        "0",
                        "0",
                    ],
                );
            }
        }
        Control::Watch(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_wpctl_output() {
        assert_eq!(parse_volume("Volume: 0.45"), Some((45, false)));
        assert_eq!(parse_volume("Volume: 1.20 [MUTED]"), Some((100, true)));
        assert_eq!(parse_volume(""), None);
    }

    #[test]
    fn a_drag_keeps_only_its_last_level() {
        use Control::*;
        assert_eq!(
            latest(vec![
                Volume(1),
                Brightness(5),
                Volume(2),
                Mute(true),
                Volume(3)
            ]),
            [Brightness(5), Mute(true), Volume(3)]
        );
    }

    #[test]
    fn tray_ids_split_into_name_and_path() {
        assert_eq!(
            tray_address(":1.45:/StatusNotifierItem"),
            Some((":1.45", "/StatusNotifierItem"))
        );
        assert_eq!(
            tray_address("org.kde.App-2:/a/b"),
            Some(("org.kde.App-2", "/a/b"))
        );
        for bad in ["", "name", ":/path", "--help:/x", "a b:/x", "a:/x;y"] {
            assert_eq!(tray_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn rfkill_event_blocks_and_unblocks() {
        assert_eq!(rfkill_event(1, false), [0, 0, 0, 0, 1, 3, 1, 0]);
        assert_eq!(rfkill_event(2, true), [0, 0, 0, 0, 2, 3, 0, 0]);
    }

    #[test]
    fn thread_reports_acks_and_stops_with_its_sender() {
        let (tx, rx) = mpsc::channel();
        let controls = start(move |s| tx.send(s).is_ok()).unwrap();
        let wait = Duration::from_secs(10);
        assert_eq!(rx.recv_timeout(wait).unwrap().ack, 0);
        controls.send(Control::Watch(false)).unwrap();
        assert_eq!(rx.recv_timeout(wait).unwrap().ack, 1);
        drop(controls);
        assert_eq!(rx.recv_timeout(wait), Err(RecvTimeoutError::Disconnected));
    }
}
