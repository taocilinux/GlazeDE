//! Appearance: theme family, scheme, theme file, accent (with contrast
//! check), shape, paper texture, icons and fonts. The settings window itself
//! is the live preview: every change re-emits its CSS.

use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};

use glaze_common::config::{AppearanceConfig, GlazeConfig, IconStyle, SchemeMode};
use glaze_design::overrides::ThemeOverrides;
use glaze_design::{Color, ColorScheme, Palette, ThemeKind, ThemeRole, ThemeTokens};

use crate::catalog::Page;
use crate::store::{value_of, Change, Doc};
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;
use crate::{themeio, validate};

/// Original preset accents (name, hex).
pub const PRESETS: &[(&str, &str)] = &[
    ("Terracotta", "#d97757"),
    ("Taoci red", "#b5502c"),
    ("Ochre", "#c9a227"),
    ("Sage", "#6f8f72"),
    ("Teal", "#2f7f7a"),
    ("Slate", "#4f6d8f"),
    ("Plum", "#8a5a83"),
    ("Ink", "#3a3733"),
];

/// Scheme mode: `appearance.scheme_mode = "auto"` in config.toml (glaze-common
/// `SchemeMode`; the shell switches live at 07:00 / 19:00). A legacy
/// sidecar value from settings 0.2 counts too until it is migrated.
pub fn scheme_mode_auto(app: &App) -> bool {
    app.cfg().appearance.scheme_mode == SchemeMode::Auto
        || app
            .extra("appearance.scheme_mode")
            .and_then(|v| v.as_str().map(|s| s == "auto"))
            .unwrap_or(false)
}

fn theme_tile(
    app: &App,
    name: &str,
    kind: ThemeKind,
    theme: Option<ThemeOverrides>,
    selected: bool,
) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("fs-theme-option");
    if selected {
        button.add_css_class("fs-selected");
    }
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.set_halign(gtk::Align::Center);
    let swatch = gtk::DrawingArea::new();
    swatch.set_content_width(18);
    swatch.set_content_height(18);
    swatch.set_valign(gtk::Align::Center);
    let app_ref = std::rc::Rc::downgrade(app);
    swatch.set_draw_func(move |_, cr, w, h| {
        let Some(app) = app_ref.upgrade() else { return };
        let mut tokens = ThemeTokens::for_kind(kind, app.tokens().scheme);
        if let Some(theme) = &theme {
            theme.apply(&mut tokens);
        }
        source(
            cr,
            if kind == ThemeKind::Classic && theme.is_none() {
                tokens.palette.text_secondary
            } else {
                tokens.palette.accent
            },
        );
        let r = f64::from(w.min(h)) / 2.0 - 1.0;
        cr.arc(
            f64::from(w) / 2.0,
            f64::from(h) / 2.0,
            r,
            0.0,
            std::f64::consts::TAU,
        );
        let _ = cr.fill();
    });
    a_push(app, &swatch);
    content.append(&swatch);
    let label = gtk::Label::new(Some(name));
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(16);
    content.append(&label);
    button.set_child(Some(&content));
    button.set_tooltip_text(Some(name));
    let accessible = if selected {
        format!("{name}, selected theme")
    } else {
        name.to_owned()
    };
    button.update_property(&[gtk::accessible::Property::Label(&accessible)]);
    button
}

type PreviewColours = [Color; 7];

fn preview_colours(palette: Palette) -> PreviewColours {
    [
        palette.canvas,
        palette.surface_raised,
        palette.panel,
        palette.border.over(palette.surface_raised, 1.0),
        palette.text_primary,
        palette.accent,
        palette.accent_text,
    ]
}

fn source(cr: &gtk::cairo::Context, colour: Color) {
    cr.set_source_rgb(
        f64::from(colour.r) / 255.0,
        f64::from(colour.g) / 255.0,
        f64::from(colour.b) / 255.0,
    );
}

struct PreviewMotion {
    shown: PreviewColours,
    from: PreviewColours,
    target: PreviewColours,
    started_us: i64,
    duration_us: i64,
    running: bool,
}

fn desktop_preview(app: &App) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.add_css_class("fs-desktop-preview");
    area.set_overflow(gtk::Overflow::Hidden);
    area.set_margin_start(16);
    area.set_margin_end(16);
    area.set_margin_bottom(4);
    area.set_content_height(120);
    area.update_property(&[gtk::accessible::Property::Label("Desktop colour preview")]);
    let colours = preview_colours(app.tokens().palette);
    let initial = app
        .preview_from
        .take()
        .map(preview_colours)
        .unwrap_or(colours);
    let motion = std::rc::Rc::new(std::cell::RefCell::new(PreviewMotion {
        shown: initial,
        from: initial,
        target: initial,
        started_us: 0,
        duration_us: 0,
        running: false,
    }));
    let state = motion.clone();
    let app_ref = std::rc::Rc::downgrade(app);
    area.set_draw_func(move |_, cr, width, height| {
        let [canvas, surface, panel, border, ink, accent, accent_text] = state.borrow().shown;
        let radius = app_ref
            .upgrade()
            .map_or(0.0, |app| f64::from(app.tokens().metrics.window_radius));
        let (w, h) = (f64::from(width), f64::from(height));
        source(cr, canvas);
        let _ = cr.paint();

        let window_w = (w * 0.55).min(330.0);
        let left = (w - window_w) / 2.0;
        source(cr, border);
        rounded(cr, left, 8.0, window_w, 82.0, radius);
        let _ = cr.fill();
        source(cr, surface);
        rounded(
            cr,
            left + 1.0,
            9.0,
            window_w - 2.0,
            80.0,
            (radius - 1.0).max(0.0),
        );
        let _ = cr.fill();
        fill(cr, panel, left + 2.0, 20.0, window_w - 4.0, 14.0);
        source(cr, ink);
        cr.select_font_face(
            "sans-serif",
            gtk::cairo::FontSlant::Normal,
            gtk::cairo::FontWeight::Normal,
        );
        cr.set_font_size(9.0);
        cr.move_to(left + 13.0, 30.0);
        let _ = cr.show_text("Settings");
        let right = left + window_w - 14.0;
        cr.set_line_width(1.0);
        cr.move_to(right - 29.0, 27.0);
        cr.line_to(right - 23.0, 27.0);
        cr.rectangle(right - 17.0, 23.0, 6.0, 6.0);
        cr.move_to(right - 5.0, 23.0);
        cr.line_to(right + 1.0, 29.0);
        cr.move_to(right + 1.0, 23.0);
        cr.line_to(right - 5.0, 29.0);
        let _ = cr.stroke();
        cr.set_font_size(14.0);
        cr.move_to(left + 14.0, 52.0);
        let _ = cr.show_text("Appearance");
        source(cr, accent);
        rounded(cr, left + 14.0, 61.0, 47.0, 18.0, radius.min(3.0));
        let _ = cr.fill();
        source(cr, accent_text);
        cr.set_font_size(9.0);
        cr.move_to(left + 21.0, 73.0);
        let _ = cr.show_text("Accent");

        fill(cr, panel, 0.0, h - 22.0, w, 22.0);
        fill(cr, border, 0.0, h - 22.0, w, 1.0);
        source(cr, accent);
        rounded(cr, 6.0, h - 17.0, 27.0, 12.0, 3.0);
        let _ = cr.fill();
        fill(cr, ink, w - 28.0, h - 12.0, 18.0, 2.0);
    });
    if initial != colours {
        let motion = motion.clone();
        let app = std::rc::Rc::downgrade(app);
        area.connect_map(move |area| {
            if let Some(app) = app.upgrade() {
                update_preview(&app, area, &motion);
            }
        });
    }
    let preview = area.downgrade();
    app.on_change.borrow_mut().push(Box::new(move |app| {
        if let Some(area) = preview.upgrade() {
            update_preview(app, &area, &motion);
        }
    }));
    area
}

fn update_preview(
    app: &App,
    area: &gtk::DrawingArea,
    motion: &std::rc::Rc<std::cell::RefCell<PreviewMotion>>,
) {
    let target = preview_colours(app.tokens().palette);
    let mut state = motion.borrow_mut();
    let config = app.cfg();
    if crate::ui::reduced_motion(&config) || !area.is_mapped() {
        if state.shown != target {
            state.shown = target;
            area.queue_draw();
        }
        state.target = target;
        state.duration_us = 0;
        return;
    }
    if state.target == target {
        return;
    }
    state.target = target;
    state.from = state.shown;
    state.started_us = glib::monotonic_time();
    state.duration_us = (145_000.0 * crate::ui::duration_scale(&config)).max(1.0) as i64;
    if state.running {
        return;
    }
    state.running = true;
    let motion = motion.clone();
    area.add_tick_callback(move |area, clock| {
        let mut state = motion.borrow_mut();
        if state.duration_us == 0 {
            state.running = false;
            return glib::ControlFlow::Break;
        }
        let fraction = ((clock.frame_time() - state.started_us) as f64 / state.duration_us as f64)
            .clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - fraction).powi(3);
        state.shown = std::array::from_fn(|i| state.from[i].mix(state.target[i], eased as f32));
        area.queue_draw();
        if fraction >= 1.0 {
            state.running = false;
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

fn fill(cr: &gtk::cairo::Context, colour: Color, x: f64, y: f64, width: f64, height: f64) {
    source(cr, colour);
    cr.rectangle(x, y, width, height);
    let _ = cr.fill();
}

struct Preset {
    name: String,
    kind: ThemeKind,
    spec: Option<String>,
    overrides: Option<ThemeOverrides>,
}

fn preset_changes(kind: ThemeKind, spec: Option<&str>) -> Vec<Change> {
    let mut changes = vec![
        Change::Set(Doc::Main, "appearance.theme".into(), value_of(&kind)),
        match spec {
            Some(spec) => Change::Set(Doc::Main, "appearance.theme_file".into(), spec.into()),
            None => Change::Remove(Doc::Main, "appearance.theme_file".into()),
        },
    ];
    themeio::clear_colour_overrides(&mut changes);
    changes
}

fn theme_presets(appearance: &AppearanceConfig) -> (Vec<Preset>, usize) {
    use glaze_common::config_check::{theme_dirs, theme_source, BUNDLED_THEMES};
    let dirs = theme_dirs();
    let mut presets = vec![
        Preset {
            name: "Glaze Clay".into(),
            kind: ThemeKind::Clay,
            spec: None,
            overrides: None,
        },
        Preset {
            name: "Classic".into(),
            kind: ThemeKind::Classic,
            spec: None,
            overrides: None,
        },
        Preset {
            name: "Celadon".into(),
            kind: ThemeKind::Celadon,
            spec: None,
            overrides: None,
        },
    ];
    let mut selected = match appearance.theme {
        ThemeKind::Clay => 0,
        ThemeKind::Classic => 1,
        ThemeKind::Celadon => 2,
    };
    let current = appearance.theme_file.as_deref();
    let mut specs: Vec<_> = BUNDLED_THEMES
        .iter()
        .map(|(key, _)| key.to_string())
        .collect();
    for (stem, path) in themeio::installed() {
        if current != path.to_str() && !specs.contains(&stem) {
            specs.push(stem);
        }
    }
    if let Some(spec) = current {
        if !specs.iter().any(|key| key == spec) {
            specs.push(spec.to_owned());
        }
    }
    for spec in specs {
        let active = current == Some(spec.as_str());
        let Ok((_, source)) = theme_source(&spec, &dirs) else {
            continue;
        };
        if !active
            && (source == include_str!("../../../../../themes/clay.toml")
                || source == include_str!("../../../../../themes/classic.toml"))
        {
            continue;
        }
        let Ok(table) = source.parse::<toml::Table>() else {
            continue;
        };
        let (overrides, _) = ThemeOverrides::from_table(&table);
        let kind = overrides.base.unwrap_or(appearance.theme);
        let name = match spec.as_str() {
            "fern" => "Fern".into(),
            "tide" => "Tide".into(),
            "ember" => "Ember".into(),
            _ => overrides.name.clone().unwrap_or_else(|| spec.clone()),
        };
        if active {
            selected = presets.len();
        }
        presets.push(Preset {
            name,
            kind,
            spec: Some(spec),
            overrides: Some(overrides),
        });
    }
    (presets, selected)
}

fn theme_gallery(app: &App, presets: &mut [Preset], selected: usize, card: &Card) {
    let gallery = gtk::FlowBox::new();
    gallery.set_selection_mode(gtk::SelectionMode::None);
    gallery.set_homogeneous(true);
    gallery.set_max_children_per_line(5);
    gallery.set_column_spacing(8);
    gallery.set_row_spacing(8);
    gallery.set_margin_start(12);
    gallery.set_margin_end(12);
    gallery.set_margin_bottom(8);

    let mut focus = None;
    for (index, preset) in presets.iter_mut().enumerate() {
        let active = index == selected;
        let tile = theme_tile(
            app,
            &preset.name,
            preset.kind,
            preset.overrides.take(),
            active,
        );
        if active {
            focus = Some(tile.clone());
        } else {
            let a = app.clone();
            let name = preset.name.clone();
            let kind = preset.kind;
            let spec = preset.spec.clone();
            tile.connect_clicked(move |_| {
                let _ = select_theme(&a, preset_changes(kind, spec.as_deref()), &name);
            });
        }
        gallery.insert(&tile, -1);
    }
    card.add(&gallery);
    if let Some(button) = focus {
        app.register("appearance.theme", &gallery, &button);
    }

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let import = widgets::action_button("Import…");
    let save = widgets::action_button("Save as…");
    import.update_property(&[gtk::accessible::Property::Label("Import theme")]);
    save.update_property(&[gtk::accessible::Property::Label("Save as theme")]);
    let a = app.clone();
    import.connect_clicked(move |_| import_dialog(&a));
    let a = app.clone();
    save.connect_clicked(move |_| save_theme_dialog(&a));
    actions.append(&import);
    actions.append(&save);
    card.heading.append(&actions);
    app.register("appearance.theme_file", &actions, &save);
}

fn select_theme(app: &App, changes: Vec<Change>, name: &str) -> Result<(), String> {
    let previous = app.tokens().palette;
    app.apply(changes, name, false)?;
    app.preview_from.set(Some(previous));
    app.rebuild(Some("appearance.theme"));
    Ok(())
}

fn a_push(app: &App, d: &gtk::DrawingArea) {
    app.previews.borrow_mut().push(d.downgrade());
}

pub fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi / 2.0);
    cr.arc(x + r, y + h - r, r, pi / 2.0, pi);
    cr.arc(x + r, y + r, r, pi, 1.5 * pi);
    cr.close_path();
}

fn rgba(hex: &str) -> gdk::RGBA {
    gdk::RGBA::parse(hex).unwrap_or(gdk::RGBA::BLACK)
}

fn hex_of(c: &gdk::RGBA) -> String {
    rgb(c).to_hex()
}

fn rgb(c: &gdk::RGBA) -> Color {
    Color::rgb(
        (c.red() * 255.0).round() as u8,
        (c.green() * 255.0).round() as u8,
        (c.blue() * 255.0).round() as u8,
    )
}

fn colour_path(scheme: ColorScheme, role: ThemeRole) -> String {
    format!(
        "appearance.overrides.palette.{}.{}",
        scheme.slug(),
        role.key()
    )
}

fn theme_colour(app: &App, id: &'static str, role: ThemeRole, label: &'static str) -> widgets::Row {
    let shared_path = format!("appearance.overrides.palette.{}", role.key());
    let picker = gtk::ColorDialogButton::new(Some(
        gtk::ColorDialog::builder()
            .with_alpha(false)
            .title(label)
            .build(),
    ));
    picker.add_css_class("fs-colour-picker");
    picker.update_property(&[gtk::accessible::Property::Label(label)]);
    let shared = shared_path.clone();
    let reset = widgets::reset_button(app, false, move |a| {
        let scheme = a.tokens().scheme;
        let mut changes = vec![Change::Remove(Doc::Main, colour_path(scheme, role))];
        if let Some(value) = a.main_value(&shared) {
            let other = match scheme {
                ColorScheme::Light => ColorScheme::Dark,
                ColorScheme::Dark => ColorScheme::Light,
            };
            let path = colour_path(other, role);
            if a.main_value(&path).is_none() {
                changes.push(Change::Set(Doc::Main, path, value));
            }
            changes.push(Change::Remove(Doc::Main, shared.clone()));
        }
        let _ = a.apply(changes, label, false);
    });
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    controls.append(&picker);
    controls.append(&reset);
    let row = widgets::row(
        app,
        id,
        Some("Turn off OLED black to edit dark colours."),
        &controls,
    );
    let update_picker = {
        let picker = picker.clone();
        let note = row.sub.clone();
        let error = row.error.clone();
        move |a: &App| {
            let tokens = a.tokens();
            let oled = tokens.scheme == ColorScheme::Dark && a.cfg().appearance.amoled;
            let colour = tokens.palette.get(role).to_rgb();
            if rgb(&picker.rgba()) != colour {
                picker.set_rgba(&rgba(&colour.to_hex()));
                error.set_visible(false);
            }
            picker.set_sensitive(!oled);
            note.set_visible(oled);
            reset.set_visible(
                a.main_value(&colour_path(tokens.scheme, role)).is_some()
                    || a.main_value(&shared_path).is_some(),
            );
        }
    };
    update_picker(app);
    app.on_change.borrow_mut().push(Box::new(update_picker));
    app.register(id, &row.root, &picker);
    let a = app.clone();
    let error = row.error.clone();
    picker.connect_rgba_notify(move |picker| {
        let colour = rgb(&picker.rgba());
        let tokens = a.tokens();
        let current = tokens.palette.get(role).to_rgb();
        if a.building.get() || colour == current {
            return;
        }
        let readable = validate::readable_background(&tokens.palette, colour);
        error.set_visible(!readable);
        if !readable {
            error.set_text("Choose a colour with more contrast against the text.");
        }
        if !readable
            || a.set(
                Doc::Main,
                &colour_path(tokens.scheme, role),
                colour.to_hex().into(),
                label,
            )
            .is_err()
        {
            picker.set_rgba(&rgba(&current.to_hex()));
        }
    });
    row
}

/// Applies an accent hex and syncs the swatches, picker and entry.
type AccentCommit = std::rc::Rc<dyn Fn(&App, &str)>;

// Draw at thumbnail size. Never decode a desktop-sized wallpaper on this page.
fn scheme_tiles(group: &gtk::Box, buttons: &[gtk::ToggleButton], cfg: &GlazeConfig) {
    let src = crate::cli::active_theme_src(cfg);
    // Clay hills for the clay themes, pools of the accent for the others.
    let clay = cfg.appearance.theme != ThemeKind::Celadon;
    let mut preview_cfg = cfg.clone();
    let palettes = [ColorScheme::Light, ColorScheme::Dark].map(|scheme| {
        preview_cfg.appearance.scheme = scheme;
        glaze_common::config_check::resolve_tokens(&preview_cfg, src.as_deref())
            .0
            .palette
    });
    group.remove_css_class("fs-segmented");
    group.add_css_class("fs-schemes");
    group.set_spacing(8);
    for (i, button) in buttons.iter().enumerate() {
        let name = button.label().unwrap_or_default();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 5);
        let preview = gtk::DrawingArea::new();
        preview.add_css_class("fs-scheme-preview");
        preview.set_content_width(104);
        preview.set_content_height(64);
        preview.set_draw_func(move |_, cr, w, h| {
            cr.scale(w as f64 / 104., h as f64 / 64.);
            rounded(cr, 0., 0., 104., 64., 6.);
            cr.clip();
            for dark in [false, true] {
                if i != 2 && dark != (i == 1) {
                    continue;
                }
                let _ = cr.save();
                if i == 2 {
                    cr.rectangle(if dark { 52. } else { 0. }, 0., 52., 64.);
                    cr.clip();
                }
                let p = palettes[usize::from(dark)];
                let hills = if clay {
                    [0xc17a54, 0x98563d, 0x673f32]
                } else {
                    [0.45, 0.3, 0.18].map(|t| {
                        let c = p.canvas.mix(p.accent, t);
                        u32::from_be_bytes([0, c.r, c.g, c.b])
                    })
                };
                let rect = |x, y, w, h, r, c| {
                    source(cr, c);
                    rounded(cr, x, y, w, h, r);
                    let _ = cr.fill();
                };
                rect(0., 0., 104., 64., 0., p.canvas);
                rect(67., 7., 24., 24., 12., p.accent);
                for (j, colour) in hills.iter().enumerate() {
                    let y = 32. + j as f64 * 11.;
                    let k = if dark { 0.0019 } else { 0.0039 };
                    cr.set_source_rgb(
                        (colour >> 16) as f64 * k,
                        ((colour >> 8) & 255) as f64 * k,
                        (colour & 255) as f64 * k,
                    );
                    cr.move_to(0., y);
                    cr.curve_to(34., y + 7., 58., y - 10., 104., y - 2.);
                    cr.line_to(104., 64.);
                    cr.line_to(0., 64.);
                    let _ = cr.fill();
                }
                for (x, y, c) in [(12., 9., p.panel), (31., 21., p.surface_raised)] {
                    cr.set_source_rgba(0., 0., 0., 0.14);
                    rounded(cr, x - 1., y, 65., 37., 4.);
                    let _ = cr.fill();
                    rect(x, y, 63., 35., 3., c);
                }
                rect(31., 21., 15., 35., 2., p.panel);
                rect(52., 28., 28., 2., 1., p.border.over(p.surface_raised, 1.0));
                rect(52., 33., 23., 2., 1., p.border.over(p.surface_raised, 1.0));
                rect(52., 42., 14., 5., 1., p.accent);
                let _ = cr.restore();
            }
        });
        content.append(&preview);
        content.append(&gtk::Label::new(Some(&name)));
        button.update_property(&[gtk::accessible::Property::Label(&name)]);
        button.set_child(Some(&content));
    }
    group.reorder_child_after(&buttons[2], None::<&gtk::Widget>);
    buttons[2].set_tooltip_text(Some("Light at 07:00, dark at 19:00"));
}

fn section(page: &PageBuilder, title: &str) {
    let l = gtk::Label::new(Some(title));
    l.set_xalign(0.);
    l.add_css_class("fs-section");
    l.set_accessible_role(gtk::AccessibleRole::Heading);
    page.add(&l);
}

pub fn build(app: &App) -> gtk::Widget {
    let cfg = app.cfg();
    let ap = &cfg.appearance;
    let tokens = app.tokens();
    let page = PageBuilder::new(app, Page::Appearance);

    // Theme -------------------------------------------------------------------
    let theme = Card::new("Theme library", None);
    let schemes = Card::new("", None);
    let everyday = Card::new("", None);
    let advanced = widgets::Advanced::new(app, Page::Appearance);
    let accessibility = Card::new("", None);
    theme.add(&desktop_preview(app));
    let (mut presets, selected) = theme_presets(ap);
    theme_gallery(app, &mut presets, selected, &theme);
    {
        let auto = scheme_mode_auto(app);
        let sel = if auto {
            2
        } else if ap.scheme == ColorScheme::Dark {
            1
        } else {
            0
        };
        let r = widgets::styled_choice(
            app,
            "appearance.scheme",
            &["Light", "Dark", "Automatic"],
            sel,
            None,
            |a, i| {
                let mut ch = vec![Change::Remove(Doc::Extra, "appearance.scheme_mode".into())];
                match i {
                    0 | 1 => {
                        let scheme = if i == 0 {
                            ColorScheme::Light
                        } else {
                            ColorScheme::Dark
                        };
                        ch.push(Change::Set(
                            Doc::Main,
                            "appearance.scheme".into(),
                            value_of(&scheme),
                        ));
                        ch.push(Change::Remove(Doc::Main, "appearance.scheme_mode".into()));
                    }
                    _ => ch.push(Change::Set(
                        Doc::Main,
                        "appearance.scheme_mode".into(),
                        "auto".into(),
                    )),
                }
                let previous = a.tokens().palette;
                a.apply(
                    ch,
                    &format!("Colour scheme: {}", ["Light", "Dark", "Automatic"][i]),
                    false,
                )?;
                a.preview_from.set(Some(previous));
                a.rebuild(Some("appearance.scheme"));
                Ok(())
            },
            |group, buttons| scheme_tiles(group, buttons, &cfg),
        );
        schemes.add(&r.root);
    }
    page.add(&schemes.frame);
    section(&page, "Theme");
    advanced.add(&theme.frame);
    let labels: Vec<_> = presets.iter().map(|p| p.name.clone()).collect();
    let (preset, _) = widgets::dropdown(
        app,
        "appearance.theme",
        &labels,
        selected,
        None,
        false,
        move |a, i| {
            let preset = &presets[i];
            select_theme(
                a,
                preset_changes(preset.kind, preset.spec.as_deref()),
                &preset.name,
            )
        },
    );
    everyday.add(&preset.root);

    // Accent ------------------------------------------------------------------
    let colour = Card::new("Theme colours", Some(""));
    let note = colour.note.clone();
    let scheme_note = move |a: &App| {
        note.set_text(&format!(
            "Background and taskbar colours for {} mode.",
            a.tokens().scheme.label()
        ));
    };
    scheme_note(app);
    app.on_change.borrow_mut().push(Box::new(scheme_note));
    let custom_accent = Card::new("Custom accent", None);
    {
        let current = ap
            .accent
            .clone()
            .unwrap_or_else(|| tokens.palette.accent.to_rgb().to_hex());
        let sw_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let mut swatches = Vec::new();
        // The theme's own accent comes first when no preset has it, so the
        // colour in use is always in the row.
        let own = gtk::Button::new();
        own.add_css_class("fs-swatch");
        own.set_tooltip_text(Some("Theme colour"));
        own.update_property(&[gtk::accessible::Property::Label("Accent: theme colour")]);
        sw_row.append(&own);
        let own_css = gtk::CssProvider::new();
        #[allow(deprecated)]
        own.style_context()
            .add_provider(&own_css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 20);
        let weak_own = own.downgrade();
        let sync_own = move |a: &App| {
            let Some(own) = weak_own.upgrade() else {
                return;
            };
            let mut cfg = a.cfg();
            let picked = cfg.appearance.accent.take();
            cfg.appearance.scheme = a.tokens().scheme;
            let src = crate::cli::active_theme_src(&cfg);
            let hex = glaze_common::config_check::resolve_tokens(&cfg, src.as_deref())
                .0
                .palette
                .accent
                .to_rgb()
                .to_hex();
            own.set_visible(!PRESETS.iter().any(|(_, p)| p.eq_ignore_ascii_case(&hex)));
            own_css.load_from_string(&format!(
                "button {{ background-color: {hex}; background-image: none; }}"
            ));
            if picked.is_none_or(|p| p.eq_ignore_ascii_case(&hex)) {
                own.add_css_class("fs-selected");
            } else {
                own.remove_css_class("fs-selected");
            }
        };
        sync_own(app);
        app.on_change.borrow_mut().push(Box::new(sync_own));
        let a = app.clone();
        own.connect_clicked(move |_| {
            if a.cfg().appearance.accent.is_some() {
                let _ = a.remove(Doc::Main, "appearance.accent", "Accent: theme default");
                a.rebuild(Some("appearance.accent"));
            }
        });
        for (name, hex) in PRESETS {
            let b = gtk::Button::new();
            b.add_css_class("fs-swatch");
            if current.eq_ignore_ascii_case(hex) {
                b.add_css_class("fs-selected");
            }
            let css = gtk::CssProvider::new();
            css.load_from_string(&format!(
                "button {{ background-color: {hex}; background-image: none; }}"
            ));
            #[allow(deprecated)]
            b.style_context()
                .add_provider(&css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 20);
            b.set_tooltip_text(Some(name));
            b.update_property(&[gtk::accessible::Property::Label(&format!("Accent {name}"))]);
            sw_row.append(&b);
            swatches.push((b, hex.to_string()));
        }
        let picker = gtk::ColorDialogButton::new(Some(
            gtk::ColorDialog::builder()
                .with_alpha(false)
                .title("Accent colour")
                .build(),
        ));
        picker.add_css_class("fs-colour-picker");
        picker.set_rgba(&rgba(&current));
        picker.update_property(&[gtk::accessible::Property::Label("Custom accent colour")]);

        let hex_entry = gtk::Entry::new();
        hex_entry.set_text(&current);
        hex_entry.set_width_chars(8);
        hex_entry.set_max_width_chars(8);
        hex_entry.update_property(&[gtk::accessible::Property::Label("Accent colour hex value")]);
        let hex_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        hex_row.set_margin_start(16);
        hex_row.set_margin_end(16);
        hex_row.set_margin_bottom(8);
        let hex_label = gtk::Label::new(Some("Hex colour"));
        hex_label.set_xalign(0.0);
        hex_label.set_hexpand(true);
        hex_row.append(&hex_label);
        hex_row.append(&picker);
        hex_row.append(&hex_entry);
        let err = gtk::Label::new(None);
        err.add_css_class("fs-error");
        err.set_xalign(0.0);
        err.set_margin_start(16);
        err.set_margin_end(16);
        err.set_visible(false);
        let hex_controls = gtk::Box::new(gtk::Orientation::Vertical, 4);
        hex_controls.append(&hex_row);
        hex_controls.append(&err);
        custom_accent.add(&hex_controls);
        let reset = widgets::reset_button(app, ap.accent.is_some(), |a| {
            let _ = a.remove(Doc::Main, "appearance.accent", "Accent: theme default");
            a.rebuild(Some("appearance.accent"));
        });
        hex_row.append(&reset);
        let warn = gtk::Label::new(None);
        warn.add_css_class("fs-warn");
        warn.set_xalign(0.0);
        warn.set_wrap(true);

        let r = widgets::row(app, "appearance.accent", None, &sw_row);
        r.root.append(&warn);
        app.register("appearance.accent", &r.root, &swatches[0].0);
        let show_warn = {
            let warn = warn.clone();
            move |cfg: &GlazeConfig, hex: &str| {
                let w = validate::accent_warnings(cfg, hex);
                warn.set_text(&w.join("\n"));
                warn.set_visible(!w.is_empty());
            }
        };
        if let Some(accent) = ap.accent.as_deref() {
            show_warn(&cfg, accent);
        } else {
            warn.set_visible(false);
        }
        {
            let picker = picker.downgrade();
            let hex_entry = hex_entry.downgrade();
            let swatches: Vec<_> = swatches
                .iter()
                .map(|(button, hex)| (button.downgrade(), hex.clone()))
                .collect();
            let scheme = std::cell::Cell::new(tokens.scheme);
            app.on_change.borrow_mut().push(Box::new(move |app| {
                let tokens = app.tokens();
                if scheme.replace(tokens.scheme) == tokens.scheme
                    || app.cfg().appearance.accent.is_some()
                {
                    return;
                }
                let hex = tokens.palette.accent.to_rgb().to_hex();
                let building = app.building.replace(true);
                if let Some(picker) = picker.upgrade() {
                    picker.set_rgba(&rgba(&hex));
                }
                if let Some(entry) = hex_entry.upgrade() {
                    let focused = gtk::prelude::GtkWindowExt::focus(&app.window)
                        .is_some_and(|widget| widget == entry || widget.is_ancestor(&entry));
                    if !focused {
                        entry.set_text(&hex);
                    }
                }
                for (button, value) in &swatches {
                    if let Some(button) = button.upgrade() {
                        if value.eq_ignore_ascii_case(&hex) {
                            button.add_css_class("fs-selected");
                        } else {
                            button.remove_css_class("fs-selected");
                        }
                    }
                }
                app.building.set(building);
            }));
        }
        let commit: AccentCommit = {
            let swatches: Vec<_> = swatches
                .iter()
                .map(|(button, hex)| (button.downgrade(), hex.clone()))
                .collect();
            let picker = picker.downgrade();
            let hex_entry = hex_entry.downgrade();
            let reset = reset.clone();
            let err = err.clone();
            std::rc::Rc::new(move |a: &App, input: &str| {
                let (Some(picker), Some(hex_entry)) = (picker.upgrade(), hex_entry.upgrade())
                else {
                    return;
                };
                match validate::accent_hex(input) {
                    Ok(hex) => {
                        if a.set(
                            Doc::Main,
                            "appearance.accent",
                            hex.clone().into(),
                            &format!("Accent {hex}"),
                        )
                        .is_ok()
                        {
                            err.set_visible(false);
                            a.building.set(true);
                            picker.set_rgba(&rgba(&hex));
                            hex_entry.set_text(&hex);
                            a.building.set(false);
                            hex_entry.remove_css_class("error");
                            for (b, h) in &swatches {
                                if let Some(b) = b.upgrade() {
                                    if h.eq_ignore_ascii_case(&hex) {
                                        b.add_css_class("fs-selected");
                                    } else {
                                        b.remove_css_class("fs-selected");
                                    }
                                }
                            }
                            reset.set_visible(true);
                            show_warn(&a.cfg(), &hex);
                        }
                    }
                    Err(e) => {
                        hex_entry.add_css_class("error");
                        err.set_text(&e);
                        err.set_visible(true);
                    }
                }
            })
        };
        for (b, hex) in &swatches {
            let (a, c, h) = (app.clone(), commit.clone(), hex.clone());
            b.connect_clicked(move |_| c(&a, &h));
        }
        {
            let (a, c) = (app.clone(), commit.clone());
            picker.connect_rgba_notify(move |p| {
                if !a.building.get() {
                    c(&a, &hex_of(&p.rgba()));
                }
            });
        }
        {
            let (a, c) = (app.clone(), commit.clone());
            hex_entry.connect_activate(move |e| c(&a, &e.text()));
            let err2 = err.clone();
            hex_entry.connect_changed(move |e| match validate::accent_hex(&e.text()) {
                Ok(_) => {
                    e.remove_css_class("error");
                    err2.set_visible(false);
                }
                Err(m) => {
                    e.add_css_class("error");
                    err2.set_text(&m);
                    err2.set_visible(true);
                }
            });
        }
        everyday.add(&r.root);
    }
    colour.add(
        &theme_colour(
            app,
            "theme.background",
            ThemeRole::Canvas,
            "Background colour",
        )
        .root,
    );
    colour.add(&theme_colour(app, "theme.taskbar", ThemeRole::Panel, "Taskbar colour").root);
    advanced.add(&colour.frame);
    advanced.add(&custom_accent.frame);

    let left = app
        .extra("appearance.controls_left")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let (position, side) = widgets::dropdown(
        app,
        "appearance.controls_left",
        &["Right".into(), "Left".into()],
        usize::from(left),
        None,
        false,
        |a, i| {
            a.set(
                Doc::Extra,
                "appearance.controls_left",
                (i == 1).into(),
                "Settings window controls",
            )
        },
    );
    side.set_tooltip_text(Some("Position of the buttons in Glaze Settings"));
    accessibility.add(&position.root);

    // Shape ---------------------------------------------------------------------
    let shape = Card::new("Shape", None);
    {
        let v = ap.radius.unwrap_or(tokens.metrics.control_radius) as f64;
        let (r, radius) = widgets::slider(
            app,
            "appearance.radius",
            0.0,
            16.0,
            1.0,
            v,
            None,
            |v| format!("{v:.0} px"),
            |a, v| {
                a.set(
                    Doc::Main,
                    "appearance.radius",
                    toml::Value::Integer(v as i64),
                    "Corner radius",
                )
            },
        );
        shape.add(&r.root);
        let rounded = gtk::Switch::new();
        rounded.set_active(v > 0.);
        let quick = widgets::row(app, "appearance.rounded", None, &rounded);
        accessibility.add(&quick.root);
        // Share the underlying slider so undo and the custom radius stay in sync.
        let last = std::rc::Rc::new(std::cell::Cell::new(if v > 0. { v } else { 5. }));
        let weak = rounded.downgrade();
        let remembered = last.clone();
        radius.connect_value_changed(move |slider| {
            if slider.value() > 0. {
                remembered.set(slider.value());
            }
            if let Some(sw) = weak.upgrade() {
                sw.set_active(slider.value() > 0.);
            }
        });
        let weak = radius.downgrade();
        rounded.connect_active_notify(move |sw| {
            if let Some(slider) = weak.upgrade() {
                if sw.is_active() != (slider.value() > 0.) {
                    slider.set_value(if sw.is_active() { last.get() } else { 0. });
                }
            }
        });
        let v = ap.stroke_weight.unwrap_or(tokens.metrics.stroke_width);
        let (r, _) = widgets::slider(
            app,
            "appearance.stroke_weight",
            0.0,
            3.0,
            0.25,
            v,
            None,
            |v| format!("{v:.2} px"),
            |a, v| {
                a.set(
                    Doc::Main,
                    "appearance.stroke_weight",
                    toml::Value::Float(v),
                    "Stroke weight",
                )
            },
        );
        shape.add(&r.root);
        let v = ap.shadow_strength.unwrap_or(1.0);
        let (r, s) = widgets::slider(
            app,
            "appearance.shadow_strength",
            0.0,
            2.0,
            0.1,
            v,
            Some("0 is no shadow, 1 the theme default."),
            |v| {
                if v < 0.05 {
                    "None".into()
                } else {
                    format!("{v:.1}×")
                }
            },
            |a, v| {
                a.set(
                    Doc::Main,
                    "appearance.shadow_strength",
                    toml::Value::Float(v),
                    "Shadow strength",
                )
            },
        );
        s.add_mark(1.0, gtk::PositionType::Bottom, None);
        shape.add(&r.root);
    }
    advanced.add(&shape.frame);

    // Paper ---------------------------------------------------------------------
    let paper = Card::new("Paper", None);
    {
        let sets = ["none", "grain", "fibre", "laid"];
        let labels = ["None", "Grain", "Fibre", "Laid"];
        let sel = sets.iter().position(|s| *s == ap.texture).unwrap_or(1);
        let r = widgets::choice(
            app,
            "appearance.texture",
            &labels,
            sel,
            None,
            move |a, i| {
                a.set(
                    Doc::Main,
                    "appearance.texture",
                    sets[i].into(),
                    &format!("Paper texture: {}", labels[i]),
                )
            },
        );
        paper.add(&r.root);
        let (r, _) = widgets::slider(
            app,
            "appearance.texture_intensity",
            0.0,
            1.0,
            0.05,
            ap.texture_intensity,
            None,
            |v| format!("{:.0} %", v * 100.0),
            |a, v| {
                a.set(
                    Doc::Main,
                    "appearance.texture_intensity",
                    toml::Value::Float(v),
                    "Texture intensity",
                )
            },
        );
        paper.add(&r.root);
    }
    advanced.add(&paper.frame);

    // Icons ---------------------------------------------------------------------
    let styles = [IconStyle::Paper, IconStyle::Ink, IconStyle::System];
    let (style, _) = widgets::dropdown(
        app,
        "appearance.icon_style",
        &["Paper".into(), "Glaze ink".into(), "System theme".into()],
        styles.iter().position(|v| *v == ap.icon_style).unwrap_or(0),
        None,
        false,
        move |a, i| {
            a.set(
                Doc::Main,
                "appearance.icon_style",
                value_of(&styles[i]),
                "Icon style",
            )
        },
    );
    everyday.add(&style.root);
    page.add(&everyday.frame);
    section(&page, "Windows");
    // Fonts ---------------------------------------------------------------------
    let fonts = Card::new("Fonts", None);
    {
        let mut families: Vec<String> = app
            .window
            .pango_context()
            .list_families()
            .iter()
            .map(|f| f.name().to_string())
            .filter(|n| {
                !n.starts_with("Noto Sans ") || n == "Noto Sans Mono" || n == "Noto Sans Display"
            })
            .filter(|n| !n.starts_with("Noto Serif ") || n == "Noto Serif Display")
            .collect();
        families.sort();
        families.dedup();
        for (id, key, display) in [
            ("fonts.ui", "ui_family", false),
            ("fonts.display", "display_family", true),
        ] {
            let path = format!("appearance.overrides.typography.{key}");
            let current = app
                .main_value(&path)
                .and_then(|v| v.as_str().map(validate::first_family));
            let theme_first = validate::first_family(if display {
                &tokens.typography.display_family
            } else {
                &tokens.typography.ui_family
            });
            let mut labels = vec![format!("Theme default ({theme_first})")];
            labels.extend(families.iter().cloned());
            let sel = current
                .as_ref()
                .and_then(|c| families.iter().position(|f| f == c))
                .map(|i| i + 1)
                .unwrap_or(0);
            let fam = families.clone();
            let kind = ap.theme;
            let (r, _) = widgets::dropdown(
                app,
                id,
                &labels,
                sel,
                Some(if display {
                    "Headings, the clock and the Start button."
                } else {
                    "Labels, menus and buttons."
                }),
                true,
                move |a, i| {
                    let path = format!("appearance.overrides.typography.{key}");
                    if i == 0 {
                        a.remove(Doc::Main, &path, "Font: theme default")
                    } else {
                        let f = validate::font_family(&fam[i - 1])?;
                        a.set(
                            Doc::Main,
                            &path,
                            validate::family_list(&f, kind, display).into(),
                            &format!("Font: {f}"),
                        )
                    }
                },
            );
            fonts.add(&r.root);
        }
        let (r, _) = widgets::slider(
            app,
            "fonts.size",
            0.8,
            1.6,
            0.05,
            ap.font_scale,
            None,
            |v| format!("{:.0} %", v * 100.0),
            |a, v| {
                a.set(
                    Doc::Main,
                    "appearance.font_scale",
                    toml::Value::Float(v),
                    "Text size",
                )
            },
        );
        fonts.add(&r.root);
        let (r, _) = widgets::slider(
            app,
            "appearance.scale",
            1.0,
            2.0,
            0.25,
            ap.scale,
            Some("Extra scaling for Glaze surfaces on top of the display scale."),
            |v| format!("{v:.2}×"),
            |a, v| {
                a.set(
                    Doc::Main,
                    "appearance.scale",
                    toml::Value::Float(v),
                    "Interface scale",
                )
            },
        );
        fonts.add(&r.root);
    }
    advanced.add(&fonts.frame);
    accessibility.add(
        &widgets::switch(
            app,
            "appearance.reduced_effects",
            Doc::Main,
            "appearance.reduced_effects",
            ap.reduced_effects,
            None,
        )
        .root,
    );
    page.add(&accessibility.frame);

    let display = Card::new("Dark mode", None);
    display.add(
        &widgets::switch(
            app,
            "appearance.amoled",
            Doc::Main,
            "appearance.amoled",
            ap.amoled,
            Some("Use pure black backgrounds when dark mode is active."),
        )
        .root,
    );
    advanced.add(&display.frame);
    page.add(&advanced.root);
    page.finish()
}

// ---- theme import / export --------------------------------------------------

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
                a.rebuild(Some("appearance.theme"));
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
    fn preset_order_and_reopening_match_the_saved_spec() {
        for (index, spec) in [None, None, None, Some("fern"), Some("tide"), Some("ember")]
            .into_iter()
            .enumerate()
        {
            let mut cfg = GlazeConfig::default();
            cfg.appearance.theme = *ThemeKind::ALL.get(index).unwrap_or(&ThemeKind::Clay);
            cfg.appearance.theme_file = spec.map(String::from);
            let (presets, selected) = theme_presets(&cfg.appearance);
            assert_eq!(selected, index);
            assert_eq!(
                presets[index].name,
                ["Glaze Clay", "Classic", "Celadon", "Fern", "Tide", "Ember"][index]
            );
            assert_eq!(presets[index].spec.as_deref(), spec);
        }
    }
}
