//! Appearance: light or dark, accent, and a few basics. Themes set the rest
//! (see `themes.rs`). The settings window itself is the live preview: every
//! change re-emits its CSS.

use gtk4 as gtk;
use gtk4::gdk;
use gtk4::prelude::*;

use glaze_common::config::{IconStyle, SchemeMode};
use glaze_design::{Color, ColorScheme, ThemeTokens};

use crate::catalog::Page;
use crate::store::{value_of, Change, Doc};
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;
use crate::validate;

use super::preview::Wall;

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

/// The theme in use with the user's own changes, light and dark.
fn current_look(app: &App) -> std::rc::Rc<[ThemeTokens; 2]> {
    let mut cfg = app.cfg();
    let src = crate::cli::active_theme_src(&cfg);
    std::rc::Rc::new(ColorScheme::ALL.map(|scheme| {
        cfg.appearance.scheme = scheme;
        glaze_common::config_check::resolve_tokens(&cfg, src.as_deref()).0
    }))
}

fn scheme_tiles(app: &App, group: &gtk::Box, buttons: &[gtk::ToggleButton]) {
    let look = std::rc::Rc::new(std::cell::RefCell::new(current_look(app)));
    let wall = Wall::current(app);
    group.remove_css_class("fs-segmented");
    group.add_css_class("fs-schemes");
    group.set_spacing(8);
    for (i, button) in buttons.iter().enumerate() {
        let name = button.label().unwrap_or_default();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 5);
        let look = look.clone();
        let preview = wall.picture(104, 64, move || (look.borrow().clone(), i));
        preview.add_css_class("fs-scheme-preview");
        content.append(&preview);
        content.append(&gtk::Label::new(Some(&name)));
        button.update_property(&[gtk::accessible::Property::Label(&name)]);
        button.set_child(Some(&content));
    }
    group.reorder_child_after(&buttons[2], None::<&gtk::Widget>);
    buttons[2].set_tooltip_text(Some("Light at 07:00, dark at 19:00"));
    // An accent or corner change shows in the pictures too.
    let wall = std::rc::Rc::downgrade(&wall);
    app.on_change.borrow_mut().push(Box::new(move |app| {
        if let Some(wall) = wall.upgrade() {
            look.replace(current_look(app));
            wall.redraw();
        }
    }));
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
            |group, buttons| scheme_tiles(app, group, buttons),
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

pub fn dot_css(hex: &str) -> String {
    format!("button {{ background-color: {hex}; background-image: none; }}")
}
