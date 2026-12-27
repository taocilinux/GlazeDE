//! Appearance: light or dark, accent, and a few basics. Themes set the rest
//! (see `themes.rs`). The settings window itself is the live preview: every
//! change re-emits its CSS.

use gtk4 as gtk;
use gtk4::gdk;
use gtk4::prelude::*;

use glaze_common::config::{GlazeConfig, IconStyle, SchemeMode};
use glaze_design::{Color, ColorScheme, Palette, ThemeKind};

use crate::catalog::Page;
use crate::store::{value_of, Change, Doc};
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;
use crate::validate;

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

fn source(cr: &gtk::cairo::Context, colour: Color) {
    cr.set_source_rgb(
        f64::from(colour.r) / 255.0,
        f64::from(colour.g) / 255.0,
        f64::from(colour.b) / 255.0,
    );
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

/// A small desktop in the theme's colours: light (0), dark (1) or half of
/// each (2).
fn draw_scene(
    cr: &gtk::cairo::Context,
    w: i32,
    h: i32,
    palettes: [Palette; 2],
    which: usize,
    clay: bool,
) {
    cr.scale(w as f64 / 104., h as f64 / 64.);
    rounded(cr, 0., 0., 104., 64., 6.);
    cr.clip();
    for dark in [false, true] {
        if which != 2 && dark != (which == 1) {
            continue;
        }
        let _ = cr.save();
        if which == 2 {
            cr.rectangle(if dark { 52. } else { 0. }, 0., 52., 64.);
            cr.clip();
        }
        let p = palettes[usize::from(dark)];
        let rect = |x, y, w, h, r, c| {
            source(cr, c);
            rounded(cr, x, y, w, h, r);
            let _ = cr.fill();
        };
        rect(0., 0., 104., 64., 0., p.canvas);
        rect(67., 7., 24., 24., 12., p.accent);
        hills(cr, &p, dark, clay);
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
}

/// Rolling hills in the accent, on a 104 by 64 canvas.
pub fn hills(cr: &gtk::cairo::Context, p: &Palette, dark: bool, clay: bool) {
    let hills = if clay {
        [0xc17a54, 0x98563d, 0x673f32]
    } else {
        [0.45, 0.3, 0.18].map(|t| {
            let c = p.canvas.mix(p.accent, t);
            u32::from_be_bytes([0, c.r, c.g, c.b])
        })
    };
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
}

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
            draw_scene(cr, w, h, palettes, i, clay);
        });
        content.append(&preview);
        content.append(&gtk::Label::new(Some(&name)));
        button.update_property(&[gtk::accessible::Property::Label(&name)]);
        button.set_child(Some(&content));
    }
    group.reorder_child_after(&buttons[2], None::<&gtk::Widget>);
    buttons[2].set_tooltip_text(Some("Light at 07:00, dark at 19:00"));
}

pub fn build(app: &App) -> gtk::Widget {
    let cfg = app.cfg();
    let ap = &cfg.appearance;
    let page = PageBuilder::new(app, Page::Appearance);

    let look = Card::new("", None);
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
                a.apply(
                    ch,
                    &format!("Colour scheme: {}", ["Light", "Dark", "Automatic"][i]),
                    false,
                )?;
                a.rebuild(Some("appearance.scheme"));
                Ok(())
            },
            |group, buttons| scheme_tiles(group, buttons, &cfg),
        );
        look.add(&r.root);
    }
    look.add(&accent_row(app));
    page.add(&look.frame);

    let theme = Card::new("", None);
    {
        let choose = widgets::action_button("Choose…");
        choose.update_property(&[gtk::accessible::Property::Label("Choose a theme")]);
        let a = app.clone();
        choose.connect_clicked(move |_| a.show_page(Page::Themes));
        let control = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let name = gtk::Label::new(Some(&super::themes::current_name(ap)));
        name.add_css_class("fs-value");
        control.append(&name);
        control.append(&choose);
        let r = widgets::row(app, "appearance.theme", None, &control);
        app.register("appearance.theme", &r.root, &choose);
        theme.add(&r.root);
    }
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
    theme.add(&style.root);
    let (size, _) = widgets::slider(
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
    theme.add(&size.root);
    page.add(&theme.frame);

    let windows = Card::new("Windows", None);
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
    windows.add(&position.root);
    let rounded = gtk::Switch::new();
    rounded.set_active(app.tokens().metrics.control_radius > 0);
    windows.add(&widgets::row(app, "appearance.rounded", None, &rounded).root);
    let a = app.clone();
    rounded.connect_active_notify(move |sw| {
        if a.building.get() {
            return;
        }
        let _ = if sw.is_active() {
            let back = a.remove(Doc::Main, "appearance.radius", "Rounded corners");
            // A square theme has no rounding of its own to go back to.
            if back.is_ok() && a.tokens().metrics.control_radius == 0 {
                a.set(Doc::Main, "appearance.radius", 5.into(), "Rounded corners")
            } else {
                back
            }
        } else {
            a.set(Doc::Main, "appearance.radius", 0.into(), "Rounded corners")
        };
    });
    page.add(&windows.frame);

    let comfort = Card::new("", None);
    comfort.add(
        &widgets::switch(
            app,
            "appearance.amoled",
            Doc::Main,
            "appearance.amoled",
            ap.amoled,
            Some("Pure black backgrounds in dark mode."),
        )
        .root,
    );
    comfort.add(
        &widgets::switch(
            app,
            "appearance.reduced_effects",
            Doc::Main,
            "appearance.reduced_effects",
            ap.reduced_effects,
            Some("No shadows and no paper texture."),
        )
        .root,
    );
    page.add(&comfort.frame);
    page.finish()
}

/// The accent in use without the user's own pick.
fn theme_accent(app: &App) -> String {
    let mut cfg = app.cfg();
    cfg.appearance.accent = None;
    cfg.appearance.scheme = app.tokens().scheme;
    let src = crate::cli::active_theme_src(&cfg);
    glaze_common::config_check::resolve_tokens(&cfg, src.as_deref())
        .0
        .palette
        .accent
        .to_rgb()
        .to_hex()
}

/// Colour dots: the theme's own accent, the presets, then any colour.
fn accent_row(app: &App) -> gtk::Box {
    let dots = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let own = gtk::Button::new();
    own.set_tooltip_text(Some("Theme colour"));
    own.update_property(&[gtk::accessible::Property::Label("Accent: theme colour")]);
    let mut buttons = vec![(own.clone(), None)];
    for (name, hex) in PRESETS {
        let b = gtk::Button::new();
        b.set_tooltip_text(Some(name));
        b.update_property(&[gtk::accessible::Property::Label(&format!("Accent {name}"))]);
        buttons.push((b, Some(*hex)));
    }
    let own_css = gtk::CssProvider::new();
    for (b, hex) in &buttons {
        b.add_css_class("fs-swatch");
        let css = match hex {
            None => own_css.clone(),
            Some(hex) => {
                let css = gtk::CssProvider::new();
                css.load_from_string(&dot_css(hex));
                css
            }
        };
        #[allow(deprecated)]
        b.style_context()
            .add_provider(&css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 20);
        let a = app.clone();
        let hex = *hex;
        b.connect_clicked(move |_| {
            let _ = match hex {
                Some(hex) => a.set(Doc::Main, "appearance.accent", hex.into(), "Accent colour"),
                None => a.remove(Doc::Main, "appearance.accent", "Accent colour"),
            };
        });
        dots.append(b);
    }
    let picker = gtk::Button::new();
    picker.add_css_class("fs-swatch");
    picker.set_tooltip_text(Some("Another colour"));
    picker.update_property(&[gtk::accessible::Property::Label("Accent: another colour")]);
    let picker_css = gtk::CssProvider::new();
    #[allow(deprecated)]
    picker
        .style_context()
        .add_provider(&picker_css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 20);
    dots.append(&picker);

    let warn = gtk::Label::new(None);
    warn.add_css_class("fs-warn");
    warn.set_xalign(0.0);
    warn.set_wrap(true);
    let r = widgets::row(app, "appearance.accent", None, &dots);
    r.root.append(&warn);
    app.register("appearance.accent", &r.root, &own);

    let sync = {
        let (warn, picker) = (warn.downgrade(), picker.downgrade());
        let buttons: Vec<_> = buttons
            .iter()
            .map(|(b, hex)| (b.downgrade(), *hex))
            .collect();
        move |a: &App| {
            let (Some(warn), Some(picker)) = (warn.upgrade(), picker.upgrade()) else {
                return;
            };
            let theme = theme_accent(a);
            own_css.load_from_string(&dot_css(&theme));
            let picked = a.cfg().appearance.accent;
            let preset = |hex: &str| PRESETS.iter().any(|(_, p)| p.eq_ignore_ascii_case(hex));
            for (b, hex) in &buttons {
                let Some(b) = b.upgrade() else { continue };
                let on = match (hex, &picked) {
                    (None, None) => true,
                    (Some(hex), Some(p)) => p.eq_ignore_ascii_case(hex),
                    _ => false,
                };
                if on {
                    b.add_css_class("fs-selected");
                } else {
                    b.remove_css_class("fs-selected");
                }
            }
            match picked.as_deref().filter(|p| !preset(p)) {
                Some(hex) => {
                    picker_css.load_from_string(&dot_css(hex));
                    picker.add_css_class("fs-selected");
                }
                None => {
                    picker_css.load_from_string(COLOUR_WHEEL);
                    picker.remove_css_class("fs-selected");
                }
            }
            let issues = picked
                .map(|p| validate::accent_warnings(&a.cfg(), &p))
                .unwrap_or_default();
            warn.set_text(&issues.join("\n"));
            warn.set_visible(!issues.is_empty());
        }
    };
    sync(app);
    app.on_change.borrow_mut().push(Box::new(sync));
    let a = app.clone();
    picker.connect_clicked(move |_| {
        let dialog = gtk::ColorDialog::builder()
            .with_alpha(false)
            .title("Accent colour")
            .build();
        let now = rgba(&a.tokens().palette.accent.to_rgb().to_hex());
        let a2 = a.clone();
        dialog.choose_rgba(
            Some(&a.window),
            Some(&now),
            gtk::gio::Cancellable::NONE,
            move |res| {
                if let Ok(c) = res {
                    let hex = hex_of(&c);
                    let _ = a2.set(Doc::Main, "appearance.accent", hex.into(), "Accent colour");
                }
            },
        );
    });
    r.root
}

/// The dot that opens the colour dialog, like the wheel it leads to.
const COLOUR_WHEEL: &str = "button { background-image: conic-gradient(#d95757, #d9a557, #8fbf5a, #57bfae, #5784d9, #a45fd0, #d95757); }";

fn dot_css(hex: &str) -> String {
    format!("button {{ background-color: {hex}; background-image: none; }}")
}
