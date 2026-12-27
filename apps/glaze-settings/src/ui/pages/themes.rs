//! Themes: the installed ones, with add and remove, and the theme store.
//! A theme is a TOML file (`glaze_design::overrides`), so adding one never
//! needs a new build.

use std::path::PathBuf;

use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::{gio, glib};

use glaze_common::config::AppearanceConfig;
use glaze_common::config_check::{theme_dirs, theme_source, BUNDLED_THEMES};
use glaze_design::overrides::ThemeOverrides;
use glaze_design::{Color, ColorScheme, ThemeKind, ThemeTokens};

use super::appearance::{hills, rounded};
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
fn pick(app: &App, kind: ThemeKind, spec: Option<&str>, name: &str) -> Result<(), String> {
    let mut changes = vec![
        Change::Set(Doc::Main, "appearance.theme".into(), value_of(&kind)),
        match spec {
            Some(spec) => Change::Set(Doc::Main, "appearance.theme_file".into(), spec.into()),
            None => Change::Remove(Doc::Main, "appearance.theme_file".into()),
        },
    ];
    themeio::clear_look(&mut changes);
    app.apply(changes, &format!("Theme: {name}"), false)
}

/// The theme in light and dark, without the user's own changes.
fn both_schemes(kind: ThemeKind, overrides: &ThemeOverrides) -> [ThemeTokens; 2] {
    ColorScheme::ALL.map(|scheme| {
        let mut t = ThemeTokens::for_kind(kind, scheme);
        overrides.apply(&mut t);
        t
    })
}

fn picture(kind: ThemeKind, overrides: &ThemeOverrides) -> gtk::DrawingArea {
    let tokens = both_schemes(kind, overrides);
    let clay = kind == ThemeKind::Clay && overrides.palette_light.is_empty();
    let area = gtk::DrawingArea::new();
    area.add_css_class("fs-theme-picture");
    area.set_content_width(PICTURE.0 as i32);
    area.set_content_height(PICTURE.1 as i32);
    area.set_draw_func(move |area, cr, w, h| {
        cr.scale(f64::from(w) / PICTURE.0, f64::from(h) / PICTURE.1);
        rounded(cr, 0.0, 0.0, PICTURE.0, PICTURE.1, 10.0);
        cr.clip();
        for (i, t) in tokens.iter().enumerate() {
            let _ = cr.save();
            cr.rectangle(i as f64 * HALF, 0.0, HALF, PICTURE.1);
            cr.clip();
            let _ = cr.save();
            cr.scale(PICTURE.0 / 104.0, PICTURE.1 / 64.0);
            paint(cr, t.palette.canvas);
            let _ = cr.paint();
            hills(cr, &t.palette, i == 1, clay);
            let _ = cr.restore();
            cr.translate(i as f64 * HALF, 0.0);
            draw_desktop(cr, t, &area.pango_context());
            let _ = cr.restore();
        }
    });
    area
}

const PICTURE: (f64, f64) = (195.0, 120.0);
const HALF: f64 = PICTURE.0 / 2.0;

fn paint(cr: &gtk::cairo::Context, c: Color) {
    let [r, g, b, a] = [c.r, c.g, c.b, c.a].map(|v| f64::from(v) / 255.0);
    cr.set_source_rgba(r, g, b, a);
}

/// One half of a theme picture: a window over the taskbar, with the theme's
/// borders, corners, shadow, fonts, icon weight and taskbar height.
fn draw_desktop(cr: &gtk::cairo::Context, t: &ThemeTokens, pango: &gtk::pango::Context) {
    let (p, m) = (&t.palette, &t.metrics);
    let stroke = m.stroke_width;
    let (wr, br) = (f64::from(m.window_radius), f64::from(m.control_radius));
    // A filled shape with the theme's border just inside its edge.
    let sheet = |x: f64, y: f64, w: f64, h: f64, r: f64, fill: Color, edge: Color| {
        rounded(cr, x, y, w, h, r);
        paint(cr, fill);
        let _ = cr.fill();
        if stroke > 0.0 {
            let i = stroke / 2.0;
            rounded(cr, x + i, y + i, w - stroke, h - stroke, (r - i).max(0.0));
            paint(cr, edge);
            cr.set_line_width(stroke);
            let _ = cr.stroke();
        }
    };

    let (x, y, w, h) = (10.0, 12.0, HALF - 20.0, 76.0);
    let s = t.shadows.window;
    if !s.is_none() {
        // Stacked sheets, each a little larger, stand in for the blur.
        let steps = s.blur.max(1);
        let mut c = p.shadow;
        c.a = (f64::from(c.a) * t.shadows.strength / f64::from(steps)).clamp(0.0, 255.0) as u8;
        for k in 0..steps {
            let g = f64::from(s.spread) + f64::from(k) - f64::from(steps - 1) / 2.0;
            let (sx, sy) = (x + f64::from(s.x) - g, y + f64::from(s.y) - g);
            rounded(cr, sx, sy, w + 2.0 * g, h + 2.0 * g, (wr + g).max(0.0));
            paint(cr, c);
            let _ = cr.fill();
        }
    }
    sheet(x, y, w, h, wr, p.surface_raised, p.border);

    let text = |s: &str, family: &str, size: f64, bold: bool, x: f64, base: f64, right: bool| {
        let mut want = gtk::pango::FontDescription::new();
        want.set_family(family);
        // The first font of the list this computer has.
        let family = pango
            .load_font(&want)
            .and_then(|f| f.describe().family().map(|f| f.to_string()))
            .unwrap_or_default();
        let weight = if bold {
            gtk::cairo::FontWeight::Bold
        } else {
            gtk::cairo::FontWeight::Normal
        };
        cr.select_font_face(&family, gtk::cairo::FontSlant::Normal, weight);
        cr.set_font_size(size);
        let width = cr.text_extents(s).map_or(0.0, |e| e.x_advance());
        cr.move_to(if right { x - width } else { x }, base);
        let _ = cr.show_text(s);
    };
    let ty = &t.typography;
    paint(cr, p.text_primary);
    text(
        "Aa",
        &ty.display_stack(t.kind),
        21.0,
        false,
        x + 9.0,
        y + 25.0,
        false,
    );

    // Line icons, as heavy as the theme draws them.
    cr.set_line_width(m.icon_stroke);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    paint(cr, p.ink);
    let row = y + 34.0;
    folder(cr, x + 9.0, row);
    globe(cr, x + 31.0, row);
    sliders(cr, x + 53.0, row);

    let (by, bh, bw) = (y + 55.0, 13.0, 27.0);
    sheet(x + 9.0, by, bw, bh, br, p.accent, p.accent);
    sheet(x + 41.0, by, bw, bh, br, p.surface, p.control_border);
    paint(cr, p.accent_text);
    text(
        "On",
        &ty.ui_family,
        8.0,
        ty.emphasis_weight >= 600,
        x + 17.0,
        by + 9.5,
        false,
    );

    let bar = f64::from(m.panel_height).clamp(24.0, 64.0) * 0.45;
    let top = PICTURE.1 - bar;
    paint(cr, p.panel);
    cr.rectangle(0.0, top, HALF, bar);
    let _ = cr.fill();
    paint(cr, p.border);
    cr.rectangle(0.0, top, HALF, stroke);
    let _ = cr.fill();
    let b = bar - 7.0;
    sheet(5.0, top + 4.0, b, b, br * 0.7, p.accent, p.accent);
    let task = 9.0 + b;
    sheet(
        task,
        top + 4.0,
        b * 1.6,
        b,
        br * 0.7,
        p.surface_raised,
        p.control_border,
    );
    let line = f64::from(m.underline_height) * 0.7;
    paint(cr, p.accent);
    cr.rectangle(task + b * 0.4, top + 4.0 + b - line, b * 0.8, line);
    let _ = cr.fill();
    paint(cr, p.text_primary);
    text(
        "9:41",
        &ty.ui_family,
        8.0,
        false,
        HALF - 6.0,
        top + bar / 2.0 + 3.2,
        true,
    );
}

fn folder(cr: &gtk::cairo::Context, x: f64, y: f64) {
    cr.move_to(x + 0.5, y + 11.0);
    for (dx, dy) in [
        (0.5, 2.0),
        (4.5, 2.0),
        (6.0, 4.0),
        (12.5, 4.0),
        (12.5, 11.0),
    ] {
        cr.line_to(x + dx, y + dy);
    }
    cr.close_path();
    let _ = cr.stroke();
}

fn globe(cr: &gtk::cairo::Context, x: f64, y: f64) {
    let turn = std::f64::consts::TAU;
    cr.new_sub_path();
    cr.arc(x + 6.5, y + 6.5, 5.5, 0.0, turn);
    cr.move_to(x + 1.0, y + 6.5);
    cr.line_to(x + 12.0, y + 6.5);
    cr.move_to(x + 6.5, y + 1.0);
    cr.curve_to(x + 2.5, y + 4.0, x + 2.5, y + 9.0, x + 6.5, y + 12.0);
    cr.curve_to(x + 10.5, y + 9.0, x + 10.5, y + 4.0, x + 6.5, y + 1.0);
    let _ = cr.stroke();
}

fn sliders(cr: &gtk::cairo::Context, x: f64, y: f64) {
    for (dy, knob) in [(3.5, 8.5), (9.5, 4.5)] {
        cr.move_to(x + 0.5, y + dy);
        cr.line_to(x + knob - 2.0, y + dy);
        cr.move_to(x + knob + 2.0, y + dy);
        cr.line_to(x + 12.5, y + dy);
        cr.new_sub_path();
        cr.arc(x + knob, y + dy, 2.0, 0.0, std::f64::consts::TAU);
    }
    let _ = cr.stroke();
}

/// A grid of theme tiles, three to a row, fewer in a narrow window.
fn grid() -> gtk::FlowBox {
    let flow = gtk::FlowBox::new();
    flow.add_css_class("fs-themes");
    flow.set_selection_mode(gtk::SelectionMode::None);
    flow.set_homogeneous(true);
    flow.set_max_children_per_line(3);
    flow.set_min_children_per_line(1);
    flow.set_column_spacing(12);
    flow.set_row_spacing(12);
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

/// Picture on top, then the name and a line about it, with a button beside.
fn tile(
    picture: &impl IsA<gtk::Widget>,
    name: &str,
    about: &str,
    action: Option<&gtk::Button>,
) -> gtk::Box {
    let tile = gtk::Box::new(gtk::Orientation::Vertical, 8);
    tile.set_halign(gtk::Align::Center);
    tile.append(picture);
    let foot = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_hexpand(true);
    for (s, class) in [(name, "fs-tile-title"), (about, "fs-tile-sub")] {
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
    if let Some(b) = action {
        b.set_valign(gtk::Align::Center);
        foot.append(b);
    }
    tile.append(&foot);
    tile
}

fn installed_grid(app: &App) -> (gtk::FlowBox, Option<gtk::Button>) {
    let flow = grid();
    let (list, selected) = installed(&app.cfg().appearance);
    let mut focus = None;
    for (i, t) in list.into_iter().enumerate() {
        let active = i == selected;
        let b = gtk::Button::new();
        b.add_css_class("fs-theme-pick");
        b.set_child(Some(&picture(t.kind, &t.overrides)));
        b.update_property(&[gtk::accessible::Property::Label(&if active {
            format!("{}, in use", t.name)
        } else {
            format!("Use {}", t.name)
        })]);
        if active {
            b.add_css_class("fs-selected");
            focus = Some(b.clone());
        }
        let remove = t.own.clone().map(|path| {
            let r = widgets::action_button("Remove");
            r.update_property(&[gtk::accessible::Property::Label(&format!(
                "Remove {}",
                t.name
            ))]);
            let (a, name) = (app.clone(), t.name.clone());
            r.connect_clicked(move |_| remove_dialog(&a, &name, path.clone(), active));
            r
        });
        let about = if active { "In use" } else { "" };
        let about = match (&t.own, active) {
            (_, true) => about,
            (Some(_), false) => "Added by you",
            (None, false) => "Comes with Glaze",
        };
        flow.insert(&tile(&b, &t.name, about, remove.as_ref()), -1);
        let a = app.clone();
        b.connect_clicked(move |_| {
            if !active && pick(&a, t.kind, t.spec.as_deref(), &t.name).is_ok() {
                a.rebuild(Some("appearance.theme_file"));
            }
        });
    }
    skip_cells(&flow);
    (flow, focus)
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
fn fill_store(app: &App, flow: &gtk::FlowBox, themes: Vec<StoreTheme>) -> Option<gtk::Button> {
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
        let shot = picture(kind, &t.overrides);
        let cell = tile(&shot, &t.name, &format!("By {}", t.author), Some(&b));
        shot.set_tooltip_text(Some(&t.description));
        flow.insert(&cell, -1);
        let a = app.clone();
        b.connect_clicked(move |_| {
            let done = match &state {
                State::Installed(path) => {
                    let spec = path.file_stem().unwrap_or_default().to_string_lossy();
                    pick(&a, kind, Some(&spec), &t.name).map(|()| None)
                }
                State::New => {
                    theme_store::install(&t).map(|_| Some(format!("Installed “{}”", t.name)))
                }
                State::Update(_) => {
                    theme_store::install(&t).map(|_| Some(format!("Updated “{}”", t.name)))
                }
            };
            match done {
                Ok(note) => {
                    a.apply_style();
                    a.rebuild(Some("themes.store"));
                    if let Some(note) = note {
                        a.toast(&note, false);
                    }
                }
                Err(e) => a.toast_error(&e),
            }
        });
    }
    skip_cells(flow);
    first
}

fn store_card(app: &App) -> Card {
    let card = Card::new("Theme store", Some("Loading themes…"));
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
    let first = fill_store(app, &flow, cached);
    app.register(
        "themes.store",
        &card.frame,
        first.as_ref().unwrap_or(&retry),
    );

    let load = {
        let (a, flow) = (std::rc::Rc::downgrade(app), flow.downgrade());
        let (note, retry) = (card.note.downgrade(), retry.downgrade());
        move || {
            let (a, flow, note, retry) = (a.clone(), flow.clone(), note.clone(), retry.clone());
            let shown = shown.clone();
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
                            fill_store(&a, &flow, themes);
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
    let mine = Card::new("Installed", None);
    let (flow, focus) = installed_grid(app);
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
    page.add(&store_card(app).frame);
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
