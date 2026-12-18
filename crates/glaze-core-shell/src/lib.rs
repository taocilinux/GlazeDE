//! Glaze Core shell: the taskbar, Start menu, right-click menu and wallpaper,
//! drawn by glaze-compositor itself instead of a GTK client.
//!
//! This crate is portable and has no Wayland code. It lays the shell out,
//! hit-tests pointer input and turns it into [`Action`]s, and keeps every
//! element (Start button, each task button, the clock, each Start row...) as
//! its own [`Layer`]: a CPU pixmap with a content hash and a serial. A layer
//! is re-rasterised only when its content changes; moving it (scrolling the
//! Start list) or animating its group (the Start slide and fade) never
//! re-rasterises. The compositor uploads a layer when its serial changes and
//! otherwise reuses the texture.
//!
//! Layout and colours follow the Windows 10 dark taskbar in
//! `docs/design/glaze-core-plan.md`.

pub mod draw;
pub mod wallpaper;

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use glaze_common::config::{CoreButtons, CoreConfig, CoreSearch, GlazeConfig};
use glaze_common::model::{AppEntry, WindowInfo};
use glaze_shell_core::taskbar::{merge_tasks, RunningPolicy, TaskEntry};
use glaze_shell_core::tasks::group_windows;
use tiny_skia::Pixmap;

use draw::{pal, Painter, Rgba};

pub const BAR_H: i32 = 40;
pub const START_W: i32 = 340;
pub const START_H: i32 = 560;
/// Start opens with this upward slide (px) plus a fade.
pub const START_SLIDE: f64 = 8.0;
const BTN_W: i32 = 48;
const SEARCH_W: i32 = 300;
const LABEL_W: i32 = 168;
const TRAY_W: i32 = 30;
const NOTIFY_W: i32 = 44;
const EDGE_W: i32 = 6;
const RAIL_W: i32 = 48;
const ROW_H: i32 = 32;
const HEAD_H: i32 = 26;
const MENU_W: i32 = 250;
const SUB_W: i32 = 230;
const MENU_ROW: i32 = 32;

/// Line icons, 24-unit viewBox, from the Core mockup.
mod ico {
    pub const SEARCH: &str =
        "<circle cx=\"10.5\" cy=\"10.5\" r=\"6.5\"/><path d=\"M15.5 15.5L21 21\"/>";
    pub const TASK_VIEW: &str =
        "<rect x=\"3\" y=\"6\" width=\"13\" height=\"12\"/><path d=\"M19 8v10M21.5 10v6\"/>";
    pub const CHEVRON: &str = "<path d=\"M7 14l5-5 5 5\"/>";
    pub const NETWORK: &str = "<path d=\"M2 9a15 15 0 0 1 20 0M5.5 12.5a10 10 0 0 1 13 0M9 16a5 5 0 0 1 6 0M12 19.5h0\"/>";
    pub const VOLUME: &str =
        "<path d=\"M4 9h4l5-4v14l-5-4H4zM16.5 9a4 4 0 0 1 0 6M19 6.5a8 8 0 0 1 0 11\"/>";
    pub const BATTERY: &str = "<path d=\"M3 8h15v8H3zM21 11v2M6 11v2M9 11v2\"/>";
    pub const NOTIFY: &str = "<path d=\"M4 4h16v12h-8l-4 4v-4H4z\"/>";
    pub const ACCOUNT: &str =
        "<circle cx=\"12\" cy=\"8\" r=\"4\"/><path d=\"M4 21c1.5-4 4.5-6 8-6s6.5 2 8 6\"/>";
    pub const SETTINGS: &str = "<circle cx=\"12\" cy=\"12\" r=\"3\"/><path d=\"M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1\"/>";
    pub const RING: &str = "<circle cx=\"12\" cy=\"12\" r=\"8\"/>";
    pub const POWER: &str = "<path d=\"M12 3v8M6.3 6.3a8 8 0 1 0 11.4 0\"/>";
    pub const APP: &str =
        "<rect x=\"3\" y=\"5\" width=\"18\" height=\"14\" rx=\"1\"/><path d=\"M3 9h18\"/>";
}

const TAOCI_MARK: &str =
    include_str!("../../../apps/glaze-shell/resources/taoci-symbol-small-on-dark.svg");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= f64::from(self.x)
            && y >= f64::from(self.y)
            && x < f64::from(self.x + self.w)
            && y < f64::from(self.y + self.h)
    }
}

/// Stacking groups, bottom to top. The compositor animates [`Group::Start`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    Wallpaper,
    Taskbar,
    Start,
    Menu,
}

/// One cached element.
pub struct Layer {
    pub key: u64,
    pub group: Group,
    pub rect: Rect,
    pub pixmap: Pixmap,
    /// Bumped whenever `pixmap` is re-rasterised.
    pub serial: u64,
    hash: u64,
}

/// What the compositor should do after an input event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Run this command line (field codes already removed).
    Launch(String),
    Activate(String),
    Minimize(String),
    ShowDesktop,
    TaskView,
    Settings,
    Logout,
    Reboot,
    PowerOff,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The event was for the shell; do not pass it to clients.
    pub consumed: bool,
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Target {
    Start,
    Search,
    TaskView,
    Task(usize),
    Tray(usize),
    Clock,
    Notify,
    ShowDesktop,
    Bar,
    StartBg,
    Row(usize),
    Rail(usize),
    MenuBg,
    MenuRow(usize),
    SubRow(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    Taskbar,
    Power,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Menu {
    kind: MenuKind,
    x: i32,
    /// Open submenu of the taskbar menu: 0 Search, 1 Taskbar buttons.
    sub: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Heading(char),
    App(usize),
}

#[derive(Hash)]
enum Content {
    Bar,
    Start {
        hover: bool,
        open: bool,
    },
    SearchBox {
        w: i32,
        hover: bool,
    },
    Icon {
        body: &'static str,
        w: i32,
        h: i32,
        size: u32,
        hover: bool,
    },
    Task {
        icon: Option<String>,
        label: Option<String>,
        w: i32,
        hover: bool,
        state: u8,
    },
    Clock {
        a: String,
        b: String,
        w: i32,
        hover: bool,
    },
    Edge {
        hover: bool,
    },
    StartBg,
    Heading {
        text: String,
    },
    Row {
        text: String,
        hover: bool,
    },
    MenuBg {
        w: i32,
        h: i32,
    },
    MenuRow {
        text: String,
        w: i32,
        arrow: bool,
        mark: bool,
        sel: bool,
        hover: bool,
    },
}

struct Elem {
    target: Target,
    group: Group,
    rect: Rect,
    content: Content,
}

pub struct CoreShell {
    cfg: CoreConfig,
    cfg_path: Option<PathBuf>,
    size: (i32, i32),
    painter: Painter,
    apps: Vec<AppEntry>,
    items: Vec<Item>,
    pinned: Vec<String>,
    windows: Vec<WindowInfo>,
    tasks: Vec<TaskEntry>,
    hover: Option<Target>,
    start_open: bool,
    scroll: i32,
    menu: Option<Menu>,
    clock: (String, String),
    battery: bool,
    logo: Option<Pixmap>,
    icons: HashMap<String, Option<Pixmap>>,
    line_icons: HashMap<(&'static str, u32), Option<Pixmap>>,
    elems: Vec<Elem>,
    layers: Vec<Layer>,
    wallpaper: Option<Layer>,
    serial: u64,
    dirty: bool,
}

/// `Exec=` without desktop-entry field codes (`%f`, `%U`, ...).
pub fn strip_field_codes(exec: &str) -> String {
    let mut out = String::new();
    let mut it = exec.chars().peekable();
    while let Some(c) = it.next() {
        if c == '%' {
            if it.next() == Some('%') {
                out.push('%');
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Start list: apps by name with a heading per first letter (`#` for
/// anything that is not a letter).
fn start_items(apps: &[AppEntry]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut last = None;
    for (i, a) in apps.iter().enumerate() {
        let c = a
            .name
            .chars()
            .next()
            .map(|c| c.to_uppercase().next().unwrap_or(c))
            .filter(|c| c.is_alphabetic())
            .unwrap_or('#');
        if last != Some(c) {
            items.push(Item::Heading(c));
            last = Some(c);
        }
        items.push(Item::App(i));
    }
    items
}

fn default_pins(apps: &[AppEntry]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for needle in ["files", "firefox", "terminal", "text", "store"] {
        if let Some(a) = apps
            .iter()
            .find(|a| a.id.to_ascii_lowercase().contains(needle) && !out.iter().any(|o| o == &a.id))
        {
            out.push(a.id.clone());
        }
    }
    out
}

fn hash_of<T: Hash>(t: &T) -> u64 {
    let mut h = DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

#[cfg(not(unix))]
fn local_clock() -> (String, String) {
    (String::new(), String::new())
}

#[cfg(unix)]
fn local_clock() -> (String, String) {
    let t = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    let h12 = match tm.tm_hour % 12 {
        0 => 12,
        h => h,
    };
    let ampm = if tm.tm_hour < 12 { "AM" } else { "PM" };
    (
        format!("{h12}:{:02} {ampm}", tm.tm_min),
        format!(
            "{:02}/{:02}/{}",
            tm.tm_mday,
            tm.tm_mon + 1,
            tm.tm_year + 1900
        ),
    )
}

/// Icon themes searched in order. Papirus is the Core app icon set: flat
/// glyphs with no plate, so they sit on the dark bar the way the mockup does.
const ICON_THEMES: [&str; 4] = ["Papirus-Dark", "Papirus", "hicolor", "Adwaita"];

/// Generic Papirus names for apps whose own icon is not in Papirus.
fn icon_aliases(name: &str) -> &'static [&'static str] {
    match name {
        "org.taoci.Files" => &["system-file-manager"],
        "org.taoci.Terminal" => &["utilities-terminal"],
        "org.taoci.Text" => &["accessories-text-editor"],
        "org.taoci.Store" => &["system-software-install", "org.gnome.Software"],
        "org.taoci.Calculator" => &["accessories-calculator"],
        "org.taoci.Monitor" => &["utilities-system-monitor"],
        "org.taoci.Viewer" => &["image-viewer"],
        "glaze-settings" | "org.glaze.Settings" => &["preferences-system"],
        _ => &[],
    }
}

/// Icon theme lookup for an `Icon=` value: an absolute path, else the
/// themes in [`ICON_THEMES`] (the name, then its Papirus aliases, per
/// theme, so Papirus wins over a plated hicolor icon), else pixmaps.
fn icon_path(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(name);
    if p.is_absolute() {
        return p.is_file().then_some(p);
    }
    icon_path_in(&["/usr/share/icons", "/usr/local/share/icons"], name).or_else(|| {
        [
            PathBuf::from(format!("/usr/share/pixmaps/{name}.png")),
            PathBuf::from(format!("/usr/share/pixmaps/{name}.svg")),
        ]
        .into_iter()
        .find(|p| p.is_file())
    })
}

fn icon_path_in(bases: &[&str], name: &str) -> Option<PathBuf> {
    let names: Vec<&str> = std::iter::once(name)
        .chain(icon_aliases(name).iter().copied())
        .collect();
    for theme in ICON_THEMES {
        for n in &names {
            for sub in [
                "scalable/apps",
                "48x48/apps",
                "32x32/apps",
                "64x64/apps",
                "256x256/apps",
            ] {
                for ext in ["svg", "png"] {
                    for base in bases {
                        let p = PathBuf::from(format!("{base}/{theme}/{sub}/{n}.{ext}"));
                        if p.is_file() {
                            return Some(p);
                        }
                    }
                }
            }
        }
    }
    None
}

/// The Start mark, drawn white: the Taoci brush mark on Taoci, the
/// os-release `LOGO=` image elsewhere, and a plain O ring (like Plasma's
/// neutral launcher) when the os-release is not recognised.
fn load_logo() -> Option<Pixmap> {
    let os = glaze_common::brand::OsRelease::load();
    let mut pm = None;
    if os.is_taoci() {
        pm = draw::svg(TAOCI_MARK, 20);
    } else if !os.logo.is_empty() {
        for p in [
            format!("/usr/share/pixmaps/{}.svg", os.logo),
            format!("/usr/share/pixmaps/{}.png", os.logo),
            format!("/usr/share/icons/hicolor/scalable/apps/{}.svg", os.logo),
            format!("/usr/share/icons/hicolor/48x48/apps/{}.png", os.logo),
        ] {
            let p = PathBuf::from(p);
            if p.is_file() {
                pm = draw::image_file(&p, 20);
                if pm.is_some() {
                    break;
                }
            }
        }
    }
    let mut pm = pm.or_else(|| draw::line_icon(ico::RING, 20, 2.2))?;
    draw::whiten(&mut pm);
    Some(pm)
}

impl CoreShell {
    /// A shell with the given settings and app list (tests, or callers that
    /// discovered apps themselves). `cfg_path` is where menu choices are saved.
    pub fn with_apps(cfg: CoreConfig, cfg_path: Option<PathBuf>, mut apps: Vec<AppEntry>) -> Self {
        apps.retain(|a| !a.no_display);
        apps.sort_by_key(|a| a.name.to_lowercase());
        let pinned = if cfg.pinned.is_empty() {
            default_pins(&apps)
        } else {
            cfg.pinned.clone()
        };
        let battery = std::fs::read_dir("/sys/class/power_supply")
            .map(|d| {
                d.flatten()
                    .any(|e| e.file_name().to_string_lossy().starts_with("BAT"))
            })
            .unwrap_or(false);
        let mut s = CoreShell {
            cfg,
            cfg_path,
            size: (0, 0),
            painter: Painter::new(),
            items: start_items(&apps),
            apps,
            pinned,
            windows: Vec::new(),
            tasks: Vec::new(),
            hover: None,
            start_open: false,
            scroll: 0,
            menu: None,
            clock: local_clock(),
            battery,
            logo: None,
            icons: HashMap::new(),
            line_icons: HashMap::new(),
            elems: Vec::new(),
            layers: Vec::new(),
            wallpaper: None,
            serial: 0,
            dirty: true,
        };
        s.logo = load_logo();
        s.tasks = merge_tasks(&s.pinned, &[], RunningPolicy::Merge);
        s
    }

    /// Load `[core]` from the user's config.toml and the installed apps.
    pub fn load() -> Self {
        let path = glaze_common::paths::config_file();
        let cfg = GlazeConfig::load_from(&path).unwrap_or_default();
        let reg = glaze_service::registry::AppRegistry::discover(
            glaze_service::registry::DiscoverOptions::default(),
        );
        Self::with_apps(cfg.core, Some(path), reg.apps().to_vec())
    }

    pub fn config(&self) -> &CoreConfig {
        &self.cfg
    }

    pub fn start_open(&self) -> bool {
        self.start_open
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    /// Output size in logical pixels. Rebuilds the wallpaper on change.
    pub fn set_size(&mut self, w: i32, h: i32) {
        if self.size != (w, h) {
            self.size = (w, h);
            self.wallpaper = None;
            self.dirty = true;
        }
    }

    /// The live windows, as the control socket reports them.
    pub fn set_windows(&mut self, windows: Vec<WindowInfo>) {
        if windows != self.windows {
            self.tasks = merge_tasks(&self.pinned, &group_windows(&windows), RunningPolicy::Merge);
            self.windows = windows;
            self.dirty = true;
        }
    }

    /// Once a second or so: true when the clock text changed.
    pub fn tick(&mut self) -> bool {
        let c = local_clock();
        if c != self.clock {
            self.clock = c;
            self.dirty = true;
            return true;
        }
        false
    }

    /// The wallpaper layer for the current size, decoded on first use.
    pub fn wallpaper(&mut self, configured: Option<&std::path::Path>) -> Option<&Layer> {
        if self.wallpaper.is_none() && self.size.0 > 0 {
            let pm = wallpaper::find(configured)
                .and_then(|p| wallpaper::load_cover(&p, self.size.0 as u32, self.size.1 as u32))?;
            self.serial += 1;
            self.wallpaper = Some(Layer {
                key: hash_of(&"wallpaper"),
                group: Group::Wallpaper,
                rect: Rect::new(0, 0, self.size.0, self.size.1),
                pixmap: pm,
                serial: self.serial,
                hash: 0,
            });
        }
        self.wallpaper.as_ref()
    }

    /// Lay out and re-rasterise what changed; returns the layers bottom to top.
    pub fn layers(&mut self) -> &[Layer] {
        if self.dirty {
            self.dirty = false;
            self.elems = self.layout();
            self.sync_layers();
        }
        &self.layers
    }

    /// Height reserved at the bottom of the output for the taskbar.
    pub fn exclusive_bottom(&self) -> i32 {
        BAR_H
    }

    fn bar_y(&self) -> i32 {
        self.size.1 - BAR_H
    }

    fn start_rect(&self) -> Rect {
        let h = START_H.min(self.size.1 - BAR_H);
        Rect::new(0, self.bar_y() - h, START_W, h)
    }

    fn task_widths(&mut self, avail: i32) -> Vec<(i32, bool)> {
        let n = self.tasks.len() as i32;
        let running: Vec<bool> = self.tasks.iter().map(|t| t.running).collect();
        match self.cfg.buttons {
            CoreButtons::IconsOnly => running.iter().map(|_| (BTN_W, false)).collect(),
            CoreButtons::LabelsWhenRoom => {
                let labelled = running.iter().filter(|r| **r).count() as i32;
                let need = labelled * LABEL_W + (n - labelled) * BTN_W;
                let room = need <= avail;
                running
                    .iter()
                    .map(|r| {
                        if *r && room {
                            (LABEL_W, true)
                        } else {
                            (BTN_W, false)
                        }
                    })
                    .collect()
            }
            CoreButtons::AlwaysLabels => {
                let w = if n == 0 {
                    LABEL_W
                } else {
                    (avail / n).clamp(BTN_W, LABEL_W)
                };
                running.iter().map(|_| (w, w > BTN_W + 40)).collect()
            }
        }
    }

    fn layout(&mut self) -> Vec<Elem> {
        let (sw, _) = self.size;
        let y = self.bar_y();
        let hv = |t: Target, h: Option<Target>| h == Some(t);
        let h = self.hover;
        let mut out = Vec::new();
        out.push(Elem {
            target: Target::Bar,
            group: Group::Taskbar,
            rect: Rect::new(0, y, sw, BAR_H),
            content: Content::Bar,
        });
        let mut x = 0;
        out.push(Elem {
            target: Target::Start,
            group: Group::Taskbar,
            rect: Rect::new(x, y, BTN_W, BAR_H),
            content: Content::Start {
                hover: hv(Target::Start, h),
                open: self.start_open,
            },
        });
        x += BTN_W;
        match self.cfg.search {
            CoreSearch::Box => {
                out.push(Elem {
                    target: Target::Search,
                    group: Group::Taskbar,
                    rect: Rect::new(x, y, SEARCH_W, BAR_H),
                    content: Content::SearchBox {
                        w: SEARCH_W,
                        hover: hv(Target::Search, h),
                    },
                });
                x += SEARCH_W;
            }
            CoreSearch::Icon => {
                out.push(Elem {
                    target: Target::Search,
                    group: Group::Taskbar,
                    rect: Rect::new(x, y, BTN_W, BAR_H),
                    content: Content::Icon {
                        body: ico::SEARCH,
                        w: BTN_W,
                        h: BAR_H,
                        size: 17,
                        hover: hv(Target::Search, h),
                    },
                });
                x += BTN_W;
            }
            CoreSearch::Hidden => {}
        }
        out.push(Elem {
            target: Target::TaskView,
            group: Group::Taskbar,
            rect: Rect::new(x, y, BTN_W, BAR_H),
            content: Content::Icon {
                body: ico::TASK_VIEW,
                w: BTN_W,
                h: BAR_H,
                size: 18,
                hover: hv(Target::TaskView, h),
            },
        });
        x += BTN_W;

        // Right side, from the edge inwards.
        let mut r = sw - EDGE_W;
        out.push(Elem {
            target: Target::ShowDesktop,
            group: Group::Taskbar,
            rect: Rect::new(r, y, EDGE_W, BAR_H),
            content: Content::Edge {
                hover: hv(Target::ShowDesktop, h),
            },
        });
        r -= NOTIFY_W;
        out.push(Elem {
            target: Target::Notify,
            group: Group::Taskbar,
            rect: Rect::new(r, y, NOTIFY_W, BAR_H),
            content: Content::Icon {
                body: ico::NOTIFY,
                w: NOTIFY_W,
                h: BAR_H,
                size: 16,
                hover: hv(Target::Notify, h),
            },
        });
        let (a, b) = self.clock.clone();
        let cw = (self
            .painter
            .width(&a, 12.0)
            .max(self.painter.width(&b, 12.0))
            .ceil() as i32)
            + 20;
        r -= cw;
        out.push(Elem {
            target: Target::Clock,
            group: Group::Taskbar,
            rect: Rect::new(r, y, cw, BAR_H),
            content: Content::Clock {
                a,
                b,
                w: cw,
                hover: hv(Target::Clock, h),
            },
        });
        let mut tray = vec![ico::CHEVRON, ico::NETWORK, ico::VOLUME];
        if self.battery {
            tray.push(ico::BATTERY);
        }
        r -= TRAY_W * tray.len() as i32;
        for (i, body) in tray.into_iter().enumerate() {
            out.push(Elem {
                target: Target::Tray(i),
                group: Group::Taskbar,
                rect: Rect::new(r + TRAY_W * i as i32, y, TRAY_W, BAR_H),
                content: Content::Icon {
                    body,
                    w: TRAY_W,
                    h: BAR_H,
                    size: 16,
                    hover: hv(Target::Tray(i), h),
                },
            });
        }

        let widths = self.task_widths((r - x).max(0));
        for (i, (w, label)) in widths.into_iter().enumerate() {
            if x + w > r {
                break;
            }
            let t = &self.tasks[i];
            let app = self
                .apps
                .iter()
                .find(|a| a.id == t.app_id || a.id.trim_end_matches(".desktop") == t.app_id);
            let name = app
                .map(|a| a.name.clone())
                .unwrap_or_else(|| t.label.clone());
            let icon = app
                .and_then(|a| a.icon.clone())
                .or_else(|| Some(t.app_id.clone()));
            let state = if t.focused {
                2
            } else if t.running {
                1
            } else {
                0
            };
            out.push(Elem {
                target: Target::Task(i),
                group: Group::Taskbar,
                rect: Rect::new(x, y, w, BAR_H),
                content: Content::Task {
                    icon,
                    label: label.then_some(name),
                    w,
                    hover: hv(Target::Task(i), h),
                    state,
                },
            });
            x += w;
        }

        if self.start_open {
            let sr = self.start_rect();
            out.push(Elem {
                target: Target::StartBg,
                group: Group::Start,
                rect: sr,
                content: Content::StartBg,
            });
            let rails = [ico::ACCOUNT, ico::SETTINGS, ico::POWER];
            for (i, body) in rails.into_iter().enumerate() {
                let ry = sr.y + sr.h - 6 - (3 - i as i32) * 46;
                out.push(Elem {
                    target: Target::Rail(i),
                    group: Group::Start,
                    rect: Rect::new(sr.x + 2, ry, 44, 44),
                    content: Content::Icon {
                        body,
                        w: 44,
                        h: 44,
                        size: 16,
                        hover: hv(Target::Rail(i), h),
                    },
                });
            }
            let (top, bottom) = (sr.y + 10, sr.y + sr.h - 10);
            let mut ry = top - self.scroll;
            let lw = START_W - RAIL_W - 6;
            for (i, item) in self.items.iter().enumerate() {
                let ih = match item {
                    Item::Heading(_) => HEAD_H,
                    Item::App(_) => ROW_H,
                };
                if ry >= top && ry + ih <= bottom {
                    let rect = Rect::new(sr.x + RAIL_W, ry, lw, ih);
                    let content = match item {
                        Item::Heading(c) => Content::Heading {
                            text: c.to_string(),
                        },
                        Item::App(a) => Content::Row {
                            text: self.apps[*a].name.clone(),
                            hover: hv(Target::Row(i), h),
                        },
                    };
                    out.push(Elem {
                        target: Target::Row(i),
                        group: Group::Start,
                        rect,
                        content,
                    });
                }
                ry += ih;
            }
        }

        if let Some(m) = self.menu {
            let bottom = y - 6;
            let rows = self.menu_rows(m.kind);
            let mh = rows.len() as i32 * MENU_ROW + 8;
            let mw = if m.kind == MenuKind::Power {
                200
            } else {
                MENU_W
            };
            let mx = m.x.clamp(0, (sw - mw - SUB_W - 2).max(0));
            out.push(Elem {
                target: Target::MenuBg,
                group: Group::Menu,
                rect: Rect::new(mx, bottom - mh, mw, mh),
                content: Content::MenuBg { w: mw, h: mh },
            });
            for (i, text) in rows.into_iter().enumerate() {
                out.push(Elem {
                    target: Target::MenuRow(i),
                    group: Group::Menu,
                    rect: Rect::new(
                        mx + 1,
                        bottom - mh + 4 + i as i32 * MENU_ROW,
                        mw - 2,
                        MENU_ROW,
                    ),
                    content: Content::MenuRow {
                        text: text.to_string(),
                        w: mw - 2,
                        arrow: m.kind == MenuKind::Taskbar,
                        mark: false,
                        sel: m.sub == Some(i),
                        hover: hv(Target::MenuRow(i), h),
                    },
                });
            }
            if let Some(sub) = m.sub {
                let opts = self.sub_rows(sub);
                let sh = opts.len() as i32 * MENU_ROW + 8;
                let sx = mx + mw + 2;
                out.push(Elem {
                    target: Target::MenuBg,
                    group: Group::Menu,
                    rect: Rect::new(sx, bottom - sh, SUB_W, sh),
                    content: Content::MenuBg { w: SUB_W, h: sh },
                });
                for (i, (text, on)) in opts.into_iter().enumerate() {
                    out.push(Elem {
                        target: Target::SubRow(i),
                        group: Group::Menu,
                        rect: Rect::new(
                            sx + 1,
                            bottom - sh + 4 + i as i32 * MENU_ROW,
                            SUB_W - 2,
                            MENU_ROW,
                        ),
                        content: Content::MenuRow {
                            text: text.to_string(),
                            w: SUB_W - 2,
                            arrow: false,
                            mark: on,
                            sel: false,
                            hover: hv(Target::SubRow(i), h),
                        },
                    });
                }
            }
        }
        out
    }

    fn menu_rows(&self, kind: MenuKind) -> Vec<&'static str> {
        match kind {
            MenuKind::Taskbar => vec!["Search", "Taskbar buttons"],
            MenuKind::Power => vec!["Sign out", "Restart", "Shut down"],
        }
    }

    fn sub_rows(&self, sub: usize) -> Vec<(&'static str, bool)> {
        let (s, b) = (self.cfg.search, self.cfg.buttons);
        if sub == 0 {
            vec![
                ("Hidden", s == CoreSearch::Hidden),
                ("Show search icon", s == CoreSearch::Icon),
                ("Show search box", s == CoreSearch::Box),
            ]
        } else {
            vec![
                ("Always icons only", b == CoreButtons::IconsOnly),
                (
                    "Labels when there is room",
                    b == CoreButtons::LabelsWhenRoom,
                ),
                ("Always show labels", b == CoreButtons::AlwaysLabels),
            ]
        }
    }

    fn sync_layers(&mut self) {
        let elems = std::mem::take(&mut self.elems);
        let mut old: HashMap<u64, Layer> = self.layers.drain(..).map(|l| (l.key, l)).collect();
        let mut seen: HashMap<u64, u32> = HashMap::new();
        for e in &elems {
            let base = hash_of(&(e.group, e.target));
            let n = seen.entry(base).or_insert(0);
            let key = base ^ u64::from(*n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            *n += 1;
            let hash = hash_of(&(&e.content, e.rect.w, e.rect.h));
            let layer = match old.remove(&key) {
                Some(mut l) if l.hash == hash => {
                    l.rect = e.rect;
                    l
                }
                _ => {
                    self.serial += 1;
                    Layer {
                        key,
                        group: e.group,
                        rect: e.rect,
                        pixmap: self.raster(&e.content, e.rect),
                        serial: self.serial,
                        hash,
                    }
                }
            };
            self.layers.push(layer);
        }
        self.elems = elems;
    }

    fn line_icon(&mut self, body: &'static str, size: u32) -> Option<&Pixmap> {
        self.line_icons
            .entry((body, size))
            .or_insert_with(|| draw::line_icon(body, size, 1.5))
            .as_ref()
    }

    fn app_icon(&mut self, name: &str) -> Option<&Pixmap> {
        self.icons
            .entry(name.to_string())
            .or_insert_with(|| icon_path(name).and_then(|p| draw::image_file(&p, 24)))
            .as_ref()
    }

    fn raster(&mut self, c: &Content, r: Rect) -> Pixmap {
        let mut pm = draw::new_pixmap(r.w, r.h);
        let (w, h) = (r.w as f32, r.h as f32);
        let center = |pm: &mut Pixmap, icon: &Pixmap| {
            draw::blit(
                pm,
                icon,
                (r.w - icon.width() as i32) / 2,
                (r.h - icon.height() as i32) / 2,
            )
        };
        match c {
            Content::Bar => draw::fill(&mut pm, 0.0, 0.0, w, h, pal::BAR),
            Content::Start { hover, open } => {
                if *open {
                    draw::fill(&mut pm, 0.0, 0.0, w, h, pal::PRESSED);
                } else if *hover {
                    draw::fill(&mut pm, 0.0, 0.0, w, h, pal::HOVER);
                }
                if let Some(logo) = self.logo.clone() {
                    center(&mut pm, &logo);
                }
            }
            Content::SearchBox { w: bw, hover } => {
                draw::fill(&mut pm, 0.0, 0.0, *bw as f32, h, pal::FIELD_BORDER);
                let fill = if *hover {
                    Rgba::hex(0x242424, 255)
                } else {
                    pal::FIELD
                };
                draw::fill(&mut pm, 1.0, 1.0, *bw as f32 - 2.0, h - 2.0, fill);
                if let Some(i) = self.line_icon(ico::SEARCH, 15).cloned() {
                    draw::blit(&mut pm, &i, 12, (r.h - 15) / 2);
                }
                let lh = Painter::line_height(13.0);
                self.painter.text(
                    &mut pm,
                    "Type here to search",
                    37.0,
                    (h - lh) / 2.0,
                    13.0,
                    pal::TEXT2,
                    Some(*bw as f32 - 49.0),
                );
            }
            Content::Icon {
                body, size, hover, ..
            } => {
                if *hover {
                    if r.h == 44 {
                        draw::round_fill(&mut pm, 0.0, 0.0, w, h, 4.0, pal::HOVER);
                    } else {
                        draw::fill(&mut pm, 0.0, 0.0, w, h, pal::HOVER);
                    }
                }
                if let Some(i) = self.line_icon(body, *size).cloned() {
                    center(&mut pm, &i);
                }
            }
            Content::Task {
                icon,
                label,
                hover,
                state,
                ..
            } => {
                if *state == 2 {
                    draw::fill(&mut pm, 0.0, 0.0, w, h, pal::ACTIVE);
                } else if *hover {
                    draw::fill(&mut pm, 0.0, 0.0, w, h, pal::HOVER);
                }
                let img = icon
                    .as_deref()
                    .and_then(|n| self.app_icon(n).cloned())
                    .or_else(|| self.line_icon(ico::APP, 20).cloned());
                let ix = if label.is_some() { 13 } else { (r.w - 24) / 2 };
                if let Some(img) = img {
                    let off = (24 - img.width() as i32) / 2;
                    draw::blit(&mut pm, &img, ix + off, (r.h - img.height() as i32) / 2);
                }
                if let Some(text) = label {
                    let lh = Painter::line_height(13.0);
                    self.painter.text(
                        &mut pm,
                        text,
                        47.0,
                        (h - lh) / 2.0,
                        13.0,
                        pal::TEXT,
                        Some(w - 57.0),
                    );
                }
                match state {
                    2 => draw::fill(&mut pm, 0.0, h - 2.0, w, 2.0, pal::ACCENT),
                    1 => draw::fill(&mut pm, 0.0, h - 2.0, w, 2.0, pal::RUNNING),
                    _ => {}
                }
            }
            Content::Clock { a, b, hover, .. } => {
                if *hover {
                    draw::fill(&mut pm, 0.0, 0.0, w, h, pal::HOVER);
                }
                let lh = Painter::line_height(12.0);
                let top = (h - 2.0 * lh) / 2.0;
                for (i, s) in [a, b].into_iter().enumerate() {
                    let tw = self.painter.width(s, 12.0);
                    self.painter.text(
                        &mut pm,
                        s,
                        ((w - tw) / 2.0).floor(),
                        top + i as f32 * lh,
                        12.0,
                        pal::TEXT,
                        None,
                    );
                }
            }
            Content::Edge { hover } => {
                if *hover {
                    draw::fill(&mut pm, 0.0, 0.0, w, h, pal::HOVER);
                }
                draw::fill(&mut pm, 0.0, 0.0, 1.0, h, pal::EDGE);
            }
            Content::StartBg => {
                draw::fill(&mut pm, 0.0, 0.0, w, h, pal::BORDER);
                draw::fill(&mut pm, 1.0, 1.0, w - 2.0, h - 1.0, pal::MENU);
            }
            Content::Heading { text } => {
                self.painter
                    .text(&mut pm, text, 10.0, 10.0, 12.0, pal::TEXT2, None);
            }
            Content::Row { text, hover } => {
                if *hover {
                    draw::round_fill(&mut pm, 0.0, 0.0, w, h, 4.0, pal::ROW_HOVER);
                }
                let lh = Painter::line_height(13.0);
                self.painter.text(
                    &mut pm,
                    text,
                    10.0,
                    (h - lh) / 2.0,
                    13.0,
                    pal::TEXT,
                    Some(w - 20.0),
                );
            }
            Content::MenuBg { .. } => {
                draw::fill(&mut pm, 0.0, 0.0, w, h, pal::POPUP_BORDER);
                draw::fill(&mut pm, 1.0, 1.0, w - 2.0, h - 2.0, pal::POPUP);
            }
            Content::MenuRow {
                text,
                arrow,
                mark,
                sel,
                hover,
                ..
            } => {
                if *sel || *hover {
                    draw::fill(&mut pm, 0.0, 0.0, w, h, pal::HOVER);
                }
                let lh = Painter::line_height(13.0);
                let ty = (h - lh) / 2.0;
                let tx = if *arrow { 12.0 } else { 34.0 };
                if *mark {
                    draw::round_fill(
                        &mut pm,
                        14.0,
                        h / 2.0 - 3.0,
                        6.0,
                        6.0,
                        3.0,
                        pal::ACCENT_TEXT,
                    );
                }
                self.painter
                    .text(&mut pm, text, tx, ty, 13.0, pal::TEXT, Some(w - tx - 24.0));
                if *arrow {
                    self.painter
                        .text(&mut pm, "\u{203a}", w - 20.0, ty, 13.0, pal::TEXT, None);
                }
            }
        }
        pm
    }

    fn hit(&self, x: f64, y: f64) -> Option<Target> {
        // Topmost first: menu, Start, taskbar.
        let mut best: Option<(Group, Target)> = None;
        for e in &self.elems {
            if e.rect.contains(x, y) && best.is_none_or(|(g, _)| e.group >= g) {
                best = Some((e.group, e.target));
            }
        }
        best.map(|(_, t)| t)
    }

    /// Whether `(x, y)` is on a shell surface (taskbar, open Start or menu).
    pub fn covers(&self, x: f64, y: f64) -> bool {
        self.hit(x, y).is_some()
    }

    /// Pointer motion; true when something needs redrawing.
    pub fn pointer_motion(&mut self, x: f64, y: f64) -> bool {
        let t = self.hit(x, y);
        let mut changed = t != self.hover;
        self.hover = t;
        if let (Some(Target::MenuRow(i)), Some(m)) = (t, self.menu.as_mut()) {
            if m.kind == MenuKind::Taskbar && m.sub != Some(i) {
                m.sub = Some(i);
                changed = true;
            }
        }
        if changed {
            self.dirty = true;
        }
        changed
    }

    pub fn pointer_leave(&mut self) -> bool {
        self.pointer_motion(-1.0, -1.0)
    }

    /// Vertical scroll in logical px (positive = down); scrolls the Start list.
    pub fn scroll(&mut self, x: f64, y: f64, dy: f64) -> bool {
        if !self.start_open || !self.start_rect().contains(x, y) {
            return self.covers(x, y);
        }
        let total: i32 = self
            .items
            .iter()
            .map(|i| {
                if matches!(i, Item::Heading(_)) {
                    HEAD_H
                } else {
                    ROW_H
                }
            })
            .sum();
        let max = (total - (self.start_rect().h - 20)).max(0);
        let s = (self.scroll + dy.round() as i32).clamp(0, max);
        if s != self.scroll {
            self.scroll = s;
            self.dirty = true;
        }
        self.pointer_motion(x, y);
        true
    }

    pub fn toggle_start(&mut self) {
        self.set_start(!self.start_open);
    }

    pub fn set_start(&mut self, open: bool) {
        if open != self.start_open {
            self.start_open = open;
            self.scroll = 0;
            self.menu = None;
            self.dirty = true;
        }
    }

    /// Close Start and menus (Escape, a click elsewhere). True if any was open.
    pub fn dismiss(&mut self) -> bool {
        let was = self.start_open || self.menu.is_some();
        self.start_open = false;
        self.menu = None;
        self.dirty |= was;
        was
    }

    fn save(&self) {
        let Some(path) = &self.cfg_path else { return };
        let mut cfg = GlazeConfig::load_from(path).unwrap_or_default();
        cfg.core = self.cfg.clone();
        let _ = cfg.save_to(path);
    }

    /// Button press (`right` for the secondary button). Releases are not
    /// needed: everything acts on press, like the Windows taskbar.
    pub fn pointer_press(&mut self, x: f64, y: f64, right: bool) -> Outcome {
        let Some(t) = self.hit(x, y) else {
            return Outcome {
                consumed: self.dismiss(),
                actions: Vec::new(),
            };
        };
        self.dirty = true;
        let mut actions = Vec::new();
        let on_bar = !matches!(
            t,
            Target::StartBg
                | Target::Row(_)
                | Target::Rail(_)
                | Target::MenuBg
                | Target::MenuRow(_)
                | Target::SubRow(_)
        );
        if right {
            if on_bar {
                self.start_open = false;
                self.menu = Some(Menu {
                    kind: MenuKind::Taskbar,
                    x: x as i32,
                    sub: Some(0),
                });
            }
            return Outcome {
                consumed: true,
                actions,
            };
        }
        if on_bar && t != Target::Start {
            self.start_open = false;
        }
        if on_bar {
            self.menu = None;
        }
        match t {
            Target::Start | Target::Search => {
                self.set_start(!self.start_open || t == Target::Search)
            }
            Target::TaskView => actions.push(Action::TaskView),
            Target::ShowDesktop => actions.push(Action::ShowDesktop),
            Target::Task(i) => {
                if let Some(task) = self.tasks.get(i) {
                    if let Some(id) = task.window_ids.first() {
                        if task.focused {
                            actions.push(Action::Minimize(id.clone()));
                        } else {
                            actions.push(Action::Activate(id.clone()));
                        }
                    } else if let Some(a) = self.apps.iter().find(|a| a.id == task.app_id) {
                        actions.push(Action::Launch(strip_field_codes(&a.exec)));
                    }
                }
            }
            Target::Row(i) => {
                if let Some(Item::App(a)) = self.items.get(i) {
                    actions.push(Action::Launch(strip_field_codes(&self.apps[*a].exec)));
                    self.start_open = false;
                }
            }
            Target::Rail(0) | Target::Rail(1) => {
                actions.push(Action::Settings);
                self.start_open = false;
            }
            Target::Rail(_) => {
                self.menu = Some(Menu {
                    kind: MenuKind::Power,
                    x: 50,
                    sub: None,
                });
            }
            Target::MenuRow(i) => match self.menu.map(|m| m.kind) {
                Some(MenuKind::Power) => {
                    actions
                        .push([Action::Logout, Action::Reboot, Action::PowerOff][i.min(2)].clone());
                    self.dismiss();
                }
                Some(MenuKind::Taskbar) => {
                    if let Some(m) = self.menu.as_mut() {
                        m.sub = Some(i);
                    }
                }
                None => {}
            },
            Target::SubRow(i) => {
                if let Some(sub) = self.menu.and_then(|m| m.sub) {
                    if sub == 0 {
                        self.cfg.search =
                            [CoreSearch::Hidden, CoreSearch::Icon, CoreSearch::Box][i.min(2)];
                    } else {
                        self.cfg.buttons = [
                            CoreButtons::IconsOnly,
                            CoreButtons::LabelsWhenRoom,
                            CoreButtons::AlwaysLabels,
                        ][i.min(2)];
                    }
                    self.save();
                }
                self.menu = None;
            }
            Target::Tray(_)
            | Target::Clock
            | Target::Notify
            | Target::Bar
            | Target::StartBg
            | Target::MenuBg => {}
        }
        Outcome {
            consumed: true,
            actions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str) -> AppEntry {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "exec": format!("{id} %U"), "source_path": ""
        }))
        .unwrap()
    }

    fn shell() -> CoreShell {
        let mut s = CoreShell::with_apps(
            CoreConfig::default(),
            None,
            vec![
                app("firefox", "Firefox"),
                app("taoci-files", "Taoci Files"),
                app("htop", "Htop"),
            ],
        );
        s.set_size(1280, 800);
        s.layers();
        s
    }

    #[test]
    fn papirus_alias_beats_plated_hicolor_icon() {
        let root = std::env::temp_dir().join(format!("gcs-icons-{}", std::process::id()));
        let put = |rel: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "<svg/>").unwrap();
        };
        put("hicolor/scalable/apps/org.taoci.Files.svg");
        put("Papirus/48x48/apps/system-file-manager.svg");
        put("hicolor/48x48/apps/foot.png");
        let base = root.to_str().unwrap();
        assert_eq!(
            icon_path_in(&[base], "org.taoci.Files").unwrap(),
            root.join("Papirus/48x48/apps/system-file-manager.svg")
        );
        assert_eq!(
            icon_path_in(&[base], "foot").unwrap(),
            root.join("hicolor/48x48/apps/foot.png")
        );
        assert!(icon_path_in(&[base], "nope").is_none());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn field_codes_and_letter_headings() {
        assert_eq!(strip_field_codes("foo --bar %U %%x"), "foo --bar %x");
        let s = shell();
        assert_eq!(s.items[0], Item::Heading('F'));
        assert_eq!(
            s.pinned,
            vec!["taoci-files".to_string(), "firefox".to_string()]
        );
    }

    #[test]
    fn start_opens_and_launches() {
        let mut s = shell();
        let o = s.pointer_press(10.0, 780.0, false);
        assert!(o.consumed && s.start_open());
        s.layers();
        let row = s
            .elems
            .iter()
            .find(|e| matches!(e.content, Content::Row { ref text, .. } if text == "Htop"))
            .unwrap()
            .rect;
        let o = s.pointer_press(f64::from(row.x + 5), f64::from(row.y + 5), false);
        assert_eq!(o.actions, vec![Action::Launch("htop".into())]);
        assert!(!s.start_open());
    }

    #[test]
    fn layers_are_cached_until_content_changes() {
        let mut s = shell();
        let before: HashMap<u64, u64> = s.layers().iter().map(|l| (l.key, l.serial)).collect();
        s.pointer_motion(400.0, 780.0); // over the Task View button
        s.layers();
        let changed = s
            .layers
            .iter()
            .filter(|l| before.get(&l.key) != Some(&l.serial))
            .count();
        assert_eq!(changed, 1);
    }

    #[test]
    fn right_click_menu_changes_the_taskbar() {
        let mut s = shell();
        s.pointer_press(700.0, 780.0, true);
        assert!(s.menu_open());
        s.layers();
        // Search submenu is open; pick "Show search icon".
        let r = s
            .elems
            .iter()
            .find(|e| e.target == Target::SubRow(1))
            .unwrap()
            .rect;
        s.pointer_press(f64::from(r.x + 5), f64::from(r.y + 5), false);
        assert_eq!(s.config().search, CoreSearch::Icon);
        s.layers();
        let search = s
            .elems
            .iter()
            .find(|e| e.target == Target::Search)
            .unwrap()
            .rect;
        assert_eq!(search.w, BTN_W);
    }
}
