//! Two-pane Start menu (`launcher.style = "two-pane"`, the default).
//!
//! Layout (Windows 10 shape, Glaze paper look): a tall card flush to the
//! taskbar's top-left corner with
//! - a 48 px icon rail (menu toggle on top; account, documents, pictures,
//!   settings and power at the bottom). The menu toggle expands the rail
//!   over the list with labels (width spring), without resizing the popup;
//! - an A-Z app list with letter headers; a header opens a letter grid to
//!   jump; typing opens the app search page;
//! - a tile area with named groups of flat square tiles in three sizes
//!   (small 1x1, wide 2x1, large 2x2 on a 100 px grid) in paper, ink and
//!   terracotta fills. Tiles can be dragged to reorder, and right-click
//!   unpins or resizes them; the layout is kept in
//!   `$XDG_STATE_HOME/glaze/start-tiles.json`.
//!
//! Motion: the card slides up 28 px out of the taskbar edge with the items
//! fading in a beat later; closing slides down 12 px and fades faster. The
//! popover surface keeps one size the whole time (the slide is drawn by a
//! `SlideBin`), so there is no first-frame jump.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glaze_common::config::PanelPosition;
use glaze_common::model::AppEntry;
use glaze_service::search::search_apps;
use gtk4::prelude::*;
use gtk4::{gdk, glib};
use serde::{Deserialize, Serialize};

use crate::anim::Animator;
use crate::icons;
use crate::ink::Glyph;
use crate::menu::{self, Entry};
use crate::panel_ui::{self, Ctx};
use crate::slide::SlideBin;

const RAIL: i32 = 48;
const RAIL_OPEN: i32 = 208;
const LIST_W: i32 = 272;
const CELL: i32 = 100;
const GAP: i32 = 4;
const COLS: usize = 3;
pub const WIDTH: i32 = RAIL + LIST_W + COLS as i32 * CELL + (COLS as i32 - 1) * GAP + 32;
// Use logical pixels from the current monitor, including after a nested resize.
fn pane_size(width: i32, height: i32, position: PanelPosition, bar: i32) -> (i32, i32) {
    let (w, h) = if position.is_vertical() {
        (width - bar, height)
    } else {
        (width, height - bar)
    };
    ((w - 16).clamp(1, WIDTH), (h - 16).clamp(1, 720))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum TileSize {
    Small,
    Wide,
    Large,
}

impl TileSize {
    fn span(self) -> (usize, usize) {
        match self {
            TileSize::Small => (1, 1),
            TileSize::Wide => (2, 1),
            TileSize::Large => (2, 2),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Tile {
    app: String,
    size: TileSize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Group {
    name: String,
    tiles: Vec<Tile>,
}

fn tiles_path() -> std::path::PathBuf {
    glaze_common::paths::state_home().join("glaze/start-tiles.json")
}

/// First installed desktop id among `ids`, else an app in `category`.
fn pick(apps: &[AppEntry], ids: &[&str], category: &str) -> Option<String> {
    ids.iter()
        .find_map(|id| apps.iter().find(|a| a.id == *id && !a.no_display))
        .or_else(|| {
            apps.iter()
                .find(|a| !a.no_display && a.categories.iter().any(|c| c == category))
        })
        .map(|a| a.id.clone())
}

fn default_groups(apps: &[AppEntry]) -> Vec<Group> {
    let t = |ids: &[&str], cat: &str, size: TileSize| {
        pick(apps, ids, cat).map(|app| Tile { app, size })
    };
    let productivity = [
        t(
            &[
                "org.glaze.Files",
                "org.taoci.Files",
                "taoci-files",
                "thunar",
                "org.gnome.Nautilus",
            ],
            "FileManager",
            TileSize::Large,
        ),
        t(&["firefox", "firefox-esr"], "WebBrowser", TileSize::Wide),
        t(
            &["org.taoci.Terminal", "taoci-terminal", "foot"],
            "TerminalEmulator",
            TileSize::Small,
        ),
        t(
            &["org.taoci.Text", "taoci-text", "org.gnome.TextEditor"],
            "TextEditor",
            TileSize::Small,
        ),
        t(
            &[
                "org.taoci.Calculator",
                "taoci-calculator",
                "org.gnome.Calculator",
            ],
            "Calculator",
            TileSize::Small,
        ),
    ];
    let explore = [
        t(
            &["org.taoci.Store", "taoci-store"],
            "PackageManager",
            TileSize::Wide,
        ),
        t(
            &["org.glaze.Settings", "glaze-settings"],
            "Settings",
            TileSize::Small,
        ),
        t(
            &["org.taoci.Viewer", "org.gnome.Loupe", "org.gnome.Evince"],
            "Viewer",
            TileSize::Small,
        ),
        t(
            &[
                "org.taoci.Monitor",
                "taoci-monitor",
                "org.gnome.SystemMonitor",
            ],
            "Monitor",
            TileSize::Small,
        ),
    ];
    let mut dedupe = Vec::new();
    let mut mk = |name: &str, list: &[Option<Tile>]| Group {
        name: name.into(),
        tiles: list
            .iter()
            .flatten()
            .filter(|t| {
                let fresh = !dedupe.contains(&t.app);
                dedupe.push(t.app.clone());
                fresh
            })
            .cloned()
            .collect(),
    };
    vec![mk("Productivity", &productivity), mk("Explore", &explore)]
}

fn load_groups(apps: &[AppEntry]) -> Vec<Group> {
    std::fs::read_to_string(tiles_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<Group>>(&s).ok())
        .unwrap_or_else(|| default_groups(apps))
}

fn save_groups(groups: &[Group]) {
    let p = tiles_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(s) = serde_json::to_string_pretty(groups) {
        let _ = std::fs::write(p, s);
    }
}

/// Row-major packing of tiles into a `COLS`-wide grid.
fn pack(tiles: &[Tile]) -> Vec<(usize, usize)> {
    let mut used: Vec<[bool; COLS]> = Vec::new();
    let mut out = Vec::new();
    for t in tiles {
        let (w, h) = t.size.span();
        let mut placed = None;
        let mut row = 0;
        while placed.is_none() {
            while used.len() < row + h {
                used.push([false; COLS]);
            }
            for col in 0..=(COLS - w) {
                let free = (row..row + h).all(|r| (col..col + w).all(|c| !used[r][c]));
                if free {
                    placed = Some((col, row));
                    break;
                }
            }
            if placed.is_none() {
                row += 1;
            }
        }
        let (col, row) = placed.unwrap_or((0, 0));
        for line in used.iter_mut().skip(row).take(h) {
            for cell in line.iter_mut().skip(col).take(w) {
                *cell = true;
            }
        }
        out.push((col, row));
    }
    out
}

#[path = "search_targets.rs"]
mod search_targets;
use search_targets::Target;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    All,
    Apps,
    Settings,
    Files,
}

struct Pane {
    pop: gtk4::Popover,
    card: gtk4::Box,
    slide: SlideBin,
    content: gtk4::Box,
    pages: gtk4::Stack,
    search: gtk4::Box,
    search_entry: gtk4::Entry,
    search_status: gtk4::Label,
    search_results: gtk4::ListBox,
    scopes: Vec<gtk4::ToggleButton>,
    scope: Cell<Scope>,
    top: gtk4::Grid,
    top_index: Cell<i32>,
    split: gtk4::Box,
    preview: gtk4::Box,
    search_ids: RefCell<Vec<Target>>,
    search_generation: Cell<u64>,
    list_box: gtk4::Box,
    list_scroll: gtk4::ScrolledWindow,
    tiles_box: gtk4::Box,
    rail: gtk4::Box,
    rail_labels: RefCell<Vec<gtk4::Label>>,
    rail_open: Cell<bool>,
    jump: gtk4::Box,
    ctx: Ctx,
    anim: Animator,
    groups: RefCell<Vec<Group>>,
    headers: RefCell<Vec<(char, gtk4::Widget)>>,
    travel: Cell<f64>,
    closing: Cell<bool>,
    /// Last applied open progress (0..1), so a toggle mid-animation reverses from here.
    prog: Cell<f64>,
    closed_at: Cell<Option<std::time::Instant>>,
    kbd: RefCell<Option<Box<dyn FnOnce()>>>,
    position: PanelPosition,
}

/// Wire the two-pane Start menu to the Start button.
pub fn attach(
    button: &gtk4::Button,
    ctx: &Ctx,
    position: PanelPosition,
    monitor: Option<&gdk::Monitor>,
) -> Box<dyn Fn()> {
    let pop = gtk4::Popover::new();
    pop.add_css_class("glaze-popover");
    pop.add_css_class("glaze-start-pane");
    pop.set_has_arrow(false);
    // The layer-shell catcher handles outside clicks. A GTK autohide grab
    // would dismiss the popup before the Start button can animate it closed.
    pop.set_autohide(!gtk4_layer_shell::is_supported());
    pop.set_focusable(true);
    pop.set_parent(button);
    pop.set_position(panel_ui::popover_position(position));
    pop.set_halign(gtk4::Align::Start);

    let card = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    card.add_css_class("glaze-start-pane-card");

    let overlay = gtk4::Overlay::new();
    let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    let rail_space = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    rail_space.set_size_request(RAIL, -1);
    content.append(&rail_space);

    let list_scroll = gtk4::ScrolledWindow::new();
    list_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    list_scroll.set_size_request(LIST_W, -1);
    list_scroll.add_css_class("glaze-start-list");
    let list_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    list_scroll.set_child(Some(&list_box));
    content.append(&list_scroll);

    let tiles_scroll = gtk4::ScrolledWindow::new();
    tiles_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    tiles_scroll.set_hexpand(true);
    let tiles_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    tiles_box.add_css_class("glaze-start-tiles");
    tiles_scroll.set_child(Some(&tiles_box));
    content.append(&tiles_scroll);
    overlay.set_child(Some(&content));

    let rail = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    rail.add_css_class("glaze-start-rail");
    rail.set_halign(gtk4::Align::Start);
    rail.set_size_request(RAIL, -1);
    let rail_scroll = gtk4::ScrolledWindow::new();
    rail_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    rail_scroll.set_halign(gtk4::Align::Start);
    rail_scroll.set_child(Some(&rail));
    overlay.add_overlay(&rail_scroll);

    // Letter grid for jump-to-letter (hidden until a header is clicked).
    let jump = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    jump.add_css_class("glaze-start-jump");
    jump.set_halign(gtk4::Align::Start);
    jump.set_valign(gtk4::Align::Start);
    jump.set_margin_start(RAIL + 16);
    jump.set_margin_top(16);
    jump.set_visible(false);
    overlay.add_overlay(&jump);

    let search = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    search.add_css_class("glaze-start-search");
    let search_field = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    search_field.add_css_class("glaze-search");
    let glyph = icons::icon("search", Glyph::Search, 16, ctx.ink(), ctx.stroke());
    glyph.set_margin_start(8);
    search_field.append(&glyph);
    let search_entry = gtk4::Entry::new();
    search_entry.add_css_class("glaze-search-entry");
    search_entry.set_hexpand(true);
    search_entry.set_placeholder_text(Some("Search apps, settings and files"));
    search_entry.update_property(&[gtk4::accessible::Property::Label(
        "Search apps, settings and files",
    )]);
    search_field.append(&search_entry);
    let tabs = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let mut scopes: Vec<gtk4::ToggleButton> = Vec::new();
    for name in ["All", "Apps", "Settings", "Files"] {
        let tab = gtk4::ToggleButton::with_label(name);
        tab.add_css_class("search-tab");
        if let Some(first) = scopes.first() {
            tab.set_group(Some(first));
        }
        tabs.append(&tab);
        scopes.push(tab);
    }
    scopes[0].set_active(true);
    search.append(&tabs);

    let search_status = gtk4::Label::new(None);
    search_status.set_xalign(0.0);
    search_status.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    search_status.add_css_class("glaze-start-letter-label");
    search_status.set_visible(false);
    search.append(&search_status);

    let search_results = gtk4::ListBox::new();
    search_results.add_css_class("search-hits");
    search_results.set_activate_on_single_click(true);
    let results_scroll = gtk4::ScrolledWindow::new();
    results_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    results_scroll.set_vexpand(true);
    results_scroll.set_child(Some(&search_results));
    let top = gtk4::Grid::new();
    top.set_column_homogeneous(true);
    top.set_column_spacing(6);
    top.set_row_spacing(6);
    top.set_valign(gtk4::Align::Start);
    let grid_scroll = gtk4::ScrolledWindow::new();
    grid_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    grid_scroll.set_vexpand(true);
    grid_scroll.set_child(Some(&top));
    search.append(&grid_scroll);
    let split = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    split.set_homogeneous(true);
    let preview = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    preview.add_css_class("search-preview");
    preview.set_valign(gtk4::Align::Start);
    split.append(&results_scroll);
    let preview_scroll = gtk4::ScrolledWindow::new();
    preview_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    preview_scroll.set_child(Some(&preview));
    split.append(&preview_scroll);
    search.append(&split);
    search.append(&search_field);

    let pages = gtk4::Stack::new();
    pages.set_vhomogeneous(false);
    pages.set_hexpand(true);
    pages.add_named(&overlay, Some("start"));
    pages.add_named(&search, Some("search"));
    card.append(&pages);
    let slide = SlideBin::new(&card);
    pop.set_child(Some(&slide));

    // A popover sized for the old output can be dismissed immediately by GTK.
    let bar = panel_ui::panel_thickness(ctx);
    let fit = {
        let card = card.downgrade();
        let list = list_scroll.downgrade();
        let tiles = tiles_scroll.downgrade();
        let detail = preview_scroll.downgrade();
        let search = search.downgrade();
        move |width, height| {
            let (w, h) = pane_size(width, height, position, bar);
            let (Some(card), Some(list), Some(tiles), Some(detail), Some(search)) = (
                card.upgrade(),
                list.upgrade(),
                tiles.upgrade(),
                detail.upgrade(),
                search.upgrade(),
            ) else {
                return;
            };
            let two_columns = w >= WIDTH - LIST_W + 160;
            tiles.set_visible(two_columns);
            list.set_hexpand(!two_columns);
            list.set_width_request(if two_columns { LIST_W + w - WIDTH } else { 1 });
            detail.set_visible(w >= 500 && h >= 380);
            if h < 340 || w < 400 {
                search.add_css_class("compact-search");
                search.set_spacing(4);
            } else {
                search.remove_css_class("compact-search");
                search.set_spacing(12);
            }
            card.set_size_request(w, h);
            if let Some(pages) = card.first_child().and_downcast::<gtk4::Stack>() {
                if pages.visible_child_name().as_deref() == Some("search") {
                    card.set_height_request(h.min(520));
                }
            }
        }
    };
    if let Some(monitor) = monitor {
        let refresh = move |m: &gdk::Monitor| {
            let g = m.geometry();
            fit(g.width(), g.height());
        };
        refresh(monitor);
        let weak = monitor.downgrade();
        let on_page = refresh.clone();
        pages.connect_visible_child_name_notify(move |_| {
            if let Some(m) = weak.upgrade() {
                on_page(&m);
            }
        });
        let handler = Cell::new(Some(monitor.connect_geometry_notify(refresh)));
        let m = monitor.clone();
        button.connect_destroy(move |_| {
            if let Some(id) = handler.take() {
                m.disconnect(id);
            }
        });
    } else {
        fit(1280, 800);
    }

    let me = Rc::new(Pane {
        pop: pop.clone(),
        card,
        slide,
        content,
        pages,
        search,
        search_entry,
        search_status,
        search_results,
        scopes,
        scope: Cell::new(Scope::All),
        top,
        top_index: Cell::new(0),
        split,
        preview,
        search_ids: RefCell::new(Vec::new()),
        search_generation: Cell::new(0),
        list_box,
        list_scroll,
        tiles_box,
        rail,
        rail_labels: RefCell::new(Vec::new()),
        rail_open: Cell::new(false),
        jump,
        ctx: ctx.clone(),
        anim: Animator::new(
            "start-pane",
            button,
            ctx.motion,
            ctx.cfg.motion.log_frame_times,
        ),
        groups: RefCell::new(load_groups(ctx.registry.apps())),
        headers: RefCell::new(Vec::new()),
        travel: Cell::new(28.0),
        closing: Cell::new(false),
        prog: Cell::new(0.0),
        closed_at: Cell::new(None),
        kbd: RefCell::new(None),
        position,
    });
    {
        // Drop an app anywhere on the tile area (not on a tile): pin at the end.
        let dst = gtk4::DropTarget::new(glib::Type::STRING, gdk::DragAction::COPY);
        let m = Rc::downgrade(&me);
        dst.connect_drop(move |_, v, _, _| {
            let (Some(m), Ok(s)) = (m.upgrade(), v.get::<String>()) else {
                return false;
            };
            match s.strip_prefix("app:") {
                Some(app) => {
                    m.pin_tile(app);
                    true
                }
                None => false,
            }
        });
        tiles_scroll.add_controller(dst);
    }
    me.build_rail();
    me.build_list();
    me.build_tiles();

    let weak = Rc::downgrade(&me);
    me.search_entry.connect_changed(move |entry| {
        if let Some(m) = weak
            .upgrade()
            .filter(|m| m.pages.visible_child_name().as_deref() == Some("search"))
        {
            m.update_search(&entry.text());
        }
    });
    for (button, scope) in
        me.scopes
            .iter()
            .zip([Scope::All, Scope::Apps, Scope::Settings, Scope::Files])
    {
        let weak = Rc::downgrade(&me);
        button.connect_toggled(move |b| {
            if !b.is_active() {
                return;
            }
            if let Some(m) = weak.upgrade() {
                m.scope.set(scope);
                if m.pages.visible_child_name().as_deref() == Some("search") {
                    m.update_search(&m.search_entry.text());
                    m.search_entry.grab_focus_without_selecting();
                }
            }
        });
    }
    let weak = Rc::downgrade(&me);
    me.search_results.connect_row_selected(move |_, row| {
        if let (Some(m), Some(r)) = (weak.upgrade(), row) {
            m.show_match(r.index());
        }
    });
    let weak = Rc::downgrade(&me);
    me.search_results.connect_row_activated(move |_, row| {
        if let Some(m) = weak.upgrade() {
            m.launch_search_row(row);
        }
    });
    let weak = Rc::downgrade(&me);
    me.search_entry.connect_activate(move |_| {
        if let Some(m) = weak.upgrade() {
            if !m.split.is_visible() {
                if let Some(b) = m.top_button(m.top_index.get()) {
                    b.emit_clicked();
                }
            } else if let Some(row) = m.search_results.selected_row() {
                m.launch_search_row(&row);
            }
        }
    });
    {
        let key = gtk4::EventControllerKey::new();
        key.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let m = me.clone();
        key.connect_key_pressed(move |_, k, _, state| m.on_key(k, state));
        pop.add_controller(key);
    }
    {
        let m = me.clone();
        let b = button.clone();
        button.connect_clicked(move |_| {
            // A key toggle (lone Super) is never swallowed; the guard only
            // absorbs the pointer click that dismissed the popover a moment ago.
            let forced = crate::launcher::take_forced_toggle();
            let just_closed = m.pop.is_autohide()
                && !forced
                && m.closed_at
                    .get()
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(250));
            if m.pop.is_visible() {
                if m.closing.get() {
                    m.reopen();
                } else {
                    m.close();
                }
            } else if just_closed {
                m.closed_at.set(None);
            } else {
                m.open(&b);
            }
        });
    }
    {
        let m = me.clone();
        let b = button.clone();
        pop.connect_closed(move |_| {
            eprintln!(
                "[glaze-shell] start pane: closed (closing={})",
                m.closing.get()
            );
            m.closed_at.set(Some(std::time::Instant::now()));
            if let Some(r) = m.kbd.borrow_mut().take() {
                r();
            }
            b.remove_css_class("glaze-open");
            m.set_rail(false);
            m.jump.set_visible(false);
            m.pages.set_visible_child_name("start");
            m.search_generation.set(m.search_generation.get() + 1);
            m.scopes[0].set_active(true);
            m.search_entry.set_text("");
        });
    }
    let weak = Rc::downgrade(&me);
    let button = button.downgrade();
    Box::new(move || {
        if let (Some(m), Some(b)) = (weak.upgrade(), button.upgrade()) {
            // Search toggles like the Launcher button.
            let just_closed = m.pop.is_autohide()
                && m.closed_at
                    .get()
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(250));
            if m.pop.is_visible() && !m.closing.get() {
                m.close();
                return;
            }
            if just_closed {
                m.closed_at.set(None);
                return;
            }
            if m.pop.is_visible() {
                m.reopen();
            } else {
                m.open(&b);
            }
            m.show_search();
        }
    })
}

impl Pane {
    fn apply_progress(&self, p: f64) {
        let p = p.clamp(0.0, 1.0);
        self.prog.set(p);
        self.card.set_opacity((p / 0.4).min(1.0));
        let content_opacity = ((p - 0.25) / 0.75).clamp(0.0, 1.0);
        self.content.set_opacity(content_opacity);
        self.search.set_opacity(content_opacity);
        // The rail fades with the list so it never lingers alone mid-close.
        self.rail.set_opacity(((p - 0.15) / 0.5).clamp(0.0, 1.0));
        let dir = if self.position == PanelPosition::Top {
            -1.0
        } else {
            1.0
        };
        self.slide.set_offset(dir * self.travel.get() * (1.0 - p));
    }

    fn open(self: &Rc<Self>, button: &gtk4::Button) {
        eprintln!("[glaze-shell] start pane: open");
        *self.kbd.borrow_mut() = Some(menu::hold_keyboard(button.upcast_ref()));
        button.add_css_class("glaze-open");
        self.closing.set(false);
        self.travel.set(28.0);
        self.apply_progress(if crate::backend::in_glaze_session() {
            1.0
        } else {
            0.0
        });
        let weak = Rc::downgrade(self);
        crate::catcher::guard(
            &self.pop,
            Rc::new(move || {
                if let Some(m) = weak.upgrade() {
                    m.close();
                }
            }),
        );
        self.pop.popup();
        self.pop.grab_focus();
        if crate::backend::in_glaze_session() {
            return;
        }

        let me = Rc::downgrade(self);
        self.anim.animate(
            "p",
            0.0,
            1.0,
            self.ctx.tokens.metrics.motion_menu_ms as f64 + 40.0,
            move |v| {
                if let Some(m) = me.upgrade() {
                    m.apply_progress(v);
                }
            },
            None,
        );
    }

    /// Toggle pressed while the close animation runs: turn around from the
    /// current progress (spring keeps its velocity), no restart from zero.
    fn reopen(self: &Rc<Self>) {
        self.closing.set(false);
        if crate::backend::in_glaze_session() {
            return;
        }
        let me = Rc::downgrade(self);
        self.anim.animate(
            "p",
            self.prog.get(),
            1.0,
            self.ctx.tokens.metrics.motion_menu_ms as f64 + 40.0,
            move |v| {
                if let Some(m) = me.upgrade() {
                    m.apply_progress(v);
                }
            },
            None,
        );
    }

    fn close(self: &Rc<Self>) {
        if self.closing.replace(true) {
            return;
        }
        if crate::backend::in_glaze_session() {
            self.pop.popdown();
            return;
        }
        self.travel.set(28.0);
        // An open rail would stay a wide opaque slab over the fading list;
        // fold it away together with the fade.
        self.set_rail(false);
        let me = Rc::downgrade(self);
        let me2 = self.clone();
        let from = self.prog.get();
        self.anim.animate(
            "p",
            from,
            0.0,
            self.ctx.tokens.metrics.motion_micro_ms as f64,
            move |v| {
                if let Some(m) = me.upgrade() {
                    m.apply_progress(v);
                }
            },
            Some(Box::new(move || {
                if me2.closing.get() {
                    me2.pop.popdown();
                }
            })),
        );
    }

    fn launch(self: &Rc<Self>, id: &str) {
        // Glaze's own apps install as reverse-DNS desktop ids.
        let alias = match id {
            "glaze-settings" => Some("org.glaze.Settings"),
            _ => None,
        };
        match self
            .ctx
            .registry
            .get(id)
            .or_else(|| alias.and_then(|a| self.ctx.registry.get(a)))
        {
            Some(app) => panel_ui::launch(app),
            // Not a desktop entry: run it as a command.
            None => {
                crate::classic_menu::run_argv(&[id]);
            }
        }
        self.close();
    }

    // ---- rail --------------------------------------------------------------

    fn rail_item(
        self: &Rc<Self>,
        name: &str,
        glyph: Glyph,
        label: &str,
        on: impl Fn(&Rc<Pane>, &gtk4::Button) + 'static,
    ) -> gtk4::Button {
        let b = gtk4::Button::new();
        b.add_css_class("glaze-rail-item");
        b.set_tooltip_text(Some(label));
        let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 14);
        let icon = icons::icon(name, glyph, 18, self.ctx.ink(), self.ctx.stroke());
        icon.set_size_request(RAIL - 2, -1);
        line.append(&icon);
        let l = gtk4::Label::new(Some(label));
        l.set_xalign(0.0);
        l.set_visible(false);
        line.append(&l);
        self.rail_labels.borrow_mut().push(l);
        b.set_child(Some(&line));
        let m = Rc::downgrade(self);
        b.connect_clicked(move |b| {
            if let Some(m) = m.upgrade() {
                on(&m, b);
            }
        });
        b
    }

    fn build_rail(self: &Rc<Self>) {
        let menu_b = self.rail_item("apps", Glyph::Window, "Launcher", |m, _| {
            m.set_rail(!m.rail_open.get())
        });
        self.rail.append(&menu_b);
        let spacer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        spacer.set_vexpand(true);
        self.rail.append(&spacer);
        let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
        let home = glaze_common::paths::home_dir().unwrap_or_default();
        let (docs, pics) = (
            home.join("Documents").display().to_string(),
            home.join("Pictures").display().to_string(),
        );
        let items: Vec<gtk4::Button> = vec![
            // Account (Windows 10): Lock and Log out live here, not under Power.
            self.rail_item("lock", Glyph::Lock, &user, |m, b| m.account_menu(b)),
            self.rail_item("folder", Glyph::Folder, "Documents", move |m, _| {
                crate::classic_menu::open_path(&docs);
                m.close();
            }),
            self.rail_item("folder", Glyph::Folder, "Pictures", move |m, _| {
                crate::classic_menu::open_path(&pics);
                m.close();
            }),
            self.rail_item("settings", Glyph::Settings, "Settings", |m, _| {
                m.launch("glaze-settings")
            }),
            self.rail_item("power", Glyph::Power, "Power", |m, b| m.power_menu(b)),
        ];
        for b in items {
            self.rail.append(&b);
        }
    }

    /// Expand the rail over the list (labels shown) or collapse it.
    fn set_rail(self: &Rc<Self>, open: bool) {
        if self.rail_open.replace(open) == open {
            return;
        }
        if open {
            self.rail.add_css_class("glaze-rail-open");
            for l in self.rail_labels.borrow().iter() {
                l.set_visible(true);
            }
        }
        let rail = self.rail.clone();
        let me = Rc::downgrade(self);
        let (from, to) = if open {
            (RAIL, RAIL_OPEN)
        } else {
            (RAIL_OPEN, RAIL)
        };
        self.anim.animate(
            "rail",
            from as f64,
            to as f64,
            self.ctx.tokens.metrics.motion_menu_ms as f64,
            move |v| rail.set_size_request(v.round() as i32, -1),
            Some(Box::new(move || {
                if let Some(m) = me.upgrade() {
                    if !m.rail_open.get() {
                        m.rail.remove_css_class("glaze-rail-open");
                        for l in m.rail_labels.borrow().iter() {
                            l.set_visible(false);
                        }
                    }
                }
            })),
        );
    }

    /// Windows 10 rail menu: opens straight above its button, left edges
    /// flush, over the list.
    fn rail_menu(self: &Rc<Self>, at: &gtk4::Button, v: Vec<Entry>) {
        menu::popup(at, None, gtk4::PositionType::Top, &self.ctx, v);
    }

    fn power_menu(self: &Rc<Self>, at: &gtk4::Button) {
        let mk = |icon: &'static str, label: &str, argv: &'static [&'static str]| {
            Entry::item(Some(icon), label, move || {
                crate::classic_menu::run_argv(argv);
            })
        };
        let v = vec![
            mk("sleep", "Sleep", &["sh", "-c", crate::SUSPEND_SH]),
            mk("power", "Shut down", &["sh", "-c", crate::POWEROFF_SH]),
            mk("restart", "Restart", &["sh", "-c", crate::REBOOT_SH]),
        ];
        self.rail_menu(at, v);
    }

    fn account_menu(self: &Rc<Self>, at: &gtk4::Button) {
        let mk = |icon: &'static str, label: &str, argv: &'static [&'static str]| {
            Entry::item(Some(icon), label, move || {
                crate::classic_menu::run_argv(argv);
            })
        };
        let v = vec![
            mk("lock", "Lock", &["sh", "-c", crate::LOCK_SH]),
            mk("logout", "Log out", &["sh", "-c", crate::LOGOUT_SH]),
        ];
        self.rail_menu(at, v);
    }

    // ---- A-Z list ----------------------------------------------------------

    fn build_list(self: &Rc<Self>) {
        while let Some(c) = self.list_box.first_child() {
            self.list_box.remove(&c);
        }
        self.headers.borrow_mut().clear();
        let mut apps: Vec<&AppEntry> = self
            .ctx
            .registry
            .apps()
            .iter()
            .filter(|a| !a.no_display)
            .collect();
        apps.sort_by_key(|a| a.name.to_lowercase());
        let mut current: Option<char> = None;
        for a in apps {
            let first = a
                .name
                .chars()
                .next()
                .map(|c| {
                    if c.is_ascii_alphabetic() {
                        c.to_ascii_uppercase()
                    } else {
                        '#'
                    }
                })
                .unwrap_or('#');
            if current != Some(first) {
                current = Some(first);
                let hb = gtk4::Button::with_label(&first.to_string());
                hb.add_css_class("glaze-start-letter");
                hb.set_halign(gtk4::Align::Start);
                let m = Rc::downgrade(self);
                hb.connect_clicked(move |_| {
                    if let Some(m) = m.upgrade() {
                        m.show_jump();
                    }
                });
                self.list_box.append(&hb);
                self.headers.borrow_mut().push((first, hb.upcast()));
            }
            let row = gtk4::Button::new();
            row.add_css_class("glaze-start-row");
            let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
            line.append(&panel_ui::app_icon_sized(&self.ctx, &a.id, Some(a), 24));
            let l = gtk4::Label::new(Some(&a.name));
            l.set_xalign(0.0);
            l.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            line.append(&l);
            row.set_child(Some(&line));
            let id = a.id.clone();
            let m = Rc::downgrade(self);
            row.connect_clicked(move |_| {
                if let Some(m) = m.upgrade() {
                    m.launch(&id);
                }
            });
            // Right-click: pin to Start (adds a small tile) / open.
            let id2 = a.id.clone();
            let m2 = Rc::downgrade(self);
            let g = gtk4::GestureClick::new();
            g.set_button(3);
            let rw = row.clone();
            g.connect_released(move |_, _, x, y| {
                let Some(m) = m2.upgrade() else { return };
                let (ma, ia) = (m.clone(), id2.clone());
                let (mb, ib) = (m.clone(), id2.clone());
                // At the pointer, opening downward (Windows 10).
                menu::popup(
                    &rw,
                    Some(gdk::Rectangle::new(x as i32, y as i32, 1, 1)),
                    gtk4::PositionType::Bottom,
                    &m.ctx,
                    vec![
                        Entry::item(Some("start"), "Open", move || ma.launch(&ia)),
                        Entry::item(Some("pin"), "Pin to Start", move || mb.pin_tile(&ib)),
                    ],
                );
            });
            row.add_controller(g);
            // Drag onto the tiles to pin (onto a tile: placed before it).
            let src = gtk4::DragSource::new();
            src.set_actions(gdk::DragAction::COPY);
            let payload = format!("app:{}", a.id);
            src.connect_prepare(move |_, _, _| {
                Some(gdk::ContentProvider::for_value(&payload.to_value()))
            });
            drag_icon_from(&src, row.upcast_ref());
            row.add_controller(src);
            self.list_box.append(&row);
        }
    }

    fn show_jump(self: &Rc<Self>) {
        while let Some(c) = self.jump.first_child() {
            self.jump.remove(&c);
        }
        let grid = gtk4::Grid::new();
        grid.set_row_spacing(2);
        grid.set_column_spacing(2);
        let present: Vec<char> = self.headers.borrow().iter().map(|(c, _)| *c).collect();
        let letters: Vec<char> = std::iter::once('#').chain('A'..='Z').collect();
        for (i, c) in letters.iter().enumerate() {
            let b = gtk4::Button::with_label(&c.to_string());
            b.add_css_class("glaze-start-jump-key");
            b.set_sensitive(present.contains(c));
            let (m, c) = (Rc::downgrade(self), *c);
            b.connect_clicked(move |_| {
                if let Some(m) = m.upgrade() {
                    m.jump_to(c);
                }
            });
            grid.attach(&b, (i % 4) as i32, (i / 4) as i32, 1, 1);
        }
        self.jump.append(&grid);
        self.jump.set_visible(true);
    }

    fn jump_to(self: &Rc<Self>, c: char) {
        self.jump.set_visible(false);
        let target = self
            .headers
            .borrow()
            .iter()
            .find(|(h, _)| *h == c)
            .map(|(_, w)| w.clone());
        let Some(w) = target else { return };
        let y = w
            .compute_point(&self.list_box, &gtk4::graphene::Point::new(0.0, 0.0))
            .map(|p| p.y() as f64)
            .unwrap_or(0.0);
        let adj = self.list_scroll.vadjustment();
        let from = adj.value();
        let to = y.min(adj.upper() - adj.page_size()).max(0.0);
        self.anim.animate(
            "scroll",
            from,
            to,
            self.ctx.tokens.metrics.motion_menu_ms as f64,
            move |v| adj.set_value(v),
            None,
        );
    }

    fn show_search(self: &Rc<Self>) {
        self.jump.set_visible(false);
        self.set_rail(false);
        self.pages.set_visible_child_name("search");
        if self.search_entry.text().is_empty() {
            self.update_search("");
        }
        self.search_entry.grab_focus();
    }

    fn top_button(&self, index: i32) -> Option<gtk4::Button> {
        if index < 0 {
            return None;
        }
        self.top.child_at(index % 4, index / 4).and_downcast()
    }

    fn select_top(&self, index: i32) {
        let Some(b) = self.top_button(index) else {
            return;
        };
        if let Some(prev) = self.top_button(self.top_index.get()) {
            prev.remove_css_class("glaze-selected");
        }
        self.top_index.set(index);
        b.add_css_class("glaze-selected");
        if let Some(viewport) = b
            .ancestor(gtk4::Viewport::static_type())
            .and_downcast::<gtk4::Viewport>()
        {
            viewport.scroll_to(&b, None);
        }
    }

    fn top_apps(self: &Rc<Self>) {
        // Reuse the grid on every open until pinning or sorting changes it.
        if self.top.first_child().is_none() {
            let mut seen = std::collections::HashSet::new();
            let groups = self.groups.borrow();
            let apps = groups
                .iter()
                .flat_map(|g| &g.tiles)
                .filter_map(|t| self.ctx.registry.get(&t.app))
                .filter(|a| !a.no_display && seen.insert(&a.id))
                .take(self.ctx.cfg.launcher.search_limit.clamp(1, 8));
            for (i, a) in apps.enumerate() {
                let b = gtk4::Button::new();
                b.add_css_class("search-tile");
                let col = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
                let icon = panel_ui::app_icon_sized(&self.ctx, &a.id, Some(a), 34);
                icon.set_halign(gtk4::Align::Center);
                col.append(&icon);
                let label = gtk4::Label::new(Some(&a.name));
                label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                label.set_max_width_chars(15);
                col.append(&label);
                b.set_child(Some(&col));
                b.set_tooltip_text(Some(&a.name));
                let weak = Rc::downgrade(self);
                let id = a.id.clone();
                b.connect_clicked(move |_| {
                    if let Some(m) = weak.upgrade() {
                        m.launch(&id)
                    }
                });
                self.top.attach(&b, i as i32 % 4, i as i32 / 4, 1, 1);
            }
        }
        self.select_top(0);
    }

    fn show_match(self: &Rc<Self>, index: i32) {
        let Some(target) = self.search_ids.borrow().get(index as usize).cloned() else {
            return;
        };
        while let Some(w) = self.preview.first_child() {
            self.preview.remove(&w);
        }
        let icon = |n, g| icons::icon(n, g, 48, self.ctx.ink(), self.ctx.stroke());
        let (image, title, kind) = match &target {
            Target::App(id) => {
                let app = self.ctx.registry.get(id);
                (
                    panel_ui::app_icon_sized(&self.ctx, id, app, 48),
                    app.map_or(id.as_str(), |a| &a.name).to_owned(),
                    "App",
                )
            }
            Target::Page(_, title) => (
                icon("settings", Glyph::Settings),
                title.to_string(),
                "Settings",
            ),
            Target::File(path) => (
                icon("folder", Glyph::Folder),
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                "File or folder",
            ),
            Target::Copy(value) => (
                icon("edit-copy", Glyph::Window),
                value.clone(),
                "Calculation",
            ),
        };
        image.set_halign(gtk4::Align::Center);
        self.preview.append(&image);
        let name = gtk4::Label::new(Some(&title));
        name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        name.set_max_width_chars(26);
        name.set_tooltip_text(Some(&title));
        name.add_css_class("search-heading");
        self.preview.append(&name);
        self.preview.append(&gtk4::Label::new(Some(kind)));
        let weak = Rc::downgrade(self);
        let open = panel_ui::menu_item(
            if matches!(target, Target::Copy(_)) {
                "Copy result"
            } else {
                "Open"
            },
            move || {
                if let Some(m) = weak.upgrade() {
                    if let Some(row) = m.search_results.selected_row() {
                        m.launch_search_row(&row)
                    }
                }
            },
        );
        self.preview.append(&open);
        if let Target::App(id) = target {
            let pinned = self
                .groups
                .borrow()
                .iter()
                .any(|g| g.tiles.iter().any(|t| t.app == id));
            let weak = Rc::downgrade(self);
            let pin = panel_ui::menu_item(
                if pinned {
                    "Unpin from Start"
                } else {
                    "Pin to Start"
                },
                move || {
                    if let Some(m) = weak.upgrade() {
                        let pos = m.groups.borrow().iter().enumerate().find_map(|(i, g)| {
                            g.tiles.iter().position(|t| t.app == id).map(|j| (i, j))
                        });
                        if let Some((i, j)) = pos {
                            m.unpin_tile(i, j)
                        } else {
                            m.pin_tile(&id)
                        }
                        m.show_match(index);
                    }
                },
            );
            self.preview.append(&pin);
        }
        self.preview.set_visible(true);
    }

    fn extra_result(&self, name: &str, glyph: Glyph, title: &str) {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        row.append(&icons::icon(
            name,
            glyph,
            24,
            self.ctx.ink(),
            self.ctx.stroke(),
        ));
        let label = gtk4::Label::new(Some(title));
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        row.append(&label);
        self.search_results.append(&row);
    }

    fn update_search(self: &Rc<Self>, query: &str) {
        let generation = self.search_generation.get() + 1;
        self.search_generation.set(generation);
        while let Some(row) = self.search_results.first_child() {
            self.search_results.remove(&row);
        }
        let mut ids = self.search_ids.borrow_mut();
        ids.clear();
        let query = query.trim();
        self.search_status.set_visible(false);
        let scope = self.scope.get();
        let home = query.is_empty() && matches!(scope, Scope::All | Scope::Apps);
        self.split.set_visible(!home);
        self.preview.set_visible(false);
        if let Some(scroll) = self.top.ancestor(gtk4::ScrolledWindow::static_type()) {
            scroll.set_visible(home);
        }
        self.search_status.set_visible(true);
        if home {
            self.top_apps();
            self.search_status
                .set_label(if self.top.first_child().is_some() {
                    "Top apps"
                } else {
                    "Type to search apps"
                });
            return;
        }
        self.search_status.set_label("Results");
        let limit = self.ctx.cfg.launcher.search_limit.max(1);
        let lower = query.to_lowercase();
        if let Some(value) = search_targets::calculate(query).filter(|_| scope == Scope::All) {
            self.extra_result(
                "edit-copy",
                Glyph::Window,
                &format!("{value}   ·   Copy result"),
            );
            ids.push(Target::Copy(value));
        }
        let hits = if matches!(scope, Scope::Apps | Scope::All) && ids.len() < limit {
            search_apps(self.ctx.registry.apps(), query, limit - ids.len())
        } else {
            Vec::new()
        };
        let apps: Vec<_> = hits
            .iter()
            .filter_map(|hit| self.ctx.registry.get(&hit.app_id))
            .filter(|a| !a.no_display)
            .collect();
        let prefix = apps
            .iter()
            .take_while(|app| app.name.to_lowercase().starts_with(&lower))
            .count();
        let add_app = |app: &AppEntry| {
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
            row.append(&panel_ui::app_icon_sized(&self.ctx, &app.id, Some(app), 24));
            let label = gtk4::Label::new(Some(&app.name));
            label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            row.append(&label);
            self.search_results.append(&row);
            Target::App(app.id.clone())
        };
        ids.extend(apps[..prefix].iter().map(|a| add_app(a)));
        if scope == Scope::Settings || (scope == Scope::All && lower.chars().count() >= 2) {
            for (slug, title) in search_targets::pages(&lower).take(if scope == Scope::Settings {
                limit
            } else {
                2.min(limit - ids.len())
            }) {
                self.extra_result(
                    "settings",
                    Glyph::Settings,
                    &format!("{title}   ·   Settings"),
                );
                ids.push(Target::Page(slug, title));
            }
        }
        let remaining = limit - ids.len();
        ids.extend(apps[prefix..].iter().take(remaining).map(|a| add_app(a)));
        let lookup = matches!(scope, Scope::All | Scope::Files)
            && lower.chars().count() >= 3
            && ids.len() < limit;
        if lookup {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
                if !weak
                    .upgrade()
                    .is_some_and(|m| m.search_generation.get() == generation)
                {
                    return;
                }
                glib::spawn_future_local(async move {
                    let paths = gtk4::gio::spawn_blocking(move || search_targets::files(&lower))
                        .await
                        .unwrap_or_default();
                    let Some(m) = weak
                        .upgrade()
                        .filter(|m| m.search_generation.get() == generation)
                    else {
                        return;
                    };
                    let mut ids = m.search_ids.borrow_mut();
                    let was_empty = ids.is_empty();
                    for path in paths.into_iter().take(limit - ids.len()) {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        let folder = path
                            .parent()
                            .and_then(|p| p.file_name())
                            .unwrap_or_default()
                            .to_string_lossy();
                        m.extra_result("folder", Glyph::Folder, &format!("{name}   ·   {folder}"));
                        ids.push(Target::File(path));
                    }
                    let empty = ids.is_empty();
                    drop(ids);
                    m.search_status
                        .set_label(if empty { "No results" } else { "Results" });
                    if was_empty && !empty {
                        m.search_results
                            .select_row(m.search_results.row_at_index(0).as_ref());
                    }
                });
            });
        }
        let empty = ids.is_empty();
        drop(ids);
        if scope == Scope::Files && query.chars().count() < 3 {
            self.search_status
                .set_label("Type at least three characters to search files");
        } else if empty {
            self.search_status
                .set_label(if lookup { "Searching…" } else { "No results" });
            self.search_status.set_visible(true);
        } else {
            self.search_results
                .select_row(self.search_results.row_at_index(0).as_ref());
        }
    }

    fn launch_search_row(self: &Rc<Self>, row: &gtk4::ListBoxRow) {
        let id = self.search_ids.borrow().get(row.index() as usize).cloned();
        match id {
            Some(Target::App(app)) => return self.launch(&app),
            Some(Target::Page(page, _)) => {
                crate::classic_menu::run_argv(&["glaze-settings", "--page", page]);
            }
            Some(Target::Copy(value)) => self.search_entry.clipboard().set_text(&value),
            Some(Target::File(path)) => {
                use gtk4::gio;
                let uri = gio::File::for_path(path).uri();
                glib::spawn_future_local(async move {
                    if let Err(e) = gio::AppInfo::launch_default_for_uri_future(
                        &uri,
                        gio::AppLaunchContext::NONE,
                    )
                    .await
                    {
                        eprintln!("[glaze-shell] Could not open search result: {e}");
                    }
                });
            }
            None => return,
        }
        self.close();
    }

    fn on_key(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        let searching = self.pages.visible_child_name().as_deref() == Some("search");
        if key == gdk::Key::Escape {
            if searching && !self.search_entry.text().is_empty() {
                self.search_entry.set_text("");
                self.search_entry.grab_focus();
            } else if self.jump.is_visible() {
                self.jump.set_visible(false);
            } else if self.rail_open.get() {
                self.set_rail(false);
            } else {
                self.close();
            }
            return glib::Propagation::Stop;
        }
        let shortcuts = gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::META_MASK;
        if !state.intersects(shortcuts) {
            let editing = searching && self.search_entry.focus_child().is_some();
            if editing && !self.split.is_visible() {
                let delta = match key {
                    gdk::Key::Up => -4,
                    gdk::Key::Down => 4,
                    gdk::Key::Left => -1,
                    gdk::Key::Right => 1,
                    _ => 0,
                };
                if delta != 0 {
                    self.select_top(self.top_index.get() + delta);
                    return glib::Propagation::Stop;
                }
            }
            if editing && matches!(key, gdk::Key::Up | gdk::Key::Down) {
                let list = &self.search_results;
                let step = if key == gdk::Key::Up { -1 } else { 1 };
                let index = list.selected_row().map_or(0, |row| row.index() + step);
                if let Some(row) = list.row_at_index(index) {
                    list.select_row(Some(&row));
                    if let (Some(adj), Some(bounds)) = (list.adjustment(), row.compute_bounds(list))
                    {
                        let y = f64::from(bounds.y());
                        adj.clamp_page(y, y + f64::from(bounds.height()));
                    }
                }
                return glib::Propagation::Stop;
            }
            if !searching {
                if let Some(text) = key
                    .to_unicode()
                    .filter(|c| !c.is_control() && !c.is_whitespace())
                {
                    self.show_search();
                    self.search_entry.set_text(&text.to_string());
                    self.search_entry.set_position(-1);
                    return glib::Propagation::Stop;
                }
            }
        }
        glib::Propagation::Proceed
    }

    // ---- tiles -------------------------------------------------------------

    fn build_tiles(self: &Rc<Self>) {
        while let Some(c) = self.tiles_box.first_child() {
            self.tiles_box.remove(&c);
        }
        let groups = self.groups.borrow().clone();
        for (gi, g) in groups.iter().enumerate() {
            if g.tiles.is_empty() {
                continue;
            }
            let h = gtk4::Label::new(Some(&g.name));
            h.add_css_class("glaze-tile-group");
            h.set_xalign(0.0);
            self.tiles_box.append(&h);
            let grid = gtk4::Grid::new();
            grid.set_row_spacing(GAP as u32);
            grid.set_column_spacing(GAP as u32);
            grid.set_column_homogeneous(true);
            let places = pack(&g.tiles);
            let last_row = places
                .iter()
                .zip(&g.tiles)
                .map(|((_, r), t)| r + t.size.span().1)
                .max()
                .unwrap_or(0);
            for (ti, (t, (col, row))) in g.tiles.iter().zip(places).enumerate() {
                let (w, hh) = t.size.span();
                let tile = self.tile_widget(t, gi, ti, ti % 3);
                grid.attach(&tile, col as i32, row as i32, w as i32, hh as i32);
            }
            // Keep the columns at CELL even with only wide tiles.
            for c in 0..COLS {
                let ghost = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
                ghost.set_size_request(CELL, 0);
                grid.attach(&ghost, c as i32, last_row as i32, 1, 1);
            }
            self.tiles_box.append(&grid);
        }
    }

    fn tile_widget(self: &Rc<Self>, t: &Tile, gi: usize, ti: usize, tone: usize) -> gtk4::Widget {
        let app = self.ctx.registry.get(&t.app).cloned();
        let (w, h) = t.size.span();
        let b = gtk4::Button::new();
        b.add_css_class("glaze-tile");
        b.add_css_class(["glaze-tile-accent", "glaze-tile-ink", "glaze-tile-paper"][tone]);
        b.set_size_request(
            CELL * w as i32 + GAP * (w as i32 - 1),
            CELL * h as i32 + GAP * (h as i32 - 1),
        );
        let ov = gtk4::Overlay::new();
        let px = if t.size == TileSize::Large { 48 } else { 32 };
        let palette = &self.ctx.tokens.palette;
        let ink = palette.text_primary;
        let icon = panel_ui::app_icon_tinted(&self.ctx, &t.app, app.as_ref(), px, ink);
        icon.set_halign(gtk4::Align::Center);
        icon.set_valign(gtk4::Align::Center);
        ov.set_child(Some(&icon));
        let name = app
            .as_ref()
            .map(|a| a.name.clone())
            .unwrap_or_else(|| t.app.clone());
        let l = gtk4::Label::new(Some(&name));
        l.add_css_class("glaze-tile-name");
        l.set_halign(gtk4::Align::Start);
        l.set_valign(gtk4::Align::End);
        l.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        l.set_wrap(true);
        l.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        l.set_lines(2);
        l.set_max_width_chars(if w > 1 { 22 } else { 12 });
        ov.add_overlay(&l);
        b.set_child(Some(&ov));
        b.set_tooltip_text(Some(&name));
        {
            let (m, id) = (Rc::downgrade(self), t.app.clone());
            b.connect_clicked(move |_| {
                if let Some(m) = m.upgrade() {
                    m.launch(&id);
                }
            });
        }
        // Right-click: unpin / resize.
        {
            let m = Rc::downgrade(self);
            let g = gtk4::GestureClick::new();
            g.set_button(3);
            let bw = b.clone();
            g.connect_released(move |_, _, x, y| {
                let Some(m) = m.upgrade() else { return };
                let size = |s: TileSize, label: &str| {
                    let m = m.clone();
                    Entry::item(None, label, move || m.resize_tile(gi, ti, s))
                };
                let mu = m.clone();
                // At the pointer, opening downward (Windows 10).
                menu::popup(
                    &bw,
                    Some(gdk::Rectangle::new(x as i32, y as i32, 1, 1)),
                    gtk4::PositionType::Bottom,
                    &m.ctx,
                    vec![
                        Entry::item(Some("unpin"), "Unpin from Start", move || {
                            mu.unpin_tile(gi, ti)
                        }),
                        Entry::sub(
                            Some("layout-tile"),
                            "Resize",
                            vec![
                                size(TileSize::Small, "Small"),
                                size(TileSize::Wide, "Wide"),
                                size(TileSize::Large, "Large"),
                            ],
                        ),
                    ],
                );
            });
            b.add_controller(g);
        }
        // Drag to reorder: drop a tile on another to move it before it.
        let src = gtk4::DragSource::new();
        src.set_actions(gdk::DragAction::MOVE);
        let payload = format!("{gi}:{ti}");
        src.connect_prepare(move |_, _, _| {
            Some(gdk::ContentProvider::for_value(&payload.to_value()))
        });
        drag_icon_from(&src, b.upcast_ref());
        b.add_controller(src);
        let dst = gtk4::DropTarget::new(
            glib::Type::STRING,
            gdk::DragAction::MOVE | gdk::DragAction::COPY,
        );
        let m = Rc::downgrade(self);
        dst.connect_drop(move |_, v, _, _| {
            let Some(m) = m.upgrade() else { return false };
            let Ok(s) = v.get::<String>() else {
                return false;
            };
            if let Some(app) = s.strip_prefix("app:") {
                m.pin_tile_at(app, gi, ti);
                return true;
            }
            let mut it = s.split(':').filter_map(|p| p.parse::<usize>().ok());
            let (Some(sg), Some(st)) = (it.next(), it.next()) else {
                return false;
            };
            m.move_tile((sg, st), (gi, ti));
            true
        });
        b.add_controller(dst);
        b.upcast()
    }

    fn commit_tiles(self: &Rc<Self>) {
        while let Some(w) = self.top.first_child() {
            self.top.remove(&w);
        }
        save_groups(&self.groups.borrow());
        self.build_tiles();
    }

    fn move_tile(self: &Rc<Self>, from: (usize, usize), to: (usize, usize)) {
        if from == to {
            return;
        }
        {
            let mut g = self.groups.borrow_mut();
            if from.0 >= g.len() || from.1 >= g[from.0].tiles.len() || to.0 >= g.len() {
                return;
            }
            let t = g[from.0].tiles.remove(from.1);
            let idx = to.1.min(g[to.0].tiles.len());
            g[to.0].tiles.insert(idx, t);
        }
        self.commit_tiles();
    }

    fn resize_tile(self: &Rc<Self>, gi: usize, ti: usize, size: TileSize) {
        if let Some(t) = self
            .groups
            .borrow_mut()
            .get_mut(gi)
            .and_then(|g| g.tiles.get_mut(ti))
        {
            t.size = size;
        }
        self.commit_tiles();
    }

    fn unpin_tile(self: &Rc<Self>, gi: usize, ti: usize) {
        if let Some(g) = self.groups.borrow_mut().get_mut(gi) {
            if ti < g.tiles.len() {
                g.tiles.remove(ti);
            }
        }
        self.commit_tiles();
    }

    /// Pin `id` before tile `ti` of group `gi` (moves it there if pinned).
    fn pin_tile_at(self: &Rc<Self>, id: &str, gi: usize, ti: usize) {
        {
            let mut g = self.groups.borrow_mut();
            if gi >= g.len() {
                return;
            }
            let mut tile = Tile {
                app: id.to_string(),
                size: TileSize::Small,
            };
            let mut at = ti;
            for (i, grp) in g.iter_mut().enumerate() {
                if let Some(j) = grp.tiles.iter().position(|t| t.app == id) {
                    tile = grp.tiles.remove(j);
                    if i == gi && j < at {
                        at -= 1;
                    }
                }
            }
            let at = at.min(g[gi].tiles.len());
            g[gi].tiles.insert(at, tile);
        }
        self.commit_tiles();
    }

    fn pin_tile(self: &Rc<Self>, id: &str) {
        {
            let mut g = self.groups.borrow_mut();
            if g.iter().any(|g| g.tiles.iter().any(|t| t.app == id)) {
                return;
            }
            if g.is_empty() {
                g.push(Group {
                    name: "Pinned".into(),
                    tiles: Vec::new(),
                });
            }
            g[0].tiles.push(Tile {
                app: id.to_string(),
                size: TileSize::Small,
            });
        }
        self.commit_tiles();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_fits_resized_output() {
        assert_eq!(
            pane_size(1232, 431, PanelPosition::Bottom, 40),
            (WIDTH, 375)
        );
        assert_eq!(pane_size(410, 750, PanelPosition::Left, 40), (354, 720));
        assert_eq!(pane_size(1920, 1080, PanelPosition::Top, 48), (WIDTH, 720));
    }

    #[test]
    fn packing_fills_rows_and_respects_spans() {
        let t = |s| Tile {
            app: "a".into(),
            size: s,
        };
        let p = pack(&[
            t(TileSize::Large),
            t(TileSize::Small),
            t(TileSize::Small),
            t(TileSize::Wide),
        ]);
        assert_eq!(p, vec![(0, 0), (2, 0), (2, 1), (0, 2)]);
    }
}

/// Drag `widget`'s own look under the pointer, where it was grabbed, instead
/// of GTK's default (the payload text).
fn drag_icon_from(src: &gtk4::DragSource, widget: &gtk4::Widget) {
    // `prepare` is first-wins (the payload handler), so the grab point comes
    // from a press watcher that never claims the event.
    let at = Rc::new(std::cell::Cell::new((0.0, 0.0)));
    let press = gtk4::GestureClick::new();
    press.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let at2 = at.clone();
    press.connect_pressed(move |g, _, x, y| {
        at2.set((x, y));
        g.set_state(gtk4::EventSequenceState::Denied);
    });
    widget.add_controller(press);
    let w = widget.downgrade();
    src.connect_drag_begin(move |s, _| {
        let Some(w) = w.upgrade() else { return };
        let (x, y) = at.get();
        s.set_icon(
            Some(&gtk4::WidgetPaintable::new(Some(&w))),
            x as i32,
            y as i32,
        );
    });
}
