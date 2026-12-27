//! Wallpaper: the bundled sets from `assets/wallpapers/manifest.toml` as a
//! thumbnail grid (light or dark preview), a plain-paper option, a custom
//! image and basic desktop options.

use std::path::PathBuf;

use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};

use glaze_common::wallpaper::{self, Manifest, Orientation};
use glaze_design::ColorScheme;

use crate::catalog::Page;
use crate::store::{Change, Doc};
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::{App, IconTone};

pub(super) const THUMB_W: i32 = 200;
pub(super) const THUMB_H: i32 = 113;

pub(super) fn load_thumb(app: &App, path: PathBuf, pic: &gtk::Picture) {
    // Decode one wallpaper at a time. Parallel full-size SVG decodes
    // otherwise leave a separate working set in every GLib worker.
    let mut queue = app.thumb_queue.borrow_mut();
    queue.retain(|(_, w)| w.upgrade().is_some_and(|widget| widget != *pic));
    queue.push_back((path, pic.downgrade()));
    drop(queue);
    if app.loading_thumb.replace(true) {
        return;
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        loop {
            let next = app.thumb_queue.borrow_mut().pop_front();
            let Some((p2, picture)) = next else { break };
            if picture.upgrade().is_none() {
                continue;
            }
            let key = p2.display().to_string();
            if let Some(t) = app.thumbs.borrow().get(&key) {
                if let Some(pic) = picture.upgrade() {
                    pic.set_paintable(Some(t));
                }
                continue;
            }
            let handle = gio::spawn_blocking(move || {
                let pb = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(
                    &p2,
                    THUMB_W * 2,
                    THUMB_H * 2,
                    true,
                )
                .ok()?;
                Some((
                    pb.read_pixel_bytes(),
                    pb.width(),
                    pb.height(),
                    pb.rowstride(),
                    pb.has_alpha(),
                ))
            });
            if let Ok(Some((bytes, w, h, stride, alpha))) = handle.await {
                let Some(pic) = picture.upgrade() else {
                    continue;
                };
                if !app
                    .stack
                    .visible_child()
                    .is_some_and(|page| pic.is_ancestor(&page))
                {
                    continue;
                }
                let fmt = if alpha {
                    gdk::MemoryFormat::R8g8b8a8
                } else {
                    gdk::MemoryFormat::R8g8b8
                };
                let t: gdk::Texture =
                    gdk::MemoryTexture::new(w, h, fmt, &bytes, stride as usize).upcast();
                app.thumbs.borrow_mut().insert(key, t.clone());
                pic.set_paintable(Some(&t));
            }
        }
        app.loading_thumb.set(false);
    });
}

fn manifest() -> Option<(PathBuf, Manifest)> {
    wallpaper::load_manifest(&wallpaper::search_dirs())
}

pub fn build(app: &App) -> gtk::Widget {
    let cfg = app.cfg();
    let page = PageBuilder::new(app, Page::Wallpaper);
    let scheme = app.tokens().scheme;
    let preview_scheme = std::rc::Rc::new(std::cell::Cell::new(scheme));

    let card = Card::new("Picture", Some("Wallpapers follow your colour scheme."));
    let Some((dir, man)) = manifest() else {
        card.add(&widgets::empty_state(
            app,
            "wallpaper",
            "No wallpapers installed",
            "",
        ));
        app.register("desktop.wallpaper_set", &card.frame, &card.frame);
        page.add(&card.frame);
        return page.finish();
    };

    // Preview scheme toggle.
    let (seg, segb) = widgets::segmented(
        &["Light previews", "Dark previews"],
        if scheme == ColorScheme::Dark { 1 } else { 0 },
    );
    seg.set_halign(gtk::Align::End);
    card.heading.append(&seg);

    let flow = gtk::FlowBox::new();
    flow.add_css_class("fs-tiles");
    flow.set_selection_mode(gtk::SelectionMode::None);
    flow.set_max_children_per_line(4);
    flow.set_min_children_per_line(2);
    flow.set_homogeneous(true);
    flow.set_column_spacing(20);
    flow.set_row_spacing(4);
    flow.set_margin_bottom(10);

    let current_set = if cfg.desktop.wallpaper.is_some() {
        "\u{0}custom".to_string()
    } else {
        cfg.desktop.wallpaper_set.clone()
    };
    let mut tiles: Vec<(gtk::Button, String, gtk::Picture, Option<String>)> = Vec::new();
    let mk_tile = |title: &str, sub: &str, id: &str| {
        let b = gtk::Button::new();
        b.add_css_class("fs-tile");
        if id == current_set {
            b.add_css_class("fs-selected");
        }
        let v = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let pic = gtk::Picture::new();
        pic.set_size_request(THUMB_W, THUMB_H);
        pic.set_content_fit(gtk::ContentFit::Cover);
        pic.add_css_class("fs-thumb");
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("fs-thumb-frame");
        frame.set_overflow(gtk::Overflow::Hidden);
        frame.append(&pic);
        v.append(&frame);
        let t = gtk::Label::new(Some(title));
        t.add_css_class("fs-tile-title");
        t.set_xalign(0.0);
        t.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let s = gtk::Label::new(Some(sub));
        s.add_css_class("fs-tile-sub");
        s.set_xalign(0.0);
        s.set_ellipsize(gtk::pango::EllipsizeMode::End);
        s.set_max_width_chars(28);
        v.append(&t);
        v.append(&s);
        b.set_child(Some(&v));
        b.set_tooltip_text(Some(sub));
        b.update_property(&[gtk::accessible::Property::Label(&format!(
            "Wallpaper {title}"
        ))]);
        (b, pic)
    };

    for set in &man.sets {
        let (b, pic) = mk_tile(&set.title, &set.description, &set.id);
        tiles.push((b, set.id.clone(), pic, None));
    }
    let (plain, plain_pic) = mk_tile("Plain paper", "The theme canvas colour, no picture", "");
    tiles.push((plain, String::new(), plain_pic, None));
    let custom_sub = cfg
        .desktop
        .wallpaper
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "Choose an image file…".into());
    let (custom, custom_pic) = mk_tile("Custom image", &custom_sub, "\u{0}custom");
    tiles.push((
        custom,
        "\u{0}custom".into(),
        custom_pic,
        cfg.desktop
            .wallpaper
            .as_ref()
            .map(|p| p.display().to_string()),
    ));

    let load_all = {
        let a = app.clone();
        let tiles: Vec<(String, gtk::Picture, Option<String>)> = tiles
            .iter()
            .map(|(_, id, p, c)| (id.clone(), p.clone(), c.clone()))
            .collect();
        let man = man.clone();
        let dir = dir.clone();
        move |sc: ColorScheme| {
            for (id, pic, custom) in &tiles {
                if id.is_empty() {
                    // Plain paper: a flat canvas swatch.
                    let t = a.tokens();
                    let c = if sc == t.scheme {
                        t.palette.canvas
                    } else {
                        glaze_design::ThemeTokens::for_kind(t.kind, sc)
                            .palette
                            .canvas
                    };
                    let snap = gtk::Snapshot::new();
                    snap.append_color(
                        &gdk::RGBA::new(
                            c.r as f32 / 255.0,
                            c.g as f32 / 255.0,
                            c.b as f32 / 255.0,
                            1.0,
                        ),
                        &gtk::graphene::Rect::new(0.0, 0.0, THUMB_W as f32, THUMB_H as f32),
                    );
                    if let Some(p) = snap.to_paintable(None) {
                        pic.set_paintable(Some(&p));
                    }
                } else if let Some(c) = custom {
                    load_thumb(&a, PathBuf::from(c), pic);
                } else if id != "\u{0}custom" {
                    if let Some(v) = man.set(id).and_then(|s| s.pick(sc, Orientation::Landscape)) {
                        load_thumb(&a, dir.join(&v.file), pic);
                    }
                }
            }
        }
    };
    load_all(preview_scheme.get());
    for (i, b) in segb.iter().enumerate() {
        let l = load_all.clone();
        let ps = preview_scheme.clone();
        b.connect_toggled(move |t| {
            if t.is_active() {
                let sc = if i == 0 {
                    ColorScheme::Light
                } else {
                    ColorScheme::Dark
                };
                ps.set(sc);
                l(sc);
            }
        });
    }

    let buttons: Vec<gtk::Button> = tiles.iter().map(|(b, ..)| b.clone()).collect();
    let weak_buttons: std::rc::Rc<Vec<_>> =
        std::rc::Rc::new(buttons.iter().map(|b| b.downgrade()).collect());
    for (b, id, _, _) in &tiles {
        flow.insert(b, -1);
        let a = app.clone();
        let id = id.clone();
        let all = weak_buttons.clone();
        let title = man
            .set(&id)
            .map(|set| set.title.clone())
            .unwrap_or_else(|| "Plain paper".into());
        b.connect_clicked(move |me| {
            if id == "\u{0}custom" {
                choose_custom(&a);
                return;
            }
            let ch = vec![
                Change::Set(Doc::Main, "desktop.wallpaper_set".into(), id.clone().into()),
                Change::Remove(Doc::Main, "desktop.wallpaper".into()),
            ];
            if a.apply(ch, &format!("Wallpaper: {title}"), false).is_ok() {
                for button in all.iter().filter_map(|w| w.upgrade()) {
                    if &button == me {
                        button.add_css_class("fs-selected");
                    } else {
                        button.remove_css_class("fs-selected");
                    }
                }
            }
        });
    }
    let r = widgets::row(
        app,
        "desktop.wallpaper_set",
        None,
        &gtk::Box::new(gtk::Orientation::Horizontal, 0),
    );
    // The group's title says it already.
    r.line.set_visible(false);
    r.root.append(&flow);
    let focus = buttons
        .iter()
        .find(|b| b.has_css_class("fs-selected"))
        .cloned()
        .unwrap_or_else(|| buttons[0].clone());
    app.register("desktop.wallpaper_set", &r.root, &focus);
    card.add(&r.root);
    // Custom image row (search target).
    let browse = gtk::Button::with_label("Browse…");
    let cr = widgets::row(app, "desktop.wallpaper", Some(&custom_sub), &browse);
    let a = app.clone();
    browse.connect_clicked(move |_| choose_custom(&a));
    card.add(&cr.root);
    page.add(&card.frame);

    // Options ---------------------------------------------------------------
    let opts = Card::new("Options", None);
    {
        let (r, _) = widgets::slider(
            app,
            "desktop.wallpaper_dim",
            0.0,
            0.9,
            0.05,
            cfg.desktop.wallpaper_dim,
            None,
            |v| format!("{:.0} %", v * 100.0),
            |a, v| {
                a.set(
                    Doc::Main,
                    "desktop.wallpaper_dim",
                    toml::Value::Float(v),
                    "Wallpaper dim",
                )
            },
        );
        opts.add(&r.root);
        opts.add(
            &widgets::switch(
                app,
                "desktop.show_icons",
                Doc::Main,
                "desktop.show_icons",
                cfg.desktop.show_icons,
                Some("Shortcut icons on the desktop."),
            )
            .root,
        );
    }
    page.add(&opts.frame);

    page.finish()
}

/// Ask for a picture file; `on` gets it, or `None` when nothing was picked.
pub(super) fn pick_image(app: &App, title: &str, on: impl FnOnce(&App, Option<PathBuf>) + 'static) {
    let filter = gtk::FileFilter::new();
    filter.add_mime_type("image/png");
    filter.add_mime_type("image/jpeg");
    filter.add_mime_type("image/svg+xml");
    filter.set_name(Some("Images"));
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let d = gtk::FileDialog::builder()
        .title(title)
        .modal(true)
        .filters(&filters)
        .build();
    let a = app.clone();
    d.open(Some(&app.window), gio::Cancellable::NONE, move |res| {
        let path = res.ok().and_then(|f| f.path());
        if path.as_ref().is_some_and(|p| !p.is_file()) {
            a.toast_error("that file does not exist");
            return on(&a, None);
        }
        on(&a, path);
    });
}

fn choose_custom(app: &App) {
    pick_image(app, "Choose a wallpaper", |a, path| {
        let Some(p) = path else { return };
        if a.set(
            Doc::Main,
            "desktop.wallpaper",
            p.display().to_string().into(),
            "Wallpaper: custom image",
        )
        .is_ok()
        {
            a.rebuild(Some("desktop.wallpaper"));
        }
    });
}

#[allow(dead_code)]
fn _t(_: IconTone) {}
