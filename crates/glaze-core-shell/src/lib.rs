//! Glaze Core shell: the taskbar and its flyouts, Start menu, right-click menus and wallpaper,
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
mod panel;
pub mod status;
pub mod wallpaper;

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use glaze_common::config::{CoreButtons, CoreConfig, CoreSearch, GlazeConfig};
use glaze_common::model::{AppEntry, WindowInfo};
use glaze_shell_core::taskbar::{merge_tasks, RunningPolicy, TaskEntry};
use glaze_shell_core::tasks::group_windows;
use tiny_skia::Pixmap;

use draw::{pal, Painter, Rgba};
pub use panel::PanelKind;
use status::{Control, Status};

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
const RAIL_W: i32 = 44;
const ROW_H: i32 = 28;
const HEAD_H: i32 = 22;
const START_PAD: i32 = 6;
const APP_ICON: u32 = 20;
const ROW_INSET: i32 = 8;
const LABEL_X: i32 = ROW_INSET + APP_ICON as i32 + 8;
const MENU_W: i32 = 212;
const SUB_W: i32 = 224;
const TASK_MENU_W: i32 = 240;
const MENU_ROW: i32 = 30;
const DESKTOP_MENU_ITEMS: [(&str, &str); 3] = [
    ("Display settings", "glaze-settings --page displays"),
    ("Personalise", "glaze-settings --page appearance"),
    ("Settings", "glaze-settings"),
];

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
    pub const NOTIFY: &str = "<path d=\"M4 4h16v12h-8l-4 4v-4H4z\"/>";
    pub const ACCOUNT: &str =
        "<circle cx=\"12\" cy=\"8\" r=\"4\"/><path d=\"M4 21c1.5-4 4.5-6 8-6s6.5 2 8 6\"/>";
    pub const SETTINGS: &str = "<circle cx=\"12\" cy=\"12\" r=\"3\"/><path d=\"M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1\"/>";
    pub const RING: &str = "<circle cx=\"12\" cy=\"12\" r=\"8\"/>";
    pub const POWER: &str = "<path d=\"M12 3v8M6.3 6.3a8 8 0 1 0 11.4 0\"/>";
    pub const APP: &str =
        "<rect x=\"3\" y=\"5\" width=\"18\" height=\"14\" rx=\"1\"/><path d=\"M3 9h18\"/>";
    pub const LEFT: &str = "<path d=\"m15 5-7 7 7 7\"/>";
    pub const RIGHT: &str = "<path d=\"m9 5 7 7-7 7\"/>";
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

/// Stacking groups, bottom to top in the layer list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    Wallpaper,
    Taskbar,
    Start,
    Panel,
    Menu,
    Submenu,
}

/// One cached element.
pub struct Layer {
    pub key: u64,
    pub group: Group,
    pub rect: Rect,
    pub pixmap: Pixmap,
    /// Bumped whenever `pixmap` is re-rasterised.
    pub serial: u64,
    /// Stable identity of the current popup within its group.
    pub popup_id: u64,
    hash: u64,
}

/// What the compositor should do after an input event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Run this command line (field codes already removed).
    Launch(String),
    Activate(String),
    Minimize(String),
    Close(String),
    /// Change something shown in a flyout. Goes to the thread in [`status`].
    Control(Control),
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Right,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Target {
    Start,
    Search,
    TaskView,
    Task(usize),
    Tray(PanelKind),
    Clock,
    Notify,
    ShowDesktop,
    Bar,
    StartBg,
    Heading(usize),
    Row(usize),
    Rail(usize),
    MenuBg,
    MenuRow(usize),
    SubRow(usize),
    Panel(panel::Hit),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MenuKind {
    Taskbar,
    /// One app's button. [`CoreShell::menu_task`] says which.
    Task,
    Power,
    Desktop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Menu {
    kind: MenuKind,
    x: i32,
    y: i32,
    /// Open submenu of the taskbar menu: 0 Search, 1 Taskbar buttons.
    sub: Option<usize>,
}

/// What a row of an app button's menu does.
enum TaskCommand {
    Launch(String),
    Pin(bool),
    Close,
}

struct MenuLayout {
    parent: Rect,
    sub: Option<Rect>,
    arrow: Option<&'static str>,
    row_h: i32,
}

struct PopupHit {
    id: Option<u64>,
    offset: Option<f64>,
}

#[derive(Default)]
struct Search {
    query: String,
    selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Heading(char),
    App(usize),
}

impl Item {
    fn height(&self) -> i32 {
        match self {
            Item::Heading(_) => HEAD_H,
            Item::App(_) => ROW_H,
        }
    }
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
        id: String,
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
    Query {
        text: String,
    },
    Heading {
        text: String,
        clipped_top: i32,
    },
    Row {
        text: String,
        icon: Option<String>,
        id: String,
        clipped_top: i32,
        hover: bool,
        selected: bool,
    },
    EmptyResults,
    Rail {
        body: &'static str,
        hover: bool,
    },
    Panel(panel::Widget),
    MenuBg,
    MenuRow {
        text: String,
        arrow: Option<&'static str>,
        mark: Option<bool>,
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
    pressed_row: Option<Target>,
    start_open: bool,
    search: Option<Search>,
    scroll: i32,
    menu: Option<Menu>,
    menu_task: String,
    popup_hits: Option<[PopupHit; 4]>,
    clock: (String, String),
    /// Year, month and day.
    today: (i32, i32, i32),
    status: Status,
    /// [`Control`]s sent so far, to tell an old [`Status`] from a new one.
    sent: u64,
    pending: Vec<Action>,
    panel: Option<PanelKind>,
    panel_rect: Rect,
    slider: Option<panel::Hit>,
    note_scroll: usize,
    month_offset: i32,
    wheel: f64,
    logo: Option<Pixmap>,
    icon_dirs: Vec<PathBuf>,
    icons: HashMap<(String, u32), Option<Pixmap>>,
    line_icons: HashMap<(&'static str, u32), Option<Pixmap>>,
    elems: Vec<Elem>,
    layers: Vec<Layer>,
    wallpaper: Option<Layer>,
    serial: u64,
    dirty: bool,
    layers_dirty: bool,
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
    // The installer's entry only exists on the Taoci medium, where there are no
    // desktop icons to start it from in Core.
    for needle in [
        "taoci-install",
        "files",
        "firefox",
        "terminal",
        "text",
        "store",
    ] {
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
fn local_time(_: Option<u64>) -> Option<libc::tm> {
    None
}

/// Local time at these Unix seconds, or now.
#[cfg(unix)]
fn local_time(at: Option<u64>) -> Option<libc::tm> {
    let t = match at {
        Some(at) => at.try_into().ok()?,
        None => unsafe { libc::time(std::ptr::null_mut()) },
    };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    ok.then_some(tm)
}

fn time_text(tm: &libc::tm) -> String {
    let h12 = match tm.tm_hour % 12 {
        0 => 12,
        h => h,
    };
    let ampm = if tm.tm_hour < 12 { "AM" } else { "PM" };
    format!("{h12}:{:02} {ampm}", tm.tm_min)
}

fn clock_time(at: u64) -> String {
    local_time(Some(at)).map_or_else(String::new, |tm| time_text(&tm))
}

fn today() -> (i32, i32, i32) {
    local_time(None).map_or((1970, 1, 1), |tm| {
        (tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday)
    })
}

fn local_clock() -> (String, String) {
    let Some(tm) = local_time(None) else {
        return (String::new(), String::new());
    };
    let (y, m, d) = (tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday);
    (time_text(&tm), format!("{d:02}/{m:02}/{y}"))
}

/// Prefer Paper and Papirus artwork, then the standard app icon themes.
const ICON_THEMES: [&str; 5] = ["Paper", "Papirus-Dark", "Papirus", "hicolor", "Adwaita"];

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
fn icon_path(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(name);
    if p.is_absolute() {
        return p.is_file().then_some(p);
    }
    if name.is_empty() || p.file_name() != Some(p.as_os_str()) {
        return None;
    }
    icon_path_in(dirs, name).or_else(|| {
        dirs.iter()
            .flat_map(|dir| ["png", "svg"].map(|ext| dir.join(format!("pixmaps/{name}.{ext}"))))
            .find(|p| p.is_file())
    })
}

fn icon_path_in(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    for theme in ICON_THEMES {
        for n in std::iter::once(name).chain(icon_aliases(name).iter().copied()) {
            for sub in [
                "scalable/apps",
                "48x48/apps",
                "32x32/apps",
                "24x24/apps",
                "22x22/apps",
                "64x64/apps",
                "16x16/apps",
                "128x128/apps",
                "256x256/apps",
                "512x512/apps",
            ] {
                for ext in ["svg", "png"] {
                    for dir in dirs {
                        let p = dir.join(format!("icons/{theme}/{sub}/{n}.{ext}"));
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

/// How well an app's name fits a search: 0 when it starts with the query, 1
/// when it has every word, 2 when only its keywords or description match.
fn name_rank(name: &str, query: &str, words: &[&str]) -> u8 {
    if name.starts_with(query.trim()) {
        0
    } else if words.iter().all(|word| name.contains(word)) {
        1
    } else {
        2
    }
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
            pressed_row: None,
            start_open: false,
            search: None,
            scroll: 0,
            menu: None,
            menu_task: String::new(),
            popup_hits: None,
            clock: local_clock(),
            today: today(),
            status: Status::default(),
            sent: 0,
            pending: Vec::new(),
            panel: None,
            panel_rect: Rect::default(),
            slider: None,
            note_scroll: 0,
            month_offset: 0,
            wheel: 0.0,
            logo: None,
            icon_dirs: glaze_common::paths::data_dirs(),
            icons: HashMap::new(),
            line_icons: HashMap::new(),
            elems: Vec::new(),
            layers: Vec::new(),
            wallpaper: None,
            serial: 0,
            dirty: true,
            layers_dirty: false,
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

    /// Open the context menu at an output-local point on the empty desktop.
    /// The caller checks for client windows and layer surfaces at that point.
    pub fn open_desktop_menu(&mut self, x: f64, y: f64) -> bool {
        if !Rect::new(0, 0, self.size.0, self.bar_y()).contains(x, y) || self.covers(x, y) {
            return false;
        }
        let menu = Menu {
            kind: MenuKind::Desktop,
            x: x as i32,
            y: y as i32,
            sub: None,
        };
        if self.menu_layout(menu).is_none() {
            return false;
        }
        self.dismiss();
        self.menu = Some(menu);
        self.dirty = true;
        true
    }

    /// Live popup translations in logical pixels. `None` hides a group from input.
    pub fn set_popup_offsets(
        &mut self,
        start: Option<f64>,
        panel: Option<f64>,
        menu: Option<f64>,
        submenu: Option<f64>,
    ) {
        self.popup_hits = Some([
            PopupHit {
                id: self.popup_id(Group::Start),
                offset: start,
            },
            PopupHit {
                id: self.popup_id(Group::Panel),
                offset: panel,
            },
            PopupHit {
                id: self.popup_id(Group::Menu),
                offset: menu,
            },
            PopupHit {
                id: self.popup_id(Group::Submenu),
                offset: submenu,
            },
        ]);
    }

    fn popup_id(&self, group: Group) -> Option<u64> {
        match group {
            Group::Start => self.start_open.then_some(0),
            Group::Panel => self.panel.map(|p| hash_of(&p)),
            Group::Menu => self.menu.map(|m| hash_of(&(m.kind, m.x, m.y))),
            Group::Submenu => self
                .menu
                .and_then(|m| m.sub.map(|sub| hash_of(&(m.kind, m.x, sub)))),
            _ => None,
        }
    }

    fn popup_offset(&self, group: Group) -> Option<f64> {
        let Some(hits) = &self.popup_hits else {
            return Some(0.0);
        };
        let hit = match group {
            Group::Start => &hits[0],
            Group::Panel => &hits[1],
            Group::Menu => &hits[2],
            Group::Submenu => &hits[3],
            _ => return Some(0.0),
        };
        (hit.id == self.popup_id(group))
            .then_some(hit.offset)
            .flatten()
    }

    /// Output size in logical pixels. Rebuilds the wallpaper on change.
    pub fn set_size(&mut self, w: i32, h: i32) {
        if self.size != (w, h) {
            self.size = (w, h);
            self.scroll = self.scroll.min(self.max_scroll());
            self.hover = None;
            self.wallpaper = None;
            self.dirty = true;
        }
    }

    pub fn windows(&self) -> &[WindowInfo] {
        &self.windows
    }

    /// The live windows, as the control socket reports them.
    pub fn set_windows(&mut self, windows: Vec<WindowInfo>) {
        if windows != self.windows {
            self.tasks = merge_tasks(&self.pinned, &group_windows(&windows), RunningPolicy::Merge);
            self.windows = windows;
            // The app this menu belongs to can go away under it.
            if self.menu.is_some_and(|m| m.kind == MenuKind::Task) && self.task_menu().is_empty() {
                self.menu = None;
            }
            self.dirty = true;
        }
    }

    /// Once a second or so: true when the clock text changed.
    pub fn tick(&mut self) -> bool {
        let c = local_clock();
        if c != self.clock {
            self.clock = c;
            self.today = today();
            self.dirty = true;
            return true;
        }
        false
    }

    /// The wallpaper layer for the current size, decoded on first use.
    pub fn wallpaper(&mut self, configured: Option<&Path>) -> Option<&Layer> {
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
                popup_id: 0,
                hash: 0,
            });
        }
        self.wallpaper.as_ref()
    }

    /// Lay out and re-rasterise what changed; returns the layers bottom to top.
    pub fn layers(&mut self) -> &[Layer] {
        self.refresh_layout();
        if self.layers_dirty {
            self.layers_dirty = false;
            self.sync_layers();
        }
        &self.layers
    }

    fn refresh_layout(&mut self) {
        if self.dirty {
            self.dirty = false;
            self.elems = self.layout();
            self.layers_dirty = true;
        }
    }

    /// Height reserved at the bottom of the output for the taskbar.
    pub fn exclusive_bottom(&self) -> i32 {
        BAR_H
    }

    fn bar_y(&self) -> i32 {
        (self.size.1 - BAR_H).max(0)
    }

    fn start_rect(&self) -> Rect {
        let h = START_H.min(self.bar_y());
        Rect::new(0, self.bar_y() - h, self.size.0.clamp(0, START_W), h)
    }

    fn start_rail_width(&self) -> i32 {
        RAIL_W.min(self.start_rect().w / 3)
    }

    fn start_list_rect(&self) -> Rect {
        let sr = self.start_rect();
        let x = self.start_rail_width() + START_PAD;
        let h = (sr.h - 2 * START_PAD).max(0);
        let query_h = if self.search.is_some() {
            38.min(h / 2)
        } else {
            0
        };
        Rect::new(
            x,
            sr.y + START_PAD + query_h,
            (sr.w - x - START_PAD).max(0),
            h - query_h,
        )
    }

    fn max_scroll(&self) -> i32 {
        let total: i32 = self.items.iter().map(Item::height).sum();
        (total - self.start_list_rect().h).max(0)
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
                body: panel::notify_icon(&self.status),
                w: NOTIFY_W,
                h: BAR_H,
                size: 16,
                hover: hv(Target::Notify, h) || self.panel == Some(PanelKind::Actions),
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
                hover: hv(Target::Clock, h) || self.panel == Some(PanelKind::Calendar),
            },
        });
        let mut tray = vec![
            (PanelKind::Tray, ico::CHEVRON),
            (PanelKind::Network, panel::network_icon(&self.status)),
            (PanelKind::Volume, panel::volume_icon(&self.status)),
        ];
        if let Some(b) = self.status.battery {
            tray.push((PanelKind::Battery, panel::battery_icon(b)));
        }
        r -= TRAY_W * tray.len() as i32;
        for (i, (kind, body)) in tray.into_iter().enumerate() {
            out.push(Elem {
                target: Target::Tray(kind),
                group: Group::Taskbar,
                rect: Rect::new(r + TRAY_W * i as i32, y, TRAY_W, BAR_H),
                content: Content::Icon {
                    body,
                    w: TRAY_W,
                    h: BAR_H,
                    size: 16,
                    hover: hv(Target::Tray(kind), h) || self.panel == Some(kind),
                },
            });
        }

        let widths = self.task_widths((r - x).max(0));
        for (i, (w, label)) in widths.into_iter().enumerate() {
            if x + w > r {
                break;
            }
            let t = &self.tasks[i];
            let app = self.app_of(&t.app_id);
            let name = app
                .map(|a| a.name.clone())
                .unwrap_or_else(|| t.label.clone());
            let icon = app.and_then(|a| a.icon.clone());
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
                    id: app.map_or_else(|| t.app_id.clone(), |a| a.id.clone()),
                    label: label.then_some(name),
                    w,
                    hover: hv(Target::Task(i), h),
                    state,
                },
            });
            x += w;
        }

        if self.start_open {
            self.layout_start(&mut out);
        }
        if let Some(kind) = self.panel {
            self.layout_panel(&mut out, kind);
        }
        if let Some(menu) = self.menu {
            self.layout_menu(&mut out, menu);
        }
        out
    }

    fn layout_start(&self, out: &mut Vec<Elem>) {
        let sr = self.start_rect();
        if sr.w == 0 || sr.h == 0 {
            return;
        }
        out.push(Elem {
            target: Target::StartBg,
            group: Group::Start,
            rect: sr,
            content: Content::StartBg,
        });
        let rail_w = self.start_rail_width() - 4;
        let rail_h = ((sr.h - 2 * START_PAD) / 3).min(40);
        if rail_h > 0 && rail_w > 0 {
            let bottom = sr.y + sr.h - START_PAD;
            for (i, body) in [ico::ACCOUNT, ico::SETTINGS, ico::POWER]
                .into_iter()
                .enumerate()
            {
                out.push(Elem {
                    target: Target::Rail(i),
                    group: Group::Start,
                    rect: Rect::new(sr.x + 2, bottom - (3 - i as i32) * rail_h, rail_w, rail_h),
                    content: Content::Rail {
                        body,
                        hover: self.hover == Some(Target::Rail(i)),
                    },
                });
            }
        }
        let list = self.start_list_rect();
        if list.w == 0 || list.h == 0 {
            return;
        }
        if let Some(search) = &self.search {
            let top = sr.y + START_PAD;
            out.push(Elem {
                target: Target::StartBg,
                group: Group::Start,
                rect: Rect::new(list.x, top, list.w, (list.y - top - 4).max(1)),
                content: Content::Query {
                    text: search.query.clone(),
                },
            });
            if self.items.is_empty() {
                out.push(Elem {
                    target: Target::StartBg,
                    group: Group::Start,
                    rect: Rect::new(list.x, list.y, list.w, ROW_H.min(list.h)),
                    content: Content::EmptyResults,
                });
            }
        }
        let bottom = list.y + list.h;
        let mut y = list.y - self.scroll;
        for (i, item) in self.items.iter().enumerate() {
            let end = y + item.height();
            if y >= bottom {
                break;
            }
            if end > list.y {
                let top = y.max(list.y);
                let clipped_top = top - y;
                let (target, content) = match item {
                    Item::Heading(c) => (
                        Target::Heading(i),
                        Content::Heading {
                            text: c.to_string(),
                            clipped_top,
                        },
                    ),
                    Item::App(a) => (
                        Target::Row(i),
                        Content::Row {
                            text: self.apps[*a].name.clone(),
                            icon: self.apps[*a].icon.clone(),
                            id: self.apps[*a].id.clone(),
                            clipped_top,
                            hover: self.hover == Some(Target::Row(i)),
                            selected: self.search.as_ref().is_some_and(|s| s.selected == i),
                        },
                    ),
                };
                out.push(Elem {
                    target,
                    group: Group::Start,
                    rect: Rect::new(list.x, top, list.w, end.min(bottom) - top),
                    content,
                });
            }
            y = end;
        }
    }

    fn menu_layout(&self, m: Menu) -> Option<MenuLayout> {
        let sw = self.size.0;
        let bottom = self.bar_y() - 4;
        let rows = self.menu_rows(m.kind).len() as i32;
        let row_h = ((bottom - 8) / rows.max(3)).min(MENU_ROW);
        if sw < 6 || row_h < 1 {
            return None;
        }
        if m.kind != MenuKind::Taskbar {
            let (width, anchor_y) = match m.kind {
                MenuKind::Desktop => (MENU_W, m.y),
                MenuKind::Task => (TASK_MENU_W, bottom),
                _ => (200, bottom),
            };
            let w = sw.min(width);
            // An app's menu is centred over its button.
            let x = if m.kind == MenuKind::Task {
                m.x - w / 2
            } else {
                m.x
            };
            let h = row_h * rows + 8;
            return Some(MenuLayout {
                parent: Rect::new(x.clamp(0, sw - w), anchor_y.clamp(0, bottom - h), w, h),
                sub: None,
                arrow: None,
                row_h,
            });
        }

        let w = if sw >= MENU_W + SUB_W {
            MENU_W
        } else {
            (sw * 2 / 5).clamp(3, MENU_W)
        };
        let sub_w = SUB_W.min(sw - w);
        let x = m.x.clamp(0, sw - w);
        let space_right = sw - (x + w);
        let opens_right = space_right >= sub_w || space_right >= x;
        let x = if opens_right {
            x.min(sw - w - sub_w)
        } else {
            x.max(sub_w)
        };
        let h = row_h * 2 + 8;
        let parent = Rect::new(x, bottom - h, w, h);
        let sub = m.sub.map(|i| {
            let sub_h = row_h * 3 + 8;
            let row_top = parent.y + 4 + i as i32 * row_h;
            let sub_y = if row_top - 4 + sub_h <= bottom {
                row_top - 4
            } else {
                (row_top + row_h + 4 - sub_h).max(0)
            };
            let sub_x = if opens_right { x + w } else { x - sub_w };
            Rect::new(sub_x, sub_y, sub_w, sub_h)
        });
        Some(MenuLayout {
            parent,
            sub,
            arrow: Some(if opens_right { ico::RIGHT } else { ico::LEFT }),
            row_h,
        })
    }

    fn layout_menu(&self, out: &mut Vec<Elem>, m: Menu) {
        let Some(layout) = self.menu_layout(m) else {
            return;
        };
        let add_bg = |out: &mut Vec<Elem>, group, rect| {
            out.push(Elem {
                target: Target::MenuBg,
                group,
                rect,
                content: Content::MenuBg,
            })
        };
        add_bg(out, Group::Menu, layout.parent);
        let add_row =
            |out: &mut Vec<Elem>, panel: Rect, i, target, text: &str, mark, arrow, sel| {
                out.push(Elem {
                    target,
                    group: if matches!(target, Target::SubRow(_)) {
                        Group::Submenu
                    } else {
                        Group::Menu
                    },
                    rect: Rect::new(
                        panel.x + 1,
                        panel.y + 4 + i * layout.row_h,
                        panel.w - 2,
                        layout.row_h,
                    ),
                    content: Content::MenuRow {
                        text: text.to_string(),
                        arrow,
                        mark,
                        sel,
                        hover: self.hover == Some(target),
                    },
                });
            };
        for (i, text) in self.menu_rows(m.kind).into_iter().enumerate() {
            add_row(
                out,
                layout.parent,
                i as i32,
                Target::MenuRow(i),
                &text,
                None,
                layout.arrow,
                m.sub == Some(i),
            );
        }
        if let (Some(panel), Some(sub)) = (layout.sub, m.sub) {
            add_bg(out, Group::Submenu, panel);
            for (i, (text, on)) in self.sub_rows(sub).into_iter().enumerate() {
                add_row(
                    out,
                    panel,
                    i as i32,
                    Target::SubRow(i),
                    text,
                    Some(on),
                    None,
                    false,
                );
            }
        }
    }

    fn menu_rows(&self, kind: MenuKind) -> Vec<String> {
        let own = |rows: &[&str]| rows.iter().map(|r| r.to_string()).collect();
        match kind {
            MenuKind::Taskbar => own(&["Search", "Taskbar buttons"]),
            MenuKind::Power => own(&["Sign out", "Restart", "Shut down"]),
            MenuKind::Desktop => own(&DESKTOP_MENU_ITEMS.map(|(label, _)| label)),
            MenuKind::Task => self.task_menu().into_iter().map(|(t, _)| t).collect(),
        }
    }

    fn app_of(&self, id: &str) -> Option<&AppEntry> {
        self.apps
            .iter()
            .find(|a| a.id == id || a.id.trim_end_matches(".desktop") == id)
    }

    /// Rows for the app button that was right-clicked. A window without a
    /// desktop entry can only be closed: there is nothing to start or pin.
    fn task_menu(&self) -> Vec<(String, TaskCommand)> {
        let mut rows = Vec::new();
        let Some(task) = self.tasks.iter().find(|t| t.app_id == self.menu_task) else {
            return rows;
        };
        if let Some(app) = self.app_of(&task.app_id) {
            rows.push((
                app.name.clone(),
                TaskCommand::Launch(strip_field_codes(&app.exec)),
            ));
        }
        if task.pinned {
            rows.push(("Unpin from taskbar".into(), TaskCommand::Pin(false)));
        } else if !rows.is_empty() {
            rows.push(("Pin to taskbar".into(), TaskCommand::Pin(true)));
        }
        match task.window_ids.len() {
            0 => {}
            1 => rows.push(("Close window".into(), TaskCommand::Close)),
            _ => rows.push(("Close all windows".into(), TaskCommand::Close)),
        }
        rows
    }

    fn run_task_command(&mut self, row: usize) -> Option<Action> {
        let (_, command) = self.task_menu().into_iter().nth(row)?;
        match command {
            TaskCommand::Launch(cmd) => return Some(Action::Launch(cmd)),
            TaskCommand::Pin(on) => self.set_pinned(on),
            TaskCommand::Close => {
                let task = self.tasks.iter().find(|t| t.app_id == self.menu_task)?;
                let close = task.window_ids.iter().cloned().map(Action::Close);
                self.pending.extend(close);
            }
        }
        None
    }

    fn set_pinned(&mut self, on: bool) {
        self.pinned
            .retain(|p| !p.is_empty() && *p != self.menu_task);
        if on {
            self.pinned.push(self.menu_task.clone());
        }
        self.cfg.pinned = self.pinned.clone();
        if self.cfg.pinned.is_empty() {
            // An empty list means the default pins, so keep one blank entry.
            self.cfg.pinned.push(String::new());
        }
        self.save();
        self.tasks = merge_tasks(
            &self.pinned,
            &group_windows(&self.windows),
            RunningPolicy::Merge,
        );
        self.dirty = true;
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
            let popup_id = self.popup_id(e.group).unwrap_or_default();
            let layer = match old.remove(&key) {
                Some(mut l) if l.hash == hash => {
                    l.rect = e.rect;
                    l.popup_id = popup_id;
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
                        popup_id,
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

    fn app_icon(&mut self, name: &str, size: u32) -> Option<&Pixmap> {
        self.icons
            .entry((name.to_string(), size))
            .or_insert_with(|| {
                let path = icon_path(&self.icon_dirs, name)?;
                draw::image_file(&path, size)
                    .filter(|pm| pm.pixels().iter().any(|pixel| pixel.alpha() > 0))
            })
            .as_ref()
    }

    fn entry_icon(&mut self, icon: Option<&str>, id: &str, size: u32) -> Option<&Pixmap> {
        let id = id.strip_suffix(".desktop").unwrap_or(id);
        if let Some(name) = icon.filter(|name| !name.is_empty() && *name != id) {
            // The cache also records a failed lookup, so trying the ID stays cheap.
            if self.app_icon(name, size).is_some() {
                return self.app_icon(name, size);
            }
        }
        self.app_icon(id, size)
    }

    fn raster(&mut self, c: &Content, r: Rect) -> Pixmap {
        let (full_h, clipped_top) = match c {
            Content::Heading { clipped_top, .. } => (HEAD_H, *clipped_top),
            Content::Row { clipped_top, .. } => (ROW_H, *clipped_top),
            _ => (r.h, 0),
        };
        let mut pm = draw::new_pixmap(r.w, full_h);
        let (w, h) = (r.w as f32, full_h as f32);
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
                id,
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
                let img = self
                    .entry_icon(icon.as_deref(), id, 24)
                    .cloned()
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
            Content::Query { text } => {
                draw::fill(&mut pm, 0.0, 0.0, w, h, pal::FIELD_BORDER);
                draw::fill(&mut pm, 1.0, 1.0, w - 2.0, h - 2.0, pal::FIELD);
                if let Some(icon) = self.line_icon(ico::SEARCH, 14) {
                    draw::blit(&mut pm, icon, ROW_INSET, (r.h - 14) / 2);
                }
                let (text, color) = if text.is_empty() {
                    ("Search apps", pal::TEXT2)
                } else {
                    (text.as_str(), pal::TEXT)
                };
                let available = (w - LABEL_X as f32 - 8.0).max(0.0);
                // Keep the end of the query visible as the user types.
                let mut visible = text;
                while self.painter.width(visible, 13.0) > available {
                    let Some(first) = visible.chars().next() else {
                        break;
                    };
                    visible = &visible[first.len_utf8()..];
                }
                self.painter.text(
                    &mut pm,
                    visible,
                    LABEL_X as f32,
                    (h - Painter::line_height(13.0)) / 2.0,
                    13.0,
                    color,
                    Some(available),
                );
            }
            Content::EmptyResults | Content::Heading { .. } => {
                let text = match c {
                    Content::Heading { text, .. } => text.as_str(),
                    _ => "No apps found",
                };
                self.painter.text(
                    &mut pm,
                    text,
                    LABEL_X as f32,
                    (h - Painter::line_height(12.0)) / 2.0,
                    12.0,
                    pal::TEXT2,
                    Some((w - LABEL_X as f32 - 8.0).max(0.0)),
                );
            }
            Content::Rail { body, hover } => {
                if *hover {
                    draw::round_fill(&mut pm, 0.0, 0.0, w, h, 4.0, pal::ROW_HOVER);
                }
                let size = r.w.min(r.h).min(16) as u32;
                if let Some(icon) = self.line_icon(body, size) {
                    center(&mut pm, icon);
                }
            }
            Content::Row {
                text,
                icon,
                id,
                hover,
                selected,
                ..
            } => {
                if *selected || *hover {
                    let fill = if *selected {
                        pal::ACTIVE
                    } else {
                        pal::ROW_HOVER
                    };
                    draw::round_fill(&mut pm, 0.0, 0.0, w, h, 4.0, fill);
                }
                if *selected {
                    draw::fill(&mut pm, 2.0, 7.0, 2.0, h - 14.0, pal::ACCENT_TEXT);
                }
                if let Some(img) = self.entry_icon(icon.as_deref(), id, APP_ICON) {
                    draw::blit(&mut pm, img, ROW_INSET, (ROW_H - APP_ICON as i32) / 2);
                } else if let Some(img) = self.line_icon(ico::APP, 16) {
                    draw::blit(&mut pm, img, ROW_INSET + 2, (ROW_H - 16) / 2);
                }
                let lh = Painter::line_height(13.0);
                self.painter.text(
                    &mut pm,
                    text,
                    LABEL_X as f32,
                    (h - lh) / 2.0,
                    13.0,
                    pal::TEXT,
                    Some((w - LABEL_X as f32 - 8.0).max(0.0)),
                );
            }
            Content::Panel(widget) => self.draw_widget(&mut pm, widget, r),
            Content::MenuBg => {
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
                let tx = if mark.is_some() || *arrow == Some(ico::LEFT) {
                    28.0
                } else {
                    12.0
                };
                if *mark == Some(true) {
                    draw::round_fill(
                        &mut pm,
                        11.0,
                        h / 2.0 - 3.0,
                        6.0,
                        6.0,
                        3.0,
                        pal::ACCENT_TEXT,
                    );
                }
                let end = if *arrow == Some(ico::RIGHT) {
                    26.0
                } else {
                    10.0
                };
                self.painter.text(
                    &mut pm,
                    text,
                    tx,
                    ty,
                    13.0,
                    pal::TEXT,
                    Some((w - tx - end).max(0.0)),
                );
                if let Some(body) = arrow {
                    if let Some(icon) = self.line_icon(body, 12) {
                        let x = if *body == ico::LEFT { 8 } else { r.w - 20 };
                        draw::blit(&mut pm, icon, x, (r.h - 12) / 2);
                    }
                }
            }
        }
        if r.h < full_h {
            let clip = tiny_skia::IntRect::from_xywh(0, clipped_top, r.w as u32, r.h as u32)
                .expect("visible Start row");
            return pm.clone_rect(clip).expect("clip inside Start row");
        }
        pm
    }

    fn on_taskbar(&self, x: f64, y: f64) -> bool {
        Rect::new(0, self.bar_y(), self.size.0, self.size.1.min(BAR_H)).contains(x, y)
    }

    fn hit(&self, x: f64, y: f64) -> Option<Target> {
        let on_bar = self.on_taskbar(x, y);
        self.elems.iter().rev().find_map(|e| {
            if (e.group == Group::Taskbar) != on_bar {
                return None;
            }
            let offset = self.popup_offset(e.group)?;
            e.rect.contains(x, y - offset).then_some(e.target)
        })
    }

    /// Whether `(x, y)` is on a shell surface (taskbar, open Start or menu).
    pub fn covers(&self, x: f64, y: f64) -> bool {
        if self.on_taskbar(x, y) {
            return true;
        }
        let contains = |group, rect: Rect| {
            self.popup_offset(group)
                .is_some_and(|dy| rect.contains(x, y - dy))
        };
        (self.start_open && contains(Group::Start, self.start_rect()))
            || (self.panel.is_some() && contains(Group::Panel, self.panel_rect))
            || self
                .menu
                .and_then(|m| self.menu_layout(m))
                .is_some_and(|m| {
                    contains(Group::Menu, m.parent)
                        || m.sub.is_some_and(|r| contains(Group::Submenu, r))
                })
    }

    /// Pointer motion; true when something needs redrawing.
    pub fn pointer_motion(&mut self, x: f64, y: f64) -> bool {
        self.refresh_layout();
        if self.slider.is_some() {
            return self.drag_slider(x);
        }
        let t = self.hit(x, y);
        if self.pressed_row != t {
            self.pressed_row = None;
        }
        let mut changed = t != self.hover;
        self.hover = t;
        if let Some(m) = self.menu.filter(|m| m.kind == MenuKind::Taskbar) {
            let sub = match t {
                Some(Target::MenuRow(i)) => Some(i),
                Some(Target::MenuBg | Target::SubRow(_)) => m.sub,
                // Keep the branch open while the pointer crosses into the
                // submenu's destination during its opening animation.
                _ if self
                    .menu_layout(m)
                    .and_then(|m| m.sub)
                    .is_some_and(|r| r.contains(x, y)) =>
                {
                    m.sub
                }
                _ => None,
            };
            if m.sub != sub {
                self.menu = Some(Menu { sub, ..m });
                changed = true;
            }
        }
        self.dirty |= changed;
        changed
    }

    pub fn pointer_leave(&mut self) -> bool {
        self.pointer_motion(-1.0, -1.0)
    }

    /// Vertical scroll in logical px (positive = down); scrolls the Start list.
    pub fn scroll(&mut self, x: f64, y: f64, dy: f64) -> bool {
        self.refresh_layout();
        if let Some(Target::Panel(_)) = self.hit(x, y) {
            self.panel_scroll(dy);
            return true;
        }
        let on_list = self.start_open
            && !matches!(
                self.hit(x, y),
                Some(Target::MenuBg | Target::MenuRow(_) | Target::SubRow(_))
            )
            && !self.on_taskbar(x, y)
            && self
                .popup_offset(Group::Start)
                .is_some_and(|offset| self.start_list_rect().contains(x, y - offset));
        if !on_list {
            return self.covers(x, y);
        }
        let s = self
            .scroll
            .saturating_add(dy.round() as i32)
            .clamp(0, self.max_scroll());
        if s != self.scroll {
            self.pressed_row = None;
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
        if open {
            self.set_panel(None);
        }
        if open != self.start_open {
            self.pressed_row = None;
            self.start_open = open;
            self.scroll = 0;
            self.menu = None;
            if self.search.take().is_some() {
                self.items = start_items(&self.apps);
            }
            self.dirty = true;
        }
    }

    /// Close Start, flyouts and menus (Escape, a click elsewhere). True if any was open.
    pub fn dismiss(&mut self) -> bool {
        let was = self.start_open || self.menu.is_some() || self.panel.is_some();
        self.pressed_row = None;
        self.set_start(false);
        self.set_panel(None);
        self.menu = None;
        self.hover = None;
        self.dirty |= was;
        was
    }

    fn begin_search(&mut self) {
        self.set_start(true);
        self.menu = None;
        if self.search.is_none() {
            self.search = Some(Search::default());
            self.filter_apps();
        }
    }

    fn filter_apps(&mut self) {
        self.pressed_row = None;
        let search = self.search.as_mut().expect("active Start search");
        let query = search.query.to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        let mut hits: Vec<_> = self
            .apps
            .iter()
            .enumerate()
            .filter_map(|(i, app)| {
                let haystack = app.search_blob();
                words
                    .iter()
                    .all(|word| haystack.contains(word))
                    .then(|| (name_rank(&app.name.to_lowercase(), &query, &words), i))
            })
            .collect();
        hits.sort();
        self.items = hits.into_iter().map(|(_, i)| Item::App(i)).collect();
        search.selected = 0;
        self.scroll = 0;
        self.hover = None;
        self.dirty = true;
    }

    /// Handle text and navigation when Start is open. The caller passes decoded
    /// printable text or one of BackSpace, Return, Up and Down, and requests
    /// a redraw after input. Return closes Start and yields the selected launch.
    pub fn search_key(&mut self, key: &str) -> Option<Action> {
        if !self.start_open || self.menu.is_some() {
            return None;
        }
        match key {
            "BackSpace" => {
                if self.search.as_mut()?.query.pop().is_some() {
                    self.filter_apps();
                }
            }
            "Return" => {
                let search = self.search.as_ref()?;
                let action = self.launch_row(search.selected)?;
                self.dismiss();
                return Some(action);
            }
            "Up" | "Down" => {
                let search = self.search.as_mut()?;
                if !self.items.is_empty() {
                    let selected = if key == "Up" {
                        search.selected.saturating_sub(1)
                    } else {
                        (search.selected + 1).min(self.items.len() - 1)
                    };
                    if selected != search.selected {
                        self.pressed_row = None;
                        search.selected = selected;
                    }
                    let top = search.selected as i32 * ROW_H;
                    let visible = self.start_list_rect().h;
                    self.scroll = self
                        .scroll
                        .clamp((top + ROW_H - visible).max(0).min(top), top);
                    self.hover = None;
                    self.dirty = true;
                }
            }
            text if !text.is_empty() && text.chars().all(|c| !c.is_control()) => {
                self.begin_search();
                self.search.as_mut()?.query.push_str(text);
                self.filter_apps();
            }
            _ => {}
        }
        None
    }

    fn launch_row(&self, row: usize) -> Option<Action> {
        let Item::App(i) = self.items.get(row)? else {
            return None;
        };
        Some(Action::Launch(strip_field_codes(&self.apps[*i].exec)))
    }

    fn save(&self) {
        let Some(path) = &self.cfg_path else { return };
        let mut cfg = GlazeConfig::load_from(path).unwrap_or_default();
        cfg.core = self.cfg.clone();
        let _ = cfg.save_to(path);
    }

    /// App, submenu and power rows wait for release; the taskbar and Start
    /// toggle act on press.
    pub fn pointer_press(&mut self, x: f64, y: f64, button: PointerButton) -> Outcome {
        if button != PointerButton::Right {
            self.pressed_row = None;
        }
        self.slider = None;
        self.refresh_layout();
        let Some(t) = self.hit(x, y) else {
            return Outcome {
                consumed: self.dismiss(),
                actions: Vec::new(),
            };
        };
        self.dirty = true;
        self.hover = Some(t);
        let mut actions = Vec::new();
        let on_bar = self.on_taskbar(x, y);
        if button == PointerButton::Right {
            if on_bar {
                self.dismiss();
                self.hover = Some(t);
                let (mut kind, mut anchor) = (MenuKind::Taskbar, x as i32);
                if let Target::Task(i) = t {
                    if let Some(task) = self.tasks.get(i) {
                        self.menu_task = task.app_id.clone();
                    }
                    let button = self.elems.iter().find(|e| e.target == t);
                    if let Some(r) = button.map(|e| e.rect) {
                        (kind, anchor) = (MenuKind::Task, r.x + r.w / 2);
                    }
                }
                self.menu = Some(Menu {
                    kind,
                    x: anchor,
                    y: 0,
                    sub: None,
                });
            }
            return Outcome {
                consumed: true,
                actions,
            };
        }
        if on_bar && !matches!(t, Target::Start | Target::Search) {
            self.set_start(false);
        }
        if on_bar {
            self.menu = None;
            let opens = Self::panel_of(t).filter(|k| self.panel != Some(*k));
            self.set_panel(opens);
        }
        match t {
            Target::Start => self.toggle_start(),
            Target::Search => self.begin_search(),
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
            Target::Row(_) | Target::SubRow(_) => self.pressed_row = Some(t),
            Target::Panel(hit) => self.panel_press(hit, x),
            Target::Rail(0) | Target::Rail(1) => {
                actions.push(Action::Settings);
                self.set_start(false);
            }
            Target::Rail(_) => {
                self.menu = if self.menu.is_some_and(|m| m.kind == MenuKind::Power) {
                    None
                } else {
                    Some(Menu {
                        kind: MenuKind::Power,
                        x: self.start_rail_width(),
                        y: 0,
                        sub: None,
                    })
                };
            }
            Target::MenuRow(_)
                if button == PointerButton::Left
                    && self.menu.is_some_and(|m| m.kind != MenuKind::Taskbar) =>
            {
                self.pressed_row = Some(t);
            }
            Target::Tray(_)
            | Target::Clock
            | Target::Notify
            | Target::Bar
            | Target::MenuBg
            | Target::MenuRow(_) => {}
            Target::StartBg | Target::Heading(_) => self.menu = None,
        }
        Outcome {
            consumed: true,
            actions,
        }
    }

    /// Finish the row press with the caller-matched button. A missing position
    /// cancels it when the shell can no longer receive input.
    pub fn pointer_release(&mut self, position: Option<(f64, f64)>) -> Option<Action> {
        self.slider = None;
        let target = self.pressed_row.take()?;
        let (x, y) = position?;
        self.refresh_layout();
        if self.hit(x, y) != Some(target) {
            return None;
        }
        match target {
            Target::Row(i) => {
                let action = self.launch_row(i)?;
                self.set_start(false);
                Some(action)
            }
            Target::MenuRow(i) => {
                let action = match self.menu?.kind {
                    MenuKind::Power => {
                        [Action::Logout, Action::Reboot, Action::PowerOff][i].clone()
                    }
                    MenuKind::Desktop => Action::Launch(DESKTOP_MENU_ITEMS[i].1.into()),
                    MenuKind::Task => {
                        let action = self.run_task_command(i);
                        self.dismiss();
                        return action;
                    }
                    MenuKind::Taskbar => return None,
                };
                self.dismiss();
                Some(action)
            }
            Target::Panel(hit) => {
                self.panel_release(hit);
                None
            }
            Target::SubRow(i) => {
                let sub = self.menu?.sub?;
                if sub == 0 {
                    self.cfg.search = [CoreSearch::Hidden, CoreSearch::Icon, CoreSearch::Box][i];
                } else {
                    self.cfg.buttons = [
                        CoreButtons::IconsOnly,
                        CoreButtons::LabelsWhenRoom,
                        CoreButtons::AlwaysLabels,
                    ][i];
                }
                self.save();
                self.menu = None;
                self.dirty = true;
                None
            }
            _ => None,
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

    pub(super) fn shell() -> CoreShell {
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

    fn window(id: &str, app_id: &str) -> WindowInfo {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "app_id": app_id
        }))
        .unwrap()
    }

    #[test]
    fn app_buttons_pin_unpin_and_close_from_their_menu() {
        let mut s = shell();
        s.set_windows(vec![
            window("1", "htop"),
            window("2", "htop"),
            window("3", "odd"),
        ]);
        let rows = |s: &mut CoreShell, i: usize| {
            let (x, y) = target_point(s, Target::Task(i));
            assert!(s.pointer_press(x, y, PointerButton::Right).consumed);
            s.menu_rows(MenuKind::Task)
        };
        let choose = |s: &mut CoreShell, row: usize| {
            let (x, y) = target_point(s, Target::MenuRow(row));
            assert!(s
                .pointer_press(x, y, PointerButton::Left)
                .actions
                .is_empty());
            let action = s.pointer_release(Some((x, y)));
            assert!(!s.menu_open());
            action
        };
        let pinned = s.pinned.clone();
        let htop = pinned.len();

        assert_eq!(rows(&mut s, 0)[1..], ["Unpin from taskbar"]);
        assert_eq!(rows(&mut s, htop + 1), ["Close window"]);
        assert_eq!(
            rows(&mut s, htop),
            ["Htop", "Pin to taskbar", "Close all windows"]
        );
        assert_eq!(choose(&mut s, 0), Some(Action::Launch("htop".into())));
        rows(&mut s, htop);
        assert_eq!(choose(&mut s, 2), None);
        assert_eq!(
            s.take_actions(),
            [Action::Close("1".into()), Action::Close("2".into())]
        );
        rows(&mut s, htop);
        choose(&mut s, 1);
        assert_eq!(s.config().pinned.last().unwrap(), "htop");
        assert!(s.tasks[htop].pinned && s.tasks[htop].running);

        // With every pin gone the defaults must not come back.
        s.set_windows(Vec::new());
        for _ in 0..=htop {
            assert_eq!(rows(&mut s, 0).len(), 2);
            choose(&mut s, 1);
        }
        assert!(s.tasks.is_empty());
        let again = CoreShell::with_apps(s.config().clone(), None, s.apps.clone());
        assert!(again.tasks.is_empty());
    }

    #[test]
    fn app_menu_closes_when_its_only_window_does() {
        let mut s = shell();
        s.set_windows(vec![window("1", "odd")]);
        let i = s.tasks.len() - 1;
        let (x, y) = target_point(&mut s, Target::Task(i));
        s.pointer_press(x, y, PointerButton::Right);
        assert!(s.menu_open());
        s.set_windows(Vec::new());
        assert!(!s.menu_open());
        s.layers();
    }

    #[test]
    fn app_icons_prefer_paper_then_papirus_and_fall_back_to_desktop_id() {
        let root = std::env::temp_dir().join(format!(
            "gcs-icons-{}-{}",
            std::process::id(),
            hash_of(&std::time::SystemTime::now())
        ));
        let put = |rel: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(
                p,
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><rect width="24" height="24" fill="red"/></svg>"#,
            )
            .unwrap();
        };
        put("icons/hicolor/scalable/apps/org.taoci.Files.svg");
        put("icons/Papirus/48x48/apps/system-file-manager.svg");
        put("icons/Papirus/48x48/apps/foot.svg");
        put("icons/Paper/48x48/apps/foot.svg");
        let dirs = std::slice::from_ref(&root);
        assert_eq!(
            icon_path(dirs, "org.taoci.Files"),
            Some(root.join("icons/Papirus/48x48/apps/system-file-manager.svg"))
        );
        assert_eq!(
            icon_path(dirs, "foot"),
            Some(root.join("icons/Paper/48x48/apps/foot.svg"))
        );
        assert!(icon_path(dirs, "nope").is_none());

        let mut s = shell();
        s.icon_dirs = dirs.to_vec();
        let icon = s
            .entry_icon(Some("missing-icon"), "org.taoci.Files.desktop", APP_ICON)
            .unwrap();
        assert_eq!(icon.pixel(10, 10).unwrap().red(), 255);
        std::fs::remove_dir_all(root).unwrap();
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
        let o = s.pointer_press(10.0, 780.0, PointerButton::Left);
        assert!(o.consumed && s.start_open());
        s.layers();
        let row = s
            .elems
            .iter()
            .find(|e| matches!(e.content, Content::Row { ref text, .. } if text == "Htop"))
            .unwrap()
            .rect;
        let p = (f64::from(row.x + 5), f64::from(row.y + 5));
        let o = s.pointer_press(p.0, p.1, PointerButton::Left);
        assert!(o.consumed && o.actions.is_empty() && s.start_open());
        s.pointer_motion(500.0, p.1);
        s.pointer_motion(p.0, p.1);
        assert_eq!(s.pointer_release(Some(p)), None);
        assert!(s.start_open());

        s.pointer_press(p.0, p.1, PointerButton::Left);
        assert_eq!(
            s.pointer_release(Some(p)),
            Some(Action::Launch("htop".into()))
        );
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
    fn taskbar_submenus_open_on_hover_and_apply_choices_on_click() {
        let mut s = shell();
        assert!(s.pointer_press(700.0, 780.0, PointerButton::Right).consumed);
        assert!(s.menu_open());
        s.layers();
        assert!(s.elems.iter().all(|e| e.group != Group::Submenu));

        let (x, y) = target_point(&mut s, Target::MenuRow(0));
        assert!(s.pointer_press(x, y, PointerButton::Left).consumed);
        s.layers();
        assert!(s.elems.iter().all(|e| e.group != Group::Submenu));
        assert!(s.pointer_motion(x, y));
        assert_eq!(s.menu.unwrap().sub, Some(0));

        let (x, y) = target_point(&mut s, Target::MenuRow(1));
        assert!(s.pointer_motion(x, y));
        assert_eq!(s.menu.unwrap().sub, Some(1));
        let (x, y) = target_point(&mut s, Target::SubRow(2));
        s.pointer_motion(x, y);
        assert!(s.pointer_press(x, y, PointerButton::Left).consumed);
        assert_eq!(s.config().buttons, CoreButtons::IconsOnly);
        let (parent_x, parent_y) = target_point(&mut s, Target::MenuRow(0));
        s.pointer_motion(parent_x, parent_y);
        let p = target_point(&mut s, Target::SubRow(2));
        assert_eq!(s.pointer_release(Some(p)), None);
        assert_eq!(s.config().buttons, CoreButtons::IconsOnly);
        assert!(s.menu_open());

        let (parent_x, parent_y) = target_point(&mut s, Target::MenuRow(1));
        s.pointer_motion(parent_x, parent_y);
        let p = target_point(&mut s, Target::SubRow(2));
        s.pointer_press(p.0, p.1, PointerButton::Left);
        assert_eq!(s.pointer_release(Some(p)), None);
        assert_eq!(s.config().buttons, CoreButtons::AlwaysLabels);
        assert!(!s.menu_open());

        // Past the app buttons, which are wide with labels on.
        s.pointer_press(900.0, 780.0, PointerButton::Right);
        let (x, y) = target_point(&mut s, Target::MenuRow(0));
        s.pointer_motion(x, y);
        let (x, y) = target_point(&mut s, Target::SubRow(1));
        s.set_popup_offsets(None, None, Some(0.0), None);
        s.pointer_motion(x, y);
        assert_eq!(s.menu.unwrap().sub, Some(0));
        s.set_popup_offsets(None, None, Some(0.0), Some(6.0));
        assert!(s.pointer_press(x, y + 6.0, PointerButton::Left).consumed);
        assert_eq!(s.config().search, CoreSearch::Box);
        s.set_popup_offsets(None, None, Some(0.0), Some(3.0));
        assert_eq!(s.pointer_release(Some((x, y + 3.0))), None);
        assert_eq!(s.config().search, CoreSearch::Icon);
        assert!(!s.menu_open());
        s.layers();
        let search = s
            .elems
            .iter()
            .find(|e| e.target == Target::Search)
            .unwrap()
            .rect;
        assert_eq!(search.w, BTN_W);
    }

    pub(super) fn target_point(s: &mut CoreShell, target: Target) -> (f64, f64) {
        s.refresh_layout();
        let r = s.elems.iter().find(|e| e.target == target).unwrap().rect;
        (f64::from(r.x + r.w / 2), f64::from(r.y + r.h / 2))
    }

    #[test]
    fn power_row_requires_release_on_the_pressed_row() {
        let mut s = shell();
        s.set_start(true);
        let (x, y) = target_point(&mut s, Target::Rail(2));
        s.pointer_press(x, y, PointerButton::Left);
        let p = target_point(&mut s, Target::MenuRow(2));

        let press = s.pointer_press(p.0, p.1, PointerButton::Left);
        assert!(press.consumed && press.actions.is_empty());
        let other_row = target_point(&mut s, Target::MenuRow(1));
        assert_eq!(s.pointer_release(Some(other_row)), None);
        assert!(s.menu_open());

        s.pointer_press(p.0, p.1, PointerButton::Left);
        assert!(s.dismiss());
        s.set_start(true);
        s.pointer_press(x, y, PointerButton::Left);
        assert_eq!(s.pointer_release(Some(p)), None);

        s.pointer_press(p.0, p.1, PointerButton::Left);
        assert_eq!(s.pointer_release(Some(p)), Some(Action::PowerOff));
        assert!(!s.menu_open());
    }

    #[test]
    fn desktop_menu_anchors_to_pointer_and_stays_above_taskbar() {
        let mut s = shell();
        assert!(!s.open_desktop_menu(-1.0, 200.0));
        assert!(!s.open_desktop_menu(600.0, 780.0));
        s.set_start(true);
        assert!(!s.open_desktop_menu(100.0, 600.0));

        assert!(s.open_desktop_menu(600.0, 240.0));
        assert!(!s.start_open());
        let parent = s.layers().iter().find(|l| l.group == Group::Menu).unwrap();
        assert_eq!((parent.rect.x, parent.rect.y), (600, 240));
        assert!(s.covers(600.0, 240.0));
        assert!(!s.open_desktop_menu(600.0, 240.0));
        s.dismiss();

        assert!(s.open_desktop_menu(1279.0, 759.0));
        let parent = s
            .layers()
            .iter()
            .find(|l| l.group == Group::Menu)
            .unwrap()
            .rect;
        assert_eq!(parent.x + parent.w, 1280);
        assert!(parent.y >= 0 && parent.y + parent.h <= s.bar_y());
    }

    #[test]
    fn desktop_menu_launches_settings_only_after_uncanceled_release() {
        let mut s = shell();
        for (i, command) in [
            "glaze-settings --page displays",
            "glaze-settings --page appearance",
            "glaze-settings",
        ]
        .into_iter()
        .enumerate()
        {
            assert!(s.open_desktop_menu(600.0, 240.0));
            let p = target_point(&mut s, Target::MenuRow(i));
            let press = s.pointer_press(p.0, p.1, PointerButton::Left);
            assert!(press.consumed && press.actions.is_empty() && s.menu_open());
            s.pointer_motion(550.0, p.1);
            s.pointer_motion(p.0, p.1);
            assert_eq!(s.pointer_release(Some(p)), None);
            assert!(s.menu_open());

            s.pointer_press(p.0, p.1, PointerButton::Left);
            assert_eq!(
                s.pointer_release(Some(p)),
                Some(Action::Launch(command.into()))
            );
            assert!(!s.menu_open());
        }
    }

    #[test]
    fn search_button_filters_and_launches_the_selected_result() {
        let mut s = shell();
        s.apps[2].keywords.push("Browser".into());
        let (x, y) = target_point(&mut s, Target::Search);
        assert!(s.pointer_press(x, y, PointerButton::Left).consumed);
        assert!(s.start_open());
        assert_eq!(s.items, [Item::App(0), Item::App(1), Item::App(2)]);

        s.search_key("Down");
        assert_eq!(s.search.as_ref().unwrap().selected, 1);
        s.search_key("BROWSER FILE");
        assert_eq!(s.items, [Item::App(2)]);
        assert_eq!(s.search.as_ref().unwrap().selected, 0);
        s.search_key("é");
        assert!(s.items.is_empty());
        s.layers();
        assert!(s
            .elems
            .iter()
            .any(|e| matches!(e.content, Content::EmptyResults)));
        assert_eq!(s.search_key("Return"), None);
        assert!(s.start_open());
        s.search_key("BackSpace");
        assert_eq!(
            s.search_key("Return"),
            Some(Action::Launch("taoci-files".into()))
        );
        assert!(!s.start_open());
        assert!(s.search.is_none());
        assert_eq!(s.items[0], Item::Heading('F'));
    }

    #[test]
    fn search_puts_name_matches_before_keyword_matches() {
        let mut s = shell();
        // apps are sorted by name, so app 0 would come first
        let word = s.apps[2].name.to_lowercase();
        s.apps[0].keywords.push(word.clone());
        let (x, y) = target_point(&mut s, Target::Search);
        s.pointer_press(x, y, PointerButton::Left);
        s.search_key(&word);
        assert_eq!(s.items, [Item::App(2), Item::App(0)]);
    }

    #[test]
    fn typing_in_start_searches_with_hidden_taskbar_control() {
        let mut s = shell();
        s.cfg.search = CoreSearch::Hidden;
        s.dirty = true;
        let (x, y) = target_point(&mut s, Target::Start);
        assert!(s.elems.iter().all(|e| e.target != Target::Search));
        assert_eq!(s.search_key("htop"), None);
        assert!(s.search.is_none());

        s.pointer_press(x, y, PointerButton::Left);
        s.search_key(" ");
        let (x, y) = target_point(&mut s, Target::Row(0));
        s.pointer_press(x, y, PointerButton::Left);
        s.search_key("HtOp");
        assert_eq!(s.pointer_release(Some((x, y))), None);
        assert!(s.start_open());

        assert!(s
            .pointer_press(x, y, PointerButton::Left)
            .actions
            .is_empty());
        assert_eq!(
            s.pointer_release(Some((x, y))),
            Some(Action::Launch("htop".into()))
        );
        assert!(!s.start_open());
    }
}
