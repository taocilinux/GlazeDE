//! Glaze Files. GTK monitors the current folder and recycles visible rows.
use gtk::{gio, glib, prelude::*};
use gtk4 as gtk;
use std::{cell::RefCell, rc::Rc};

fn valid_name(s: &str) -> bool {
    !matches!(s, "" | "." | "..") && !s.contains(['/', '\0'])
}

fn edit_name(parent: &gtk::ApplicationWindow, folder: gio::File, existing: Option<gio::File>) {
    let action = if existing.is_some() {
        "Rename"
    } else {
        "New folder"
    };
    let dialog = gtk::Window::builder()
        .title(action)
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .build();
    let name = gtk::Entry::builder()
        .width_chars(32)
        .activates_default(true)
        .build();
    if let Some(old) = existing.as_ref().and_then(|f| f.basename()) {
        name.set_text(&old.to_string_lossy());
        name.select_region(0, -1);
    }
    let error = gtk::Label::new(None);
    error.set_wrap(true);
    let area = gtk::Box::new(gtk::Orientation::Vertical, 8);
    dialog.set_child(Some(&area));
    area.set_margin_start(16);
    area.set_margin_end(16);
    area.set_margin_top(16);
    area.set_margin_bottom(16);
    error.set_visible(false);
    area.append(&name);
    area.append(&error);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let ok = gtk::Button::with_label(action);
    actions.append(&cancel);
    actions.append(&ok);
    area.append(&actions);
    dialog.set_default_widget(Some(&ok));
    let weak = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(d) = weak.upgrade() {
            d.close()
        }
    });
    ok.set_sensitive(valid_name(&name.text()));
    let button = ok.downgrade();
    name.connect_changed(move |n| {
        if let Some(b) = button.upgrade() {
            b.set_sensitive(valid_name(&n.text()))
        }
    });
    let weak = dialog.downgrade();
    ok.connect_clicked(move |_| {
        let Some(d) = weak.upgrade() else { return };
        let text = name.text();
        if !valid_name(&text) {
            return;
        }
        let folder = folder.clone();
        let existing = existing.clone();

        let error = error.clone();
        d.set_sensitive(false);
        glib::spawn_future_local(async move {
            let result = if let Some(file) = existing {
                file.set_display_name_future(&text, glib::Priority::DEFAULT)
                    .await
                    .map(|_| ())
            } else {
                folder
                    .child(text.as_str())
                    .make_directory_future(glib::Priority::DEFAULT)
                    .await
            };
            if let Err(e) = result {
                error.set_visible(true);
                error.set_text(e.message());
                d.set_sensitive(true)
            } else {
                d.close()
            }
        });
    });
    dialog.present();
}

fn rows() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, obj| {
        let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let icon = gtk::Image::new();
        icon.set_pixel_size(24);
        row.append(&icon);
        let name = gtk::Label::new(None);
        name.set_xalign(0.);
        name.set_hexpand(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        row.append(&name);
        let size = gtk::Label::new(None);
        size.add_css_class("dim-label");
        row.append(&size);
        item.set_child(Some(&row));
    });
    factory.connect_bind(|_, obj| {
        let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
        let info = item.item().and_downcast::<gio::FileInfo>().unwrap();
        let row = item.child().unwrap();
        let icon = row.first_child().and_downcast::<gtk::Image>().unwrap();
        if let Some(gicon) = info.icon() {
            icon.set_from_gicon(&gicon)
        } else {
            icon.clear()
        }
        let name = icon.next_sibling().and_downcast::<gtk::Label>().unwrap();
        name.set_text(&info.display_name());
        let size = row.last_child().and_downcast::<gtk::Label>().unwrap();
        if info.file_type() == gio::FileType::Regular {
            size.set_text(&glib::format_size(info.size().max(0) as u64))
        } else {
            size.set_text("")
        }
    });
    factory
}

fn browse(app: &gtk::Application, start: &gio::File) {
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Glaze Files")
        .default_width(820)
        .default_height(530)
        .build();
    window.add_css_class("files");
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    tools.add_css_class("tools");
    let back = gtk::Button::from_icon_name("go-previous-symbolic");
    back.set_tooltip_text(Some("Back"));
    back.set_sensitive(false);
    let up = gtk::Button::from_icon_name("go-up-symbolic");
    up.set_tooltip_text(Some("Parent folder"));
    let path = gtk::Entry::new();
    path.set_hexpand(true);
    path.set_tooltip_text(Some("Folder location"));
    let add = gtk::Button::with_label("New folder");
    let rename = gtk::Button::with_label("Rename");
    tools.append(&back);
    tools.append(&up);
    tools.append(&path);
    tools.append(&add);
    tools.append(&rename);
    root.append(&tools);
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let places = gtk::Box::new(gtk::Orientation::Vertical, 4);
    places.add_css_class("places");
    places.set_width_request(150);
    body.append(&places);
    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Filter this folder"));
    let hidden = gtk::CheckButton::with_label("Hidden files");

    let attrs = concat!(
        "standard::name,standard::display-name,standard::type,",
        "standard::icon,standard::size,standard::is-hidden"
    );
    let dir = gtk::DirectoryList::new(Some(attrs), None::<&gio::File>);
    let query = Rc::new(RefCell::new(String::new()));
    let q = query.clone();
    let show = hidden.downgrade();
    let filter = gtk::CustomFilter::new(move |o| {
        let info = o.downcast_ref::<gio::FileInfo>().unwrap();
        (!info.is_hidden() || show.upgrade().is_some_and(|b| b.is_active()))
            && info
                .display_name()
                .to_lowercase()
                .contains(q.borrow().as_str())
    });
    let filtered = gtk::FilterListModel::new(Some(dir.clone()), Some(filter.clone()));
    let sorter = gtk::CustomSorter::new(|a, b| {
        let key = |o: &glib::Object| {
            let f = o.downcast_ref::<gio::FileInfo>().unwrap();
            (
                f.file_type() != gio::FileType::Directory,
                f.display_name().to_lowercase(),
            )
        };
        key(a).cmp(&key(b)).into()
    });
    let sorted = gtk::SortListModel::new(Some(filtered), Some(sorter));
    let selection = gtk::SingleSelection::new(Some(sorted));
    selection.set_autoselect(false);
    let list = gtk::ListView::new(Some(selection.clone()), Some(rows()));
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hexpand(true)
        .vexpand(true)
        .build();
    let status = gtk::Label::new(None);
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.set_xalign(0.);
    status.add_css_class("status");
    column.append(&search);
    column.append(&scroll);
    column.append(&status);
    body.append(&column);
    root.append(&body);
    window.set_child(Some(&root));
    let history = Rc::new(RefCell::new(Vec::new()));
    let navigate = {
        let dir = dir.clone();
        let path = path.downgrade();
        let back = back.downgrade();
        let up = up.downgrade();
        let history = history.clone();
        let search = search.downgrade();
        Rc::new(move |file: gio::File, push: bool| {
            if let Some(old) = dir.file().filter(|old| push && !old.equal(&file)) {
                history.borrow_mut().push(old)
            }
            if let Some(b) = back.upgrade() {
                b.set_sensitive(!history.borrow().is_empty())
            }
            if let Some(b) = up.upgrade() {
                b.set_sensitive(file.parent().is_some())
            }
            if let Some(entry) = path.upgrade() {
                entry.set_text(&file.parse_name());
                entry.set_position(-1)
            }
            if let Some(s) = search.upgrade() {
                s.set_text("")
            }
            dir.set_file(Some(&file));
        })
    };
    let go = navigate.clone();
    back.connect_clicked(move |_| {
        let old = history.borrow_mut().pop();
        if let Some(f) = old {
            go(f, false)
        }
    });
    let go = navigate.clone();
    let current = dir.clone();
    up.connect_clicked(move |_| {
        if let Some(f) = current.file().and_then(|f| f.parent()) {
            go(f, true)
        }
    });
    let go = navigate.clone();
    path.connect_activate(move |p| go(gio::File::for_parse_name(&p.text()), true));
    use glib::UserDirectory::*;
    for (title, folder) in [
        ("Home", Some(glib::home_dir())),
        ("Desktop", glib::user_special_dir(Desktop)),
        ("Documents", glib::user_special_dir(Documents)),
        ("Downloads", glib::user_special_dir(Downloads)),
        ("Pictures", glib::user_special_dir(Pictures)),
    ] {
        let Some(folder) = folder else { continue };
        let go = navigate.clone();
        let b = gtk::Button::new();
        let label = gtk::Label::new(Some(title));
        label.set_xalign(0.);
        b.set_child(Some(&label));
        b.add_css_class("flat");
        b.connect_clicked(move |_| go(gio::File::for_path(&folder), true));
        places.append(&b);
    }
    places.append(&hidden);
    let f = filter.clone();
    hidden.connect_toggled(move |_| f.changed(gtk::FilterChange::Different));
    search.connect_search_changed(move |entry| {
        query.replace(entry.text().to_lowercase());
        filter.changed(gtk::FilterChange::Different)
    });
    let refresh = {
        let status = status.clone();
        let dir = dir.downgrade();
        let selection = selection.downgrade();
        Rc::new(move || {
            let (Some(d), Some(s)) = (dir.upgrade(), selection.upgrade()) else {
                return;
            };
            let text = if let Some(e) = d.error() {
                e.message().to_string()
            } else if d.is_loading() {
                "Loading…".into()
            } else {
                match s.n_items() {
                    0 => "No items to show".into(),
                    1 => "1 item".into(),
                    n => format!("{n} items"),
                }
            };
            status.set_text(&text);
            status.set_tooltip_text(Some(&text));
        })
    };
    let r = refresh.clone();
    dir.connect_loading_notify(move |_| r());
    let r = refresh.clone();
    dir.connect_error_notify(move |_| r());
    selection.connect_items_changed(move |_, _, _, _| refresh());
    let go = navigate.clone();
    let current = dir.clone();
    let sel = selection.clone();
    list.connect_activate(move |_, i| {
        let Some(info) = sel.item(i).and_downcast::<gio::FileInfo>() else {
            return;
        };
        let Some(folder) = current.file() else { return };
        let file = folder.child(info.name());
        if info.file_type() == gio::FileType::Directory {
            go(file, true);
            return;
        }
        let status = status.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = gio::AppInfo::launch_default_for_uri_future(
                &file.uri(),
                gio::AppLaunchContext::NONE,
            )
            .await
            {
                status.set_text(e.message())
            }
        });
    });
    let weak = window.downgrade();
    let current = dir.clone();
    add.connect_clicked(move |_| {
        if let (Some(win), Some(folder)) = (weak.upgrade(), current.file()) {
            edit_name(&win, folder, None)
        }
    });
    rename.set_sensitive(false);
    let button = rename.downgrade();
    selection.connect_selected_item_notify(move |s| {
        if let Some(b) = button.upgrade() {
            b.set_sensitive(s.selected_item().is_some())
        }
    });
    let weak = window.downgrade();
    rename.connect_clicked(move |_| {
        if let (Some(win), Some(folder), Some(info)) = (
            weak.upgrade(),
            dir.file(),
            selection.selected_item().and_downcast::<gio::FileInfo>(),
        ) {
            edit_name(&win, folder.clone(), Some(folder.child(info.name())))
        }
    });
    navigate(start.clone(), true);
    window.present();
}

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("org.glaze.Files")
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(|_| {
        let cfg =
            glaze_common::config_check::load_checked(&glaze_common::paths::config_file()).config;
        let (tokens, _, _) = glaze_common::config_check::load_tokens(&cfg);
        let css = gtk::CssProvider::new();
        css.load_from_string(&(tokens.to_gtk_css() + include_str!("files.css")));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            )
        }
    });
    app.connect_activate(|app| browse(app, &gio::File::for_path(glib::home_dir())));
    app.connect_open(|app, files, _| {
        for file in files {
            browse(app, file)
        }
    });
    app.run()
}

#[test]
fn names_stay_within_parent() {
    for s in ["", ".", "..", "../other", "one/two", "a\0b"] {
        assert!(!valid_name(s))
    }
    for s in ["test", "two words", ".config"] {
        assert!(valid_name(s))
    }
}
