//! About: distro logo (Taoci only on Taoci), system and Glaze versions, hardware summary,
//! licences and the configuration files (with "reset all").

use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::{gdk, glib};

use glaze_common::brand::{Brand, Logo};
use glaze_design::ColorScheme;

use crate::catalog::{Page, STATIC};
use crate::store::{Change, Doc};
use crate::sysinfo;
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;

fn set_symbol(pic: &gtk::Picture, dark: bool) {
    let svg = if dark {
        crate::assets::GLAZE_SYMBOL_ON_DARK
    } else {
        crate::assets::GLAZE_SYMBOL
    };
    let sized = svg.replacen(
        "width=\"24\" height=\"24\"",
        "width=\"192\" height=\"192\"",
        1,
    );
    if let Ok(t) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(sized.into_bytes())) {
        pic.set_paintable(Some(&t));
    }
}

/// Logo size for an aspect ratio: 104 px high, or 380 px wide for lockups.
fn logo_size(ratio: f64) -> (i32, i32) {
    let ratio = if ratio > 0.0 { ratio } else { 1.0 };
    let height = (380.0 / ratio).min(104.0);
    ((height * ratio).round() as i32, height.round() as i32)
}

/// Save a `[branding]` key, then rebuild the page so the hero follows.
fn set_branding(a: &App, key: &str, value: &str, label: &str) -> Result<(), String> {
    let v = match value.trim() {
        "" => "auto",
        v => v,
    };
    a.apply(
        vec![Change::Set(Doc::Main, key.into(), v.into())],
        label,
        false,
    )?;
    let a2 = a.clone();
    glib::idle_add_local_once(move || a2.rebuild(None));
    Ok(())
}

pub fn build(app: &App) -> gtk::Widget {
    let page = PageBuilder::new(app, Page::About);

    // Logo ---------------------------------------------------------------------
    // The system's own logo; the Glaze symbol only when none can be found.
    let cfg = app.cfg();
    let brand = Brand::detect(&cfg.branding);
    let dark = app.tokens().scheme == ColorScheme::Dark;
    let hero = gtk::Box::new(gtk::Orientation::Vertical, 10);
    hero.add_css_class("fs-card");
    let pic = gtk::Picture::new();
    let mut show_name = true;
    match &brand.logo {
        Logo::Taoci => {
            let svg = if dark {
                crate::assets::TAOCI_LOCKUP_FULL_ON_DARK
            } else {
                crate::assets::TAOCI_LOCKUP_FULL
            };
            let sized = svg.replacen(
                "width=\"1016\" height=\"256\"",
                "width=\"762\" height=\"192\"",
                1,
            );
            if let Ok(t) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(sized.into_bytes())) {
                pic.set_paintable(Some(&t));
            }
            show_name = false;
        }
        Logo::Glaze => set_symbol(&pic, dark),
        Logo::File(p) => match gdk::Texture::from_filename(p) {
            Ok(t) => pic.set_paintable(Some(&t)),
            Err(_) => set_symbol(&pic, dark),
        },
        // The distro's own artwork; a lockup already carries the name.
        Logo::Distro(a) => match a.pick(dark).and_then(|i| {
            gdk::Texture::from_filename(&i.path)
                .ok()
                .map(|t| (t, i.has_name))
        }) {
            Some((t, has_name)) => {
                pic.set_paintable(Some(&t));
                show_name = !has_name;
            }
            None => set_symbol(&pic, dark),
        },
    }
    // Picture grows with the width it gets, which made square marks fill a
    // tall window. An overlay takes its size from `slot` alone.
    let (w, h) = logo_size(pic.paintable().map_or(1.0, |p| p.intrinsic_aspect_ratio()));
    let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
    slot.set_size_request(w, h);
    pic.set_can_shrink(true);
    pic.set_content_fit(gtk::ContentFit::Contain);
    let logo = gtk::Overlay::new();
    logo.set_child(Some(&slot));
    logo.add_overlay(&pic);
    logo.set_halign(gtk::Align::Center);
    logo.set_margin_top(26);
    pic.set_alternative_text(Some(&brand.name));
    hero.append(&logo);
    if show_name {
        let name = gtk::Label::new(Some(&brand.name));
        name.add_css_class("fs-card-title");
        name.set_wrap(true);
        name.set_justify(gtk::Justification::Center);
        hero.append(&name);
    }
    let tag = gtk::Label::new(Some(&format!("Glaze desktop {}", glaze_common::VERSION)));
    tag.add_css_class("fs-row-sub");
    tag.set_margin_bottom(20);
    hero.append(&tag);
    page.add(&hero);

    // System ------------------------------------------------------------------
    let info = sysinfo::probe_about();
    let sys = Card::new("This computer", None);
    let os = if info.os_version.is_empty() || info.os_name.contains(&info.os_version) {
        info.os_name.clone()
    } else {
        format!("{} (version {})", info.os_name, info.os_version)
    };
    let first = widgets::info_row("Operating system", &os);
    app.register("about.system", &first, &first);
    sys.add(&first);
    sys.add(&widgets::info_row(
        "Kernel",
        &format!("Linux {} ({})", info.kernel, info.arch),
    ));
    sys.add(&widgets::info_row(
        "Processor",
        &format!(
            "{} · {} threads",
            if info.cpu.is_empty() {
                "Unknown"
            } else {
                &info.cpu
            },
            info.threads
        ),
    ));
    sys.add(&widgets::info_row(
        "Memory",
        &sysinfo::human_kib(info.memory_kib),
    ));
    if !info.hostname.is_empty() {
        sys.add(&widgets::info_row("Computer name", &info.hostname));
    }
    page.add(&sys.frame);

    let display = Card::new("System details", None);
    display.add(&widgets::info_row(
        "GTK app colours",
        crate::colourscheme::last_applied()
            .map(ColorScheme::label)
            .unwrap_or("Set by each app"),
    ));
    display.add(&widgets::info_row(
        "Qt apps",
        &crate::colourscheme::qt_status(),
    ));
    display.add(&widgets::info_row(
        "Display server",
        &sysinfo::compositor_name(),
    ));
    let renderer = app
        .window
        .native()
        .and_then(|n| n.renderer())
        .map(|r| r.type_().name().trim_start_matches("Gsk").to_string())
        .unwrap_or_else(|| "GTK".into());
    display.add(&widgets::info_row(
        "Toolkit",
        &format!(
            "GTK {}.{}.{} ({renderer})",
            gtk::major_version(),
            gtk::minor_version(),
            gtk::micro_version()
        ),
    ));

    let r = widgets::info_row("Glaze desktop", glaze_common::VERSION);
    app.register("about.glaze", &r, &r);
    display.add(&r);
    display.add(&widgets::info_row(
        "Settings app",
        env!("CARGO_PKG_VERSION"),
    ));

    let lic = Card::new("Licences", None);
    let r = widgets::info_row("Glaze", env!("CARGO_PKG_LICENSE"));
    app.register("about.licences", &r, &r);
    lic.add(&r);
    lic.add(&widgets::info_row("Artwork", "Wallpapers, ink icons, paper textures and the Taoci logo are original Glaze artwork under the same licence. The Glaze mark is drawn from Ma Shan Zheng outlines (SIL OFL 1.1)."));
    lic.add(&widgets::info_row(
        "Fonts",
        "System fonts (Noto: SIL Open Font Licence 1.1)",
    ));
    lic.add(&widgets::info_row(
        "Base system",
        &format!(
            "{}; each package keeps its own licence (/usr/share/doc/*/copyright).",
            if brand.is_taoci {
                "Debian 13 (trixie)"
            } else {
                info.os_name.as_str()
            }
        ),
    ));

    // Configuration ------------------------------------------------------------
    let conf = Card::new("Configuration", Some("Settings are saved as soon as they change. A backup is made before the first change of a session and before every reset."));
    let (mp, xp, bp) = {
        let s = app.store.borrow();
        (
            s.main_path().display().to_string(),
            s.extra_path().display().to_string(),
            s.backup_dir().display().to_string(),
        )
    };
    let r = widgets::info_row("Shared config", &mp);
    app.register("about.files", &r, &r);
    conf.add(&r);
    conf.add(&widgets::info_row("Settings-only keys", &xp));
    conf.add(&widgets::info_row("Backups", &bp));
    let reset = gtk::Button::with_label("Reset all settings…");
    reset.add_css_class("fs-danger");
    let rr = widgets::row(
        app,
        "about.reset_all",
        Some("Every page back to defaults. Backups are kept and Undo works."),
        &reset,
    );
    let a = app.clone();
    reset.connect_clicked(move |_| {
        let a2 = a.clone();
        widgets::confirm(
            &a,
            "Reset all settings?",
            "Taskbar, launcher (including pinned apps), appearance, wallpaper, animation, windows and default-app choices go back to their defaults. A backup of both files is kept.",
            "Reset everything",
            true,
            move || {
                let mut ch: Vec<Change> = Vec::new();
                for p in Page::ALL {
                    ch.extend(p.reset_changes());
                }
                ch.push(Change::Remove(Doc::Main, "appearance".into()));
                ch.push(Change::Remove(Doc::Main, "branding".into()));
                if a2.apply(ch, "Reset all settings", true).is_ok() {
                    a2.rebuild(None);
                }
            },
        );
    });
    conf.add(&rr.root);
    // Advanced (collapsed) ----------------------------------------------------
    let adv = widgets::Advanced::new(app, Page::About);
    adv.add(&display.frame);
    adv.add(&lic.frame);
    adv.add(&conf.frame);
    // Branding override -----------------------------------------------------------
    let brd = Card::new(
        "Branding",
        Some("Use your distribution’s name and logo, or choose your own."),
    );
    let (r, _) = widgets::entry(
        app,
        "branding.logo",
        &cfg.branding.logo,
        "auto",
        Some("auto, taoci, glaze, or the path of an image file."),
        |t| {
            let t = t.trim();
            let ok = t.is_empty()
                || ["auto", "taoci", "glaze"].contains(&t.to_ascii_lowercase().as_str())
                || std::path::Path::new(t).is_file();
            if ok {
                Ok(())
            } else {
                Err("Use auto, taoci, glaze or the path of an existing image.".into())
            }
        },
        |a, t| set_branding(a, "branding.logo", t, "Logo"),
    );
    app.register("branding.logo", &r.root, &r.root);
    brd.add(&r.root);
    let (r, _) = widgets::entry(
        app,
        "branding.name",
        &cfg.branding.name,
        "auto",
        Some("auto uses the name from os-release."),
        |_| Ok(()),
        |a, t| set_branding(a, "branding.name", t, "System name"),
    );
    app.register("branding.name", &r.root, &r.root);
    brd.add(&r.root);
    adv.add(&brd.frame);
    page.add(&adv.root);
    let _ = STATIC.len();
    page.finish()
}
