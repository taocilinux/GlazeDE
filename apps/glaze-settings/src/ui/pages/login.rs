//! Login appearance follows the configured display manager. Only the
//! packaged, administrator-authorized helper can write system settings.

use std::path::{Path, PathBuf};

use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::{gio, glib};

use super::wallpaper::{load_thumb, THUMB_H, THUMB_W};
use crate::catalog::Page;
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;

use crate::login::{themes, Manager, ASSETS, HELPER};
const MARKER: &str = "# Managed by Glaze login themes";

fn asset(name: &str) -> PathBuf {
    let installed = Path::new(ASSETS).join(name);
    if installed.is_file() {
        return installed;
    }
    #[cfg(debug_assertions)]
    return Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/login")
        .join(name);
    #[cfg(not(debug_assertions))]
    installed
}

/// Last `key=value` in an ini text, ignoring comments.
fn parse_key(text: &str, key: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#') && !l.starts_with(';'))
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().to_string())
        .last()
}

/// Background the greeter shows without Glaze's override.
fn distro_background() -> Option<PathBuf> {
    let mut files: Vec<PathBuf> =
        std::fs::read_dir("/usr/share/lightdm/lightdm-gtk-greeter.conf.d")
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
    files.sort();
    files.push(PathBuf::from("/etc/lightdm/lightdm-gtk-greeter.conf"));
    files
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .filter_map(|t| parse_key(&t, "background"))
        .last()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

fn os_value(key: &str) -> Option<String> {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|t| parse_key(&t, key))
        .map(|v| v.trim_matches('"').to_string())
        .filter(|v| !v.is_empty())
}

fn distro_name() -> String {
    os_value("NAME").unwrap_or_else(|| "System".into())
}

fn tile(app: &App, title: &str, image: Option<PathBuf>, selected: bool) -> gtk::Button {
    let b = gtk::Button::new();
    b.add_css_class("fs-tile");
    if selected {
        b.add_css_class("fs-selected");
    }
    let v = gtk::Box::new(gtk::Orientation::Vertical, 4);
    // The overlay's size comes from `slot`, never from the image, so both
    // tiles stay the size of a Wallpaper thumbnail.
    let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
    slot.set_size_request(THUMB_W, THUMB_H);
    let frame = gtk::Overlay::new();
    frame.set_child(Some(&slot));
    frame.add_css_class("fs-thumb-frame");
    frame.set_overflow(gtk::Overflow::Hidden);
    let thumb: gtk::Widget = match image {
        Some(p) => {
            let pic = gtk::Picture::new();
            pic.set_can_shrink(true);
            pic.set_content_fit(gtk::ContentFit::Cover);
            load_thumb(app, p, &pic);
            pic.upcast()
        }
        // No background configured: the greeter's stock look, a white login
        // box on black under a dark top bar. Drawn, so it never shows
        // anything the real screen doesn't.
        None => {
            frame.add_css_class("fs-thumb-black");
            greeter_mock().upcast()
        }
    };
    thumb.add_css_class("fs-thumb");
    frame.add_overlay(&thumb);
    v.append(&frame);
    let t = gtk::Label::new(Some(title));
    t.add_css_class("fs-tile-title");
    t.set_xalign(0.0);
    t.set_ellipsize(gtk::pango::EllipsizeMode::End);
    v.append(&t);
    b.set_child(Some(&v));
    b.update_property(&[gtk::accessible::Property::Label(&format!(
        "Login screen: {title}"
    ))]);
    b
}

fn greeter_mock() -> gtk::Box {
    let screen = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("fs-greeter-bar");
    screen.append(&bar);
    let login = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    login.add_css_class("fs-greeter-box");
    login.set_halign(gtk::Align::Center);
    login.set_valign(gtk::Align::Center);
    login.set_vexpand(true);
    let avatar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    avatar.add_css_class("fs-greeter-avatar");
    avatar.set_valign(gtk::Align::Center);
    login.append(&avatar);
    let fields = gtk::Box::new(gtk::Orientation::Vertical, 3);
    for class in ["fs-greeter-user", "fs-greeter-field"] {
        let f = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        f.add_css_class(class);
        fields.append(&f);
    }
    login.append(&fields);
    screen.append(&login);
    screen
}

fn export(app: &App, name: &'static str, label: &str) -> gtk::Button {
    let button = widgets::action_button(label);
    let a = app.clone();
    button.connect_clicked(move |_| {
        let dialog = gtk::FileDialog::builder()
            .title("Export login artwork")
            .initial_name(format!("glaze-{name}"))
            .modal(true)
            .build();
        let app = a.clone();
        dialog.save(Some(&a.window), gio::Cancellable::NONE, move |result| {
            let Ok(dest) = result else { return };
            glib::spawn_future_local(async move {
                let source = gio::File::for_path(asset(name));
                if let Err(err) = source
                    .copy_future(
                        &dest,
                        gio::FileCopyFlags::OVERWRITE,
                        glib::Priority::DEFAULT,
                    )
                    .0
                    .await
                {
                    app.toast_error(&err.to_string());
                } else {
                    app.toast("Login artwork exported", false);
                }
            });
        });
    });
    button
}

fn apply(app: &App, backend: &'static str, choice: &str, controls: &gtk::Box) {
    let proc = gio::Subprocess::newv(
        &[
            "/usr/bin/pkexec".as_ref(),
            HELPER.as_ref(),
            backend.as_ref(),
            choice.as_ref(),
        ],
        gio::SubprocessFlags::STDERR_PIPE,
    );
    let Ok(proc) = proc else {
        app.toast_error("Could not request administrator access.");
        return;
    };
    controls.set_sensitive(false);
    let weak = controls.downgrade();
    let a = app.clone();
    glib::spawn_future_local(async move {
        let result = proc.communicate_utf8_future(None).await;
        if let Some(c) = weak.upgrade() {
            c.set_sensitive(true);
        }
        match result {
            Ok(_) if proc.is_successful() => {
                if weak.upgrade().is_some() {
                    a.rebuild(None);
                }
                a.toast("Saved for the next login", false);
            }
            Ok(_) if proc.has_exited() && proc.exit_status() == 126 => {}
            Ok((_, err)) => a.toast_error(
                err.as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Could not change login appearance."),
            ),
            Err(err) => a.toast_error(&err.to_string()),
        }
    });
}

fn action(
    app: &App,
    card: &Card,
    button: &gtk::Button,
    backend: &'static str,
    choice: &'static str,
) {
    let weak = card.frame.downgrade();
    let a = app.clone();
    button.connect_clicked(move |_| {
        if let Some(frame) = weak.upgrade() {
            apply(&a, backend, choice, &frame)
        }
    });
}

fn artwork(app: &App, manager: &Manager, page: &PageBuilder) -> gtk::Button {
    let card = Card::new("Login artwork", None);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    row.add_css_class("fs-row");
    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_size_request(152, 86);
    picture.set_can_shrink(true);
    picture.set_halign(gtk::Align::Start);
    // Without the artwork package there is nothing to show, not a gap.
    let art = asset("background.png");
    picture.set_visible(art.is_file());
    load_thumb(app, art, &picture);
    row.append(&picture);
    let actions = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let save = export(app, "background.png", "Save background…");
    actions.append(&save);
    row.append(&actions);
    card.add(&row);
    if matches!(manager, Manager::GtkGreet) {
        card.add(&widgets::info_row(
            "gtkgreet",
            "Use --background with the saved image in your greeter command.",
        ));
    }
    page.add(&card.frame);
    save
}

pub fn build(app: &App) -> gtk::Widget {
    let page = PageBuilder::new(app, Page::LoginScreen);
    let root = Path::new("/");
    let manager = Manager::detect(root);
    let info = Card::new("", None);
    info.add(&widgets::info_row("Display manager", manager.label()));
    page.add(&info.frame);
    if manager == Manager::Gdm && Path::new("/usr/bin/gnome-control-center").is_file() {
        let users = widgets::action_button("Open Users…");
        users.set_valign(gtk::Align::Center);
        let a = app.clone();
        users.connect_clicked(move |_| {
            if let Err(err) = gio::Subprocess::newv(
                &[
                    "/usr/bin/gnome-control-center".as_ref(),
                    "system".as_ref(),
                    "users".as_ref(),
                ],
                gio::SubprocessFlags::NONE,
            ) {
                a.toast_error(&err.to_string());
            }
        });
        let row = widgets::row(
            app,
            "login.style",
            Some("Manage the accounts and profile pictures shown at sign-in."),
            &users,
        );
        info.add(&row.root);
        return page.finish();
    }
    let Some((backend, target)) = manager.backend() else {
        let save = artwork(app, &manager, &page);
        app.register("login.style", &info.frame, &save);
        return page.finish();
    };
    let target = Path::new(target);
    let text = std::fs::read_to_string(target).unwrap_or_default();
    let managed = text.lines().next() == Some(MARKER)
        || (manager == Manager::Gtk
            && text == include_str!("../../../../../data/login/greeter.conf"));
    let reason = if target.exists() && !managed {
        Some("Existing system settings are preserved. Use the exported artwork in your greeter configuration.")
    } else if !Path::new(HELPER).is_file() || !Path::new("/usr/bin/pkexec").is_file() {
        Some("Preview only. Applying changes requires the Glaze login helper and polkit.")
    } else {
        None
    };
    let title = match manager {
        Manager::Sddm => "Installed theme",
        Manager::Gtk => "Style",
        _ => "Login background",
    };
    let card = Card::new(title, reason);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("fs-row");
    let apply_btn = widgets::action_button("Apply…");
    let reset = widgets::action_button("Use system default…");
    apply_btn.set_valign(gtk::Align::Center);
    reset.set_valign(gtk::Align::Center);
    let mut focus = apply_btn.clone();
    match manager {
        Manager::Gtk => {
            let system = tile(app, &distro_name(), distro_background(), !managed);
            let glaze = tile(app, "Glaze", Some(asset("preview.png")), managed);
            system.set_sensitive(managed && reason.is_none());
            glaze.set_sensitive(!managed && reason.is_none());
            row.append(&system);
            row.append(&glaze);
            action(app, &card, &system, backend, "default");
            action(app, &card, &glaze, backend, "glaze");
            focus = if managed { system } else { glaze };
        }
        Manager::Sddm => {
            let names = themes(root);
            let choices: Vec<_> = names.iter().map(String::as_str).collect();
            let dd = gtk::DropDown::from_strings(&choices);
            dd.set_hexpand(true);
            if let Some(index) = names
                .iter()
                .position(|n| Some(n) == parse_key(&text, "Current").as_ref())
            {
                dd.set_selected(index as u32);
            }
            if names.is_empty() {
                row.append(&gtk::Label::new(Some("No themes installed")))
            } else {
                row.append(&dd);
            }
            apply_btn.set_sensitive(reason.is_none() && !names.is_empty());
            let a = app.clone();
            let weak = card.frame.downgrade();
            apply_btn.connect_clicked(move |_| {
                if let (Some(frame), Some(name)) =
                    (weak.upgrade(), names.get(dd.selected() as usize))
                {
                    apply(&a, backend, &format!("theme:{name}"), &frame);
                }
            });
            row.append(&apply_btn);
        }
        _ => {
            let preview = gtk::Picture::new();
            preview.set_can_shrink(true);
            preview.set_size_request(160, 90);
            preview.set_content_fit(gtk::ContentFit::Contain);
            preview.add_css_class("fs-login-preview");
            load_thumb(app, asset("background.png"), &preview);
            row.append(&preview);
            let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            spacer.set_hexpand(true);
            row.append(&spacer);
            if managed {
                row.append(&gtk::Label::new(Some("Glaze")));
                focus = reset.clone();
            } else if reason.is_none() {
                action(app, &card, &apply_btn, backend, "glaze");
                row.append(&apply_btn);
            }
        }
    }
    if managed && manager != Manager::Gtk {
        action(app, &card, &reset, backend, "default");
        reset.set_sensitive(reason.is_none());
        row.append(&reset);
    }
    card.add(&row);
    page.add(&card.frame);
    if manager != Manager::Gtk || reason.is_some() {
        let save = artwork(app, &manager, &page);
        if reason.is_some() {
            focus = save;
        }
    }
    app.register("login.style", &card.frame, &focus);
    page.finish()
}

#[cfg(test)]
mod tests {
    use super::parse_key;

    #[test]
    fn last_uncommented_value_wins() {
        let t = "[Seat:*]\n#greeter-session=example\ngreeter-session=nody-greeter\n greeter-session = lightdm-gtk-greeter\n";
        assert_eq!(
            parse_key(t, "greeter-session").as_deref(),
            Some("lightdm-gtk-greeter")
        );
        assert_eq!(parse_key("[greeter]\n", "background"), None);
    }
}
