//! Themes: the installed ones, with add and remove, and the theme store.
//! A theme is a TOML file (`glaze_design::overrides`), so adding one never
//! needs a new build.

use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::{gio, glib};

use glaze_common::config::{AppearanceConfig, DesktopConfig};
use glaze_common::config_check::{theme_dirs, theme_source, BUNDLED_THEMES};
use glaze_common::wallpaper;
use glaze_design::overrides::ThemeOverrides;
use glaze_design::{ColorScheme, ThemeKind, ThemeTokens};

use super::appearance::dot_css;
use super::preview::{Walls, SIZE};
use crate::catalog::Page;
use crate::store::{value_of, Change, Doc};
use crate::theme_store::{self, State, StoreTheme};
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;
use crate::{themeio, validate};

/// A theme that can be picked on this computer.
struct Installed {
    name: String,
    kind: ThemeKind,
    /// Value for `appearance.theme_file`, none for the two built-in looks.
    spec: Option<String>,
    overrides: ThemeOverrides,
    /// The file, when it is the user's own and can be removed.
    own: Option<PathBuf>,
}

/// Every installed theme and the index of the one in use.
fn installed(appearance: &AppearanceConfig) -> (Vec<Installed>, usize) {
    let dirs = theme_dirs();
    let user_dir = themeio::user_theme_dir();
    let files = themeio::installed();
    let current = appearance.theme_file.as_deref();
    let mut list: Vec<Installed> = [("Celadon", ThemeKind::Celadon), ("Clay", ThemeKind::Clay)]
        .into_iter()
        .map(|(name, kind)| Installed {
            name: name.into(),
            kind,
            spec: None,
            overrides: ThemeOverrides::default(),
            own: None,
        })
        .collect();
    let mut selected = list
        .iter()
        .position(|t| t.kind == appearance.theme)
        .unwrap_or(0);

    let mut specs: Vec<String> = BUNDLED_THEMES.iter().map(|(k, _)| k.to_string()).collect();
    for (stem, path) in &files {
        if current != path.to_str() && !specs.contains(stem) {
            specs.push(stem.clone());
        }
    }
    if let Some(spec) = current {
        if !specs.iter().any(|s| s == spec) {
            specs.push(spec.into());
        }
    }
    for spec in specs {
        let active = current == Some(spec.as_str());
        let Ok((_, source)) = theme_source(&spec, &dirs) else {
            continue;
        };
        let own = files
            .iter()
            .find(|(stem, path)| *stem == spec && path.parent() == Some(user_dir.as_path()))
            .map(|(_, path)| path.clone());
        // Older Glaze installs left files that only name a built-in look.
        if !active && own.is_none() && ["clay", "classic"].contains(&spec.as_str()) {
            continue;
        }
        if source.parse::<toml::Table>().is_err() {
            continue;
        }
        let overrides = ThemeOverrides::from_toml_str(&source).0;
        if active {
            selected = list.len();
        }
        list.push(Installed {
            name: overrides.name.clone().unwrap_or_else(|| spec.clone()),
            kind: overrides.base.unwrap_or(appearance.theme),
            spec: Some(spec),
            overrides,
            own,
        });
    }
    (list, selected)
}

/// Name of the theme in use, for the Appearance page.
pub fn current_name(appearance: &AppearanceConfig) -> String {
    let (mut list, selected) = installed(appearance);
    list.swap_remove(selected).name
}

/// Pick a theme. Look settings made on top of the old one go away with it.
fn pick(
    app: &App,
    kind: ThemeKind,
    spec: Option<&str>,
    name: &str,
    wallpaper: Option<&str>,
) -> Result<(), String> {
    let mut changes = vec![
        Change::Set(Doc::Main, "appearance.theme".into(), value_of(&kind)),
        match spec {
            Some(spec) => Change::Set(Doc::Main, "appearance.theme_file".into(), spec.into()),
            None => Change::Remove(Doc::Main, "appearance.theme_file".into()),
        },
    ];
    themeio::clear_look(&mut changes);
    if let Some(set) = wallpaper {
        changes.push(Change::Set(
            Doc::Main,
            "desktop.wallpaper_set".into(),
            set.into(),
        ));
        changes.push(Change::Remove(Doc::Main, "desktop.wallpaper".into()));
    }
    app.apply(changes, &format!("Theme: {name}"), false)
}

/// The id and title of the theme's wallpaper, when it is not up already.
fn other_wallpaper(
    desktop: &DesktopConfig,
    kind: ThemeKind,
    overrides: &ThemeOverrides,
) -> Option<(String, String)> {
    let id = wallpaper::theme_set(kind, overrides);
    if desktop.wallpaper.is_none() && desktop.wallpaper_set == id {
        return None;
    }
    let (_, manifest) = wallpaper::load_manifest(&wallpaper::search_dirs())?;
    let title = manifest.set(id)?.title.clone();
    Some((id.to_string(), title))
}

/// Use a theme. Asks first whether its wallpaper should come along.
fn use_theme(
    app: &App,
    kind: ThemeKind,
    spec: Option<&str>,
    name: &str,
    overrides: &ThemeOverrides,
    focus: &'static str,
) {
    let (a, spec, n) = (app.clone(), spec.map(String::from), name.to_string());
    let apply = move |wallpaper: Option<&str>| match pick(&a, kind, spec.as_deref(), &n, wallpaper)
    {
        Ok(()) => {
            a.apply_style();
            a.rebuild(Some(focus));
        }
        Err(e) => a.toast_error(&e),
    };
    let Some((id, title)) = other_wallpaper(&app.cfg().desktop, kind, overrides) else {
        apply(None);
        return;
    };
    widgets::choose(
        app,
        &format!("Use “{name}”?"),
        &format!("This theme comes with a wallpaper, {title}. You can use it too or keep yours."),
        ["Theme only", "Theme and wallpaper"],
        move |both| apply(both.then_some(id.as_str())),
    );
}

/// The theme in light and dark, without the user's own changes.
fn both_schemes(kind: ThemeKind, overrides: &ThemeOverrides) -> [ThemeTokens; 2] {
    ColorScheme::ALL.map(|scheme| {
        let mut t = ThemeTokens::for_kind(kind, scheme);
        overrides.apply(&mut t);
        t
    })
}

fn picture(
    app: &App,
    wall: &Rc<Walls>,
    kind: ThemeKind,
    overrides: &ThemeOverrides,
) -> gtk::DrawingArea {
    let tokens = Rc::new(both_schemes(kind, overrides));
    let wall = wall.get(app, wallpaper::theme_set(kind, overrides));
    let app = Rc::downgrade(app);
    let area = wall.picture(SIZE.0 as i32, SIZE.1 as i32, move || {
        let dark = app
            .upgrade()
            .is_some_and(|a| a.tokens().scheme == ColorScheme::Dark);
        (tokens.clone(), usize::from(dark))
    });
    area.add_css_class("fs-theme-picture");
    area
}

/// A grid of theme tiles, three to a row, fewer in a narrow window.
fn grid() -> gtk::FlowBox {
    let flow = gtk::FlowBox::new();
    flow.add_css_class("fs-themes");
    flow.set_selection_mode(gtk::SelectionMode::None);
    flow.set_homogeneous(true);
    flow.set_max_children_per_line(3);
    flow.set_min_children_per_line(1);
    flow.set_column_spacing(20);
    flow.set_row_spacing(18);
    flow
}

/// The tiles hold the focus, the cells around them only add a Tab stop.
fn skip_cells(flow: &gtk::FlowBox) {
    let mut cell = flow.first_child();
    while let Some(c) = cell {
        c.set_focusable(false);
        cell = c.next_sibling();
    }
}

/// Picture on top, then the name with whatever belongs to it at the end.
fn tile(
    picture: &impl IsA<gtk::Widget>,
    name: &str,
    about: Option<&str>,
    end: Option<&gtk::Widget>,
) -> gtk::Box {
    let tile = gtk::Box::new(gtk::Orientation::Vertical, 7);
    tile.set_halign(gtk::Align::Start);
    tile.append(picture);
    let foot = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    foot.add_css_class("fs-theme-foot");
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    for (s, class) in [(Some(name), "fs-tile-title"), (about, "fs-tile-sub")] {
        let Some(s) = s else { continue };
        let l = gtk::Label::new(Some(s));
        l.add_css_class(class);
        l.set_xalign(0.0);
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        l.set_max_width_chars(1);
        l.set_hexpand(true);
        l.set_tooltip_text(Some(s));
        text.append(&l);
    }
    foot.append(&text);
    if let Some(w) = end {
        w.set_valign(gtk::Align::Center);
        foot.append(w);
    }
    tile.append(&foot);
    tile
}

fn use_installed(app: &App, t: &Installed) {
    let focus = "appearance.theme_file";
    use_theme(app, t.kind, t.spec.as_deref(), &t.name, &t.overrides, focus);
}

fn installed_grid(app: &App, wall: &Rc<Walls>) -> (gtk::FlowBox, Option<gtk::Button>) {
    let flow = grid();
    let (list, selected) = installed(&app.cfg().appearance);
    let mut focus = None;
    // Clay's bundled recolours share its tile, as colour dots.
    let is_colour = |t: &Installed| {
        t.own.is_none()
            && t.spec
                .as_deref()
                .is_some_and(|s| BUNDLED_THEMES.iter().any(|(k, _)| *k == s))
    };
    let mut tiles: Vec<Vec<(bool, Rc<Installed>)>> = Vec::new();
    let mut colours = Vec::new();
    for (i, t) in list.into_iter().enumerate() {
        let entry = (i == selected, Rc::new(t));
        if is_colour(&entry.1) {
            colours.push(entry);
        } else {
            tiles.push(vec![entry]);
        }
    }
    if let Some(clay) = tiles
        .iter_mut()
        .find(|t| t[0].1.spec.is_none() && t[0].1.kind == ThemeKind::Clay)
    {
        clay.append(&mut colours);
    }
    for group in tiles {
        let (active, t) = group.iter().find(|(on, _)| *on).unwrap_or(&group[0]);
        let b = gtk::Button::new();
        b.add_css_class("fs-theme-pick");
        b.set_child(Some(&picture(app, wall, t.kind, &t.overrides)));
        b.update_property(&[gtk::accessible::Property::Label(&if *active {
            format!("{}, in use", t.name)
        } else {
            format!("Use {}", t.name)
        })]);
        if *active {
            b.add_css_class("fs-selected");
            focus = Some(b.clone());
        } else {
            let (a, t) = (app.clone(), t.clone());
            b.connect_clicked(move |_| use_installed(&a, &t));
        }
        let end: Option<gtk::Widget> = if group.len() > 1 {
            Some(colour_dots(app, &group).upcast())
        } else {
            t.own.clone().map(|path| {
                let more = more_menu(app, &t.name, path, *active);
                // The same menu on a right click anywhere on the picture.
                let click = gtk::GestureClick::builder().button(3).build();
                let menu = more.downgrade();
                click.connect_pressed(move |_, _, _, _| {
                    if let Some(menu) = menu.upgrade() {
                        menu.popup();
                    }
                });
                b.add_controller(click);
                more.upcast()
            })
        };
        flow.insert(&tile(&b, &t.name, None, end.as_ref()), -1);
    }
    skip_cells(&flow);
    (flow, focus)
}

fn colour_dots(app: &App, group: &[(bool, Rc<Installed>)]) -> gtk::Box {
    let dots = gtk::Box::new(gtk::Orientation::Horizontal, 7);
    let dark = usize::from(app.tokens().scheme == ColorScheme::Dark);
    for (active, t) in group {
        let b = gtk::Button::new();
        b.add_css_class("fs-swatch");
        b.add_css_class("fs-swatch-small");
        if *active {
            b.add_css_class("fs-selected");
        }
        b.set_tooltip_text(Some(&t.name));
        b.update_property(&[gtk::accessible::Property::Label(&format!("Use {}", t.name))]);
        let accent = both_schemes(t.kind, &t.overrides)[dark].palette.accent;
        let css = gtk::CssProvider::new();
        css.load_from_string(&dot_css(&accent.to_rgb().to_hex()));
        #[allow(deprecated)]
        b.style_context()
            .add_provider(&css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 20);
        if !active {
            let (a, t) = (app.clone(), t.clone());
            b.connect_clicked(move |_| use_installed(&a, &t));
        }
        dots.append(&b);
    }
    dots
}

fn more_menu(app: &App, name: &str, path: PathBuf, active: bool) -> gtk::MenuButton {
    let remove = gtk::Button::with_label("Remove…");
    remove.add_css_class("fs-menu-item");
    let pop = gtk::Popover::new();
    pop.set_has_arrow(false);
    pop.set_child(Some(&remove));
    let more = gtk::MenuButton::new();
    more.add_css_class("fs-more");
    more.set_child(Some(&gtk::Label::new(Some("⋯"))));
    more.set_popover(Some(&pop));
    more.set_tooltip_text(Some("More"));
    more.update_property(&[gtk::accessible::Property::Label(&format!(
        "More for {name}"
    ))]);
    let (a, name) = (app.clone(), name.to_string());
    let pop = pop.downgrade();
    remove.connect_clicked(move |_| {
        if let Some(pop) = pop.upgrade() {
            pop.popdown();
        }
        remove_dialog(&a, &name, path.clone(), active);
    });
    more
}

fn remove_dialog(app: &App, name: &str, path: PathBuf, active: bool) {
    let from_store = std::fs::read_to_string(&path).is_ok_and(|s| theme_store::stamp(&s).is_some());
    let mut text = if from_store {
        "You can add it again from the theme store.".to_string()
    } else {
        "This deletes the theme file. It cannot be undone.".to_string()
    };
    if active {
        text.push_str(" Glaze goes back to its default theme.");
    }
    let (a, n) = (app.clone(), name.to_string());
    widgets::confirm(
        app,
        &format!("Remove “{name}”?"),
        &text,
        "Remove",
        true,
        move || {
            // Leave the theme first, a config must never name a missing file.
            if active {
                let mut changes = vec![
                    Change::Remove(Doc::Main, "appearance.theme".into()),
                    Change::Remove(Doc::Main, "appearance.theme_file".into()),
                ];
                themeio::clear_look(&mut changes);
                if a.apply(changes, "Default theme", false).is_err() {
                    return;
                }
            }
            match std::fs::remove_file(&path) {
                Ok(()) => {
                    a.rebuild(Some("appearance.theme_file"));
                    a.toast(&format!("Removed “{n}”"), false);
                }
                Err(e) => a.toast_error(&format!("{}: {e}", path.display())),
            }
        },
    );
}

/// Show the store's themes. Returns the first button, for keyboard focus.
fn fill_store(
    app: &App,
    wall: &Rc<Walls>,
    flow: &gtk::FlowBox,
    themes: Vec<StoreTheme>,
) -> Option<gtk::Button> {
    let mut first = None;
    while let Some(c) = flow.first_child() {
        flow.remove(&c);
    }
    for t in themes {
        let kind = t.overrides.base.unwrap_or_default();
        let (label, state) = match theme_store::state(&t) {
            State::New => ("Install", State::New),
            State::Update(p) => ("Update", State::Update(p)),
            State::Installed(p) => ("Use", State::Installed(p)),
        };
        let b = widgets::action_button(label);
        if let State::Installed(path) = &state {
            let spec = app.cfg().appearance.theme_file;
            if spec.is_some() && spec.as_deref() == path.file_stem().and_then(|s| s.to_str()) {
                b.set_label("In use");
                b.set_sensitive(false);
            }
        }
        b.update_property(&[gtk::accessible::Property::Label(&format!(
            "{label} {}",
            t.name
        ))]);
        first.get_or_insert_with(|| b.clone());
        let shot = picture(app, wall, kind, &t.overrides);
        let cell = tile(
            &shot,
            &t.name,
            Some(&format!("By {}", t.author)),
            Some(b.upcast_ref()),
        );
        shot.set_tooltip_text(Some(&t.description));
        flow.insert(&cell, -1);
        let a = app.clone();
        b.connect_clicked(move |_| {
            let done = match &state {
                State::Installed(path) => {
                    let spec = path.file_stem().unwrap_or_default().to_string_lossy();
                    use_theme(&a, kind, Some(&spec), &t.name, &t.overrides, "themes.store");
                    return;
                }
                State::New => theme_store::install(&t).map(|_| format!("Installed “{}”", t.name)),
                State::Update(_) => {
                    theme_store::install(&t).map(|_| format!("Updated “{}”", t.name))
                }
            };
            match done {
                Ok(note) => {
                    a.apply_style();
                    a.rebuild(Some("themes.store"));
                    a.toast(&note, false);
                }
                Err(e) => a.toast_error(&e),
            }
        });
    }
    skip_cells(flow);
    first
}

fn store_card(app: &App, wall: &Rc<Walls>) -> Card {
    let card = Card::new("Theme store", Some("Loading themes…"));
    card.plain();
    let flow = grid();
    card.add(&flow);
    let retry = widgets::action_button("Try again");
    retry.set_visible(false);
    card.heading.append(&retry);

    let cached = theme_store::cached();
    card.note.set_visible(cached.is_empty());
    flow.set_visible(!cached.is_empty());
    let ids = |themes: &[StoreTheme]| -> Vec<(String, u32)> {
        themes.iter().map(|t| (t.id.clone(), t.version)).collect()
    };
    let shown = ids(&cached);
    let first = fill_store(app, wall, &flow, cached);
    app.register(
        "themes.store",
        &card.frame,
        first.as_ref().unwrap_or(&retry),
    );

    let load = {
        let (a, flow) = (Rc::downgrade(app), flow.downgrade());
        let (note, retry) = (card.note.downgrade(), retry.downgrade());
        let wall = wall.clone();
        move || {
            let (a, flow, note, retry) = (a.clone(), flow.clone(), note.clone(), retry.clone());
            let (shown, wall) = (shown.clone(), wall.clone());
            glib::spawn_future_local(async move {
                let got = gio::spawn_blocking(theme_store::fetch)
                    .await
                    .unwrap_or_else(|_| Err("The theme store could not be read.".into()));
                let (Some(a), Some(flow), Some(note), Some(retry)) =
                    (a.upgrade(), flow.upgrade(), note.upgrade(), retry.upgrade())
                else {
                    return;
                };
                match got {
                    Ok(themes) => {
                        note.set_text("The store is empty for now.");
                        note.set_visible(themes.is_empty());
                        flow.set_visible(!themes.is_empty());
                        retry.set_visible(false);
                        // Same list as last time: leave the tiles, and focus, alone.
                        if ids(&themes) != shown {
                            fill_store(&a, &wall, &flow, themes);
                        }
                    }
                    Err(e) => {
                        note.set_text(&e);
                        note.set_visible(true);
                        retry.set_visible(true);
                    }
                }
            });
        }
    };
    // Ask the store once per run, and only when this page is on screen.
    let first = load.clone();
    card.frame.connect_map(move |_| {
        if theme_store::first_visit() {
            first();
        }
    });
    retry.connect_clicked(move |b| {
        b.set_visible(false);
        load();
    });
    card
}

pub fn build(app: &App) -> gtk::Widget {
    let page = PageBuilder::new(app, Page::Themes);
    let wall = Rc::new(Walls::default());
    let mine = Card::new("Installed", None);
    mine.plain();
    let (flow, focus) = installed_grid(app, &wall);
    mine.add(&flow);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let import = widgets::action_button("Add from file…");
    let save = widgets::action_button("Save current look…");
    let a = app.clone();
    import.connect_clicked(move |_| import_dialog(&a));
    let a = app.clone();
    save.connect_clicked(move |_| save_theme_dialog(&a));
    actions.append(&import);
    actions.append(&save);
    mine.heading.append(&actions);
    app.register(
        "appearance.theme_file",
        &mine.frame,
        focus.as_ref().unwrap_or(&import),
    );
    page.add(&mine.frame);
    page.add(&store_card(app, &wall).frame);
    // Night falls while the page is open: show the dark pictures.
    let wall = Rc::downgrade(&wall);
    app.on_change.borrow_mut().push(Box::new(move |_| {
        if let Some(wall) = wall.upgrade() {
            wall.redraw();
        }
    }));
    page.finish()
}

// ---- add from a file, save the current look ---------------------------------

pub fn import_dialog(app: &App) {
    let filter = gtk::FileFilter::new();
    filter.add_pattern("*.toml");
    filter.set_name(Some("Glaze theme files (*.toml)"));
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let d = gtk::FileDialog::builder()
        .title("Import a Glaze theme")
        .modal(true)
        .filters(&filters)
        .build();
    let a = app.clone();
    d.open(Some(&app.window), gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else { return };
        let Some(path) = file.path() else { return };
        import_path(&a, &path);
    });
}

pub fn import_path(app: &App, path: &std::path::Path) {
    let src = match glaze_common::config_check::read_theme_path(path) {
        Ok(s) => s,
        Err(e) => {
            app.toast_error(&format!("{}: {e}", path.display()));
            return;
        }
    };
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let c = themeio::check(&src, &stem);
    let go = {
        let a = app.clone();
        let checked = c.clone();
        move || {
            let r = crate::cli::install_theme(&mut a.store.borrow_mut(), &src, &checked);
            match r {
                Ok(_) => {
                    a.after_change();
                    a.toast(&format!("Imported theme “{}”", checked.name), true);
                    a.rebuild(None);
                }
                Err(e) => a.toast_error(&e),
            }
        }
    };
    if !c.parses {
        app.toast_error(&format!("{} is not a theme file", path.display()));
        return;
    }
    if c.issues.is_empty() {
        go();
        return;
    }
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let l = gtk::Label::new(Some(&format!(
        "“{}” has {} problem(s). Keys with errors are ignored; the rest applies.",
        c.name,
        c.issues.len()
    )));
    l.set_wrap(true);
    l.set_xalign(0.0);
    body.append(&l);
    for i in c.issues.iter().take(8) {
        let x = gtk::Label::new(Some(&format!(
            "{}: {}",
            if i.path.is_empty() { "file" } else { &i.path },
            i.message
        )));
        x.add_css_class(if i.is_error() { "fs-error" } else { "fs-warn" });
        x.set_xalign(0.0);
        x.set_wrap(true);
        body.append(&x);
    }
    let cancel = gtk::Button::with_label("Cancel");
    let ok = gtk::Button::with_label("Import anyway");
    ok.add_css_class("fs-primary");
    let w = widgets::dialog(app, "Import theme", &body, vec![cancel.clone(), ok.clone()]);
    let wc = w.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(window) = wc.upgrade() {
            window.close();
        }
    });
    let wc = w.downgrade();
    ok.connect_clicked(move |_| {
        if let Some(window) = wc.upgrade() {
            window.close();
            go();
        }
    });
}

fn save_theme_dialog(app: &App) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let name = gtk::Entry::new();
    name.set_placeholder_text(Some("Theme name"));
    name.update_property(&[gtk::accessible::Property::Label("Theme name")]);
    body.append(&name);
    let err = gtk::Label::new(None);
    err.add_css_class("fs-error");
    err.set_xalign(0.0);
    err.set_visible(false);
    body.append(&err);
    let cancel = gtk::Button::with_label("Cancel");
    let export = gtk::Button::with_label("Export file…");
    let save = gtk::Button::with_label("Save theme");
    export.set_sensitive(false);
    save.set_sensitive(false);
    save.add_css_class("fs-primary");
    let w = widgets::dialog(
        app,
        "Save as theme",
        &body,
        vec![cancel.clone(), export.clone(), save.clone()],
    );
    name.grab_focus();
    let wc = w.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = wc.upgrade() {
            w.close();
        }
    });
    {
        let (err, save, export) = (err.clone(), save.clone(), export.clone());
        name.connect_changed(move |e| match validate::theme_name(&e.text()) {
            Ok(_) => {
                err.set_visible(false);
                save.set_sensitive(true);
                export.set_sensitive(true);
            }
            Err(m) => {
                err.set_text(&m);
                err.set_visible(true);
                save.set_sensitive(false);
                export.set_sensitive(false);
            }
        });
    }
    w.set_default_widget(Some(&save));
    name.set_activates_default(true);
    let a = app.clone();
    let dialog = w.downgrade();
    let entry = name.downgrade();
    save.connect_clicked(move |_| {
        let (Some(dialog), Some(entry)) = (dialog.upgrade(), entry.upgrade()) else {
            return;
        };
        let Ok(name) = validate::theme_name(&entry.text()) else {
            return;
        };
        let text = theme_text(&a, &name);
        let path = themeio::destination(&themeio::user_theme_dir(), &name, &text);
        match crate::store::atomic_write(&path, &text) {
            Ok(()) => {
                dialog.close();
                a.rebuild(Some("appearance.theme_file"));
                a.toast(&format!("Saved theme “{name}”"), false);
            }
            Err(e) => a.toast_error(&e.to_string()),
        }
    });
    let a = app.clone();
    let nm = name.downgrade();
    let w = w.downgrade();
    export.connect_clicked(move |_| {
        let (Some(w), Some(nm)) = (w.upgrade(), nm.upgrade()) else {
            return;
        };
        let Ok(n) = validate::theme_name(&nm.text()) else {
            return;
        };
        w.close();
        let d = gtk::FileDialog::builder()
            .title("Export theme")
            .modal(true)
            .initial_name(format!("{}.toml", validate::theme_slug(&n)))
            .build();
        let a2 = a.clone();
        d.save(Some(&a.window), gio::Cancellable::NONE, move |res| {
            let Ok(file) = res else { return };
            let Some(path) = file.path() else { return };
            export_to(&a2, &path, &n);
        });
    });
}

fn theme_text(app: &App, name: &str) -> String {
    let cfg = app.cfg();
    let src = crate::cli::active_theme_src(&cfg);
    themeio::export(&cfg, name, src.as_deref())
}

fn export_to(app: &App, path: &std::path::Path, name: &str) {
    let text = theme_text(app, name);
    match crate::store::atomic_write(path, &text) {
        Ok(()) => app.toast(&format!("Exported “{name}” to {}", path.display()), false),
        Err(e) => app.toast_error(&format!("{}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theme_in_use_is_found() {
        for (kind, spec) in [
            (ThemeKind::Celadon, None),
            (ThemeKind::Clay, None),
            (ThemeKind::Clay, Some("fern")),
            (ThemeKind::Clay, Some("tide")),
            (ThemeKind::Clay, Some("ember")),
        ] {
            let ap = AppearanceConfig {
                theme: kind,
                theme_file: spec.map(String::from),
                ..Default::default()
            };
            let (list, selected) = installed(&ap);
            assert!(spec.is_some() || list[selected].kind == kind);
            assert_eq!(list[selected].spec.as_deref(), spec);
        }
    }
}
