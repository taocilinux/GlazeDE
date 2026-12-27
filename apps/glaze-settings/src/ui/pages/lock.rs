//! Lock screen: a preview drawn by the locker itself, then the few choices
//! that change it. Everything is saved at once, like the rest of Settings.

use std::cell::Cell;
use std::rc::Rc;

use glaze_common::config::{LockAccent, LockBackground, LockClock, LockPosition};
use glaze_design::ColorScheme;
use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};

use super::wallpaper::pick_image;
use crate::catalog::Page;
use crate::store::{value_of, Change, Doc};
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;

const PREVIEW_W: i32 = 368;
const PREVIEW_H: i32 = 230;

/// Ask `glaze-lock-ui` for a picture of the saved settings. Only the newest
/// request is shown, so quick clicks can't end on an old one.
fn refresh(picture: &gtk::Picture, latest: &Rc<Cell<u32>>) {
    let turn = latest.get().wrapping_add(1);
    latest.set(turn);
    let weak = picture.downgrade();
    let latest = latest.clone();
    glib::spawn_future_local(async move {
        let proc = gio::Subprocess::newv(
            &["glaze-lock-ui".as_ref(), "--preview".as_ref()],
            gio::SubprocessFlags::STDOUT_PIPE,
        );
        let texture = match proc {
            Ok(proc) => match proc.communicate_future(None).await {
                Ok((Some(png), _)) if proc.is_successful() => gdk::Texture::from_bytes(&png).ok(),
                _ => None,
            },
            Err(_) => None,
        };
        let Some(picture) = weak.upgrade().filter(|_| latest.get() == turn) else {
            return;
        };
        // Without the locker there is nothing to show, not an empty frame.
        picture.set_visible(texture.is_some());
        picture.set_paintable(texture.as_ref());
    });
}

/// Pick a file and use it. Cancelling puts the page back as it was.
fn choose_picture(app: &App) {
    pick_image(app, "Choose a lock screen picture", |a, path| {
        if let Some(p) = path {
            let _ = a.apply(
                vec![
                    Change::Set(
                        Doc::Main,
                        "lock.wallpaper".into(),
                        p.display().to_string().into(),
                    ),
                    Change::Set(
                        Doc::Main,
                        "lock.background".into(),
                        value_of(&LockBackground::Custom),
                    ),
                ],
                "Lock screen picture",
                false,
            );
        }
        a.rebuild(Some("lock.background"));
    });
}

pub fn build(app: &App) -> gtk::Widget {
    let lock = app.cfg().lock;
    let page = PageBuilder::new(app, Page::LockScreen);

    let picture = gtk::Picture::new();
    picture.set_size_request(PREVIEW_W, PREVIEW_H);
    picture.set_can_shrink(true);
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_halign(gtk::Align::Center);
    picture.set_overflow(gtk::Overflow::Hidden);
    picture.add_css_class("fs-lock-preview");
    picture.set_alternative_text(Some("Preview of the lock screen"));
    let latest = Rc::new(Cell::new(0));
    refresh(&picture, &latest);
    {
        let weak = picture.downgrade();
        app.on_change.borrow_mut().push(Box::new(move |_| {
            if let Some(picture) = weak.upgrade() {
                refresh(&picture, &latest);
            }
        }));
    }
    page.add(&picture);

    let card = Card::new("Picture", None);
    let backgrounds = [
        LockBackground::Glaze,
        LockBackground::Desktop,
        LockBackground::Custom,
    ];
    let selected = backgrounds.iter().position(|b| *b == lock.background);
    let browse = widgets::action_button("Browse…");
    let file = lock.wallpaper.as_ref().map(|p| p.display().to_string());
    let file_row = widgets::row(
        app,
        "lock.wallpaper",
        Some(file.as_deref().unwrap_or("A JPEG, PNG or SVG file.")),
        &browse,
    );
    let a = app.clone();
    browse.connect_clicked(move |_| choose_picture(&a));
    let have_file = lock.wallpaper.is_some();
    card.add(
        &widgets::choice(
            app,
            "lock.background",
            &["Paper hills", "Same as desktop", "Your picture"],
            selected.unwrap_or(0),
            None,
            move |a, i| {
                if backgrounds[i] == LockBackground::Custom && !have_file {
                    choose_picture(a);
                    return Ok(());
                }
                a.set(
                    Doc::Main,
                    "lock.background",
                    value_of(&backgrounds[i]),
                    "Lock screen picture",
                )
            },
        )
        .root,
    );
    app.register("lock.wallpaper", &file_row.root, &browse);
    card.add(&file_row.root);
    page.add(&card.frame);

    let card = Card::new("Layout", None);
    card.add(
        &widgets::enum_choice(
            app,
            "lock.clock",
            Doc::Main,
            "lock.clock",
            &[
                (LockClock::Serif, "Serif"),
                (LockClock::Sans, "Sans"),
                (LockClock::Hidden, "Hidden"),
            ],
            lock.clock,
            Some("Uses the taskbar's 12 or 24 hour setting."),
        )
        .root,
    );
    card.add(
        &widgets::enum_choice(
            app,
            "lock.position",
            Doc::Main,
            "lock.position",
            &[
                (LockPosition::Left, "Left"),
                (LockPosition::Center, "Centre"),
                (LockPosition::Right, "Right"),
            ],
            lock.position,
            Some("Moves the clock and the password sheet together."),
        )
        .root,
    );
    page.add(&card.frame);

    let card = Card::new("Colours", None);
    card.add(
        &widgets::enum_choice(
            app,
            "lock.sheet",
            Doc::Main,
            "lock.sheet",
            &[(ColorScheme::Dark, "Dark"), (ColorScheme::Light, "Light")],
            lock.sheet,
            None,
        )
        .root,
    );
    card.add(
        &widgets::enum_choice(
            app,
            "lock.accent",
            Doc::Main,
            "lock.accent",
            &[
                (LockAccent::Terracotta, "Terracotta"),
                (LockAccent::Desktop, "Same as desktop"),
            ],
            lock.accent,
            None,
        )
        .root,
    );
    page.add(&card.frame);
    page.finish()
}
