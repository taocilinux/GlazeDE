use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use glib::variant::ObjectPath;
use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::{gio, glib};

use crate::catalog::Page;
use crate::radios::{Device, Kind, Radio, Service, State};
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;

struct Panel {
    kind: Kind,
    list: glib::WeakRef<gtk::Box>,
    note: glib::WeakRef<gtk::Label>,
    power: glib::WeakRef<gtk::Switch>,
    power_row: glib::WeakRef<gtk::Box>,
    backend: glib::WeakRef<gtk::Label>,
    progress: glib::WeakRef<gtk::Spinner>,
    scan: glib::WeakRef<gtk::Button>,
    radio: RefCell<Option<Radio>>,
    devices: RefCell<Vec<Device>>,
    subscriptions: RefCell<Option<[gio::SignalSubscription; 2]>>,
    refresh_pending: Cell<bool>,
    pairing: RefCell<Option<ObjectPath>>,
    busy: Cell<bool>,
    modal: Cell<bool>,
}

pub fn wifi(app: &App) -> gtk::Widget {
    let page = PageBuilder::new(app, Page::Wifi);
    page.add(&card(app, Kind::Wifi, "Networks", "network.wifi").frame);
    page.finish()
}

pub fn bluetooth(app: &App) -> gtk::Widget {
    let page = PageBuilder::new(app, Page::Bluetooth);
    page.add(&card(app, Kind::Bluetooth, "Devices", "bluetooth.power").frame);
    page.finish()
}

fn card(app: &App, kind: Kind, title: &str, id: &'static str) -> Card {
    let card = Card::new(title, Some(""));
    let scan = gtk::Button::with_label("Scan");
    let progress = gtk::Spinner::new();
    scan.set_sensitive(false);
    let backend = gtk::Label::new(None);
    backend.add_css_class("fs-card-note");
    if kind == Kind::Wifi {
        card.heading.append(&backend);
    }
    card.heading.append(&progress);
    card.heading.append(&scan);

    let power = gtk::Switch::new();
    power.set_sensitive(false);
    let row = widgets::row(app, id, None, &power);
    row.root.set_visible(false);
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&row.root);
    content.append(&list);
    card.add(&content);

    let panel = Rc::new(Panel {
        kind,
        list: list.downgrade(),
        note: card.note.downgrade(),
        power: power.downgrade(),
        power_row: row.root.downgrade(),
        backend: backend.downgrade(),
        progress: progress.downgrade(),
        scan: scan.downgrade(),
        radio: RefCell::new(None),
        devices: RefCell::new(Vec::new()),
        subscriptions: RefCell::new(None),
        refresh_pending: Cell::new(false),
        pairing: RefCell::new(None),
        busy: Cell::new(false),
        modal: Cell::new(false),
    });
    let state = panel.clone();
    power.connect_active_notify(move |switch| {
        if state.busy.get() {
            return;
        }
        let Some(radio) = state.radio.borrow().clone() else {
            return;
        };
        let enabled = switch.is_active();
        state.run("Changing power…", move |service| async move {
            service.set_enabled(&radio, enabled).await
        });
    });
    let state = panel.clone();
    scan.connect_clicked(move |button| {
        if let Some(path) = state.pairing.borrow().clone() {
            button.set_sensitive(false);
            let panel = state.clone();
            glib::spawn_future_local(async move {
                let result = match Service::open(Kind::Bluetooth).await {
                    Ok(service) => service.cancel_pairing(&path).await,
                    Err(error) => Err(error),
                };
                if let Err(error) = result {
                    if panel.pairing.borrow().as_ref() == Some(&path) {
                        panel.note(&error, true);
                        if let Some(button) = panel.scan.upgrade() {
                            button.set_sensitive(true);
                        }
                    }
                }
            });
            return;
        }
        let radio = state
            .radio
            .borrow()
            .clone()
            .filter(|radio| radio.enabled && radio.available);
        if let Some(radio) = radio {
            state.run("Scanning…", move |service| async move {
                service.scan(&radio).await
            });
        } else {
            state.run("Checking…", |_| async { Ok(()) });
        }
    });
    list.connect_map(move |_| panel.run("Checking…", |_| async { Ok(()) }));
    card
}

impl Panel {
    fn run<F, R>(self: &Rc<Self>, pending: &str, action: F)
    where
        F: FnOnce(Service) -> R + 'static,
        R: Future<Output = Result<(), String>> + 'static,
    {
        if self.busy.replace(true) {
            return;
        }
        let focus = self.focused_control();
        self.note(pending, false);
        self.sensitive(false);
        if let Some(progress) = self.progress.upgrade() {
            progress.start();
        }
        let panel = self.clone();
        glib::spawn_future_local(async move {
            match Service::open(panel.kind).await {
                Ok(service) => {
                    if let Some(label) = panel.backend.upgrade() {
                        label.set_text(service.backend_label());
                    }
                    panel.watch(&service);
                    let error = action(service.clone()).await.err();
                    panel.show(service.state().await, error);
                }
                Err(error) => panel.show(Err(error), None),
            }
            if let Some(progress) = panel.progress.upgrade() {
                progress.stop();
            }
            if let Some(previous) = focus {
                panel.restore_focus(&previous);
            }
            panel.finish();
        });
    }

    fn watch(self: &Rc<Self>, service: &Service) {
        // The Wi-Fi service can change between refreshes.
        let weak = Rc::downgrade(self);
        self.subscriptions
            .replace(Some(service.subscriptions(move || {
                if let Some(panel) = weak.upgrade() {
                    panel.queue_refresh();
                }
            })));
    }

    fn queue_refresh(self: &Rc<Self>) {
        if self.refresh_pending.replace(true) || self.busy.get() || self.modal.get() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            let Some(panel) = weak.upgrade() else { return };
            if panel.busy.get()
                || panel.modal.get()
                || !panel.refresh_pending.replace(false)
                || !panel.list.upgrade().is_some_and(|list| list.is_mapped())
            {
                return;
            }
            panel.run("Refreshing…", |_| async { Ok(()) });
        });
    }

    fn finish(self: &Rc<Self>) {
        self.busy.set(false);
        self.resume_refresh();
    }

    fn resume_refresh(self: &Rc<Self>) {
        if !self.busy.get() && !self.modal.get() && self.refresh_pending.replace(false) {
            self.queue_refresh();
        }
    }

    fn note(&self, message: &str, is_error: bool) {
        if let Some(note) = self.note.upgrade() {
            note.set_text(message);
            note.set_visible(!message.is_empty());
            if is_error {
                note.add_css_class("fs-error");
            } else {
                note.remove_css_class("fs-error");
            }
        }
    }

    fn focused_control(&self) -> Option<gtk::Widget> {
        let list = self.list.upgrade()?;
        let window = list.root().and_downcast::<gtk::Window>()?;
        let focus = gtk::prelude::GtkWindowExt::focus(&window)?;
        (focus.is_ancestor(&list)
            || self.power.upgrade().is_some_and(|power| focus == power)
            || self.scan.upgrade().is_some_and(|scan| focus == scan))
        .then_some(focus)
    }

    fn restore_focus(&self, previous: &gtk::Widget) {
        let Some(list) = self.list.upgrade().filter(|list| list.is_mapped()) else {
            return;
        };
        let Some(window) = list.root().and_downcast::<gtk::Window>() else {
            return;
        };
        if gtk::prelude::GtkWindowExt::focus(&window).is_some() {
            return;
        }
        if previous.is_mapped() && previous.is_sensitive() {
            previous.grab_focus();
            return;
        }
        let name = previous.widget_name();
        // observe_children() can report GObject as its item type. Walk
        // actual widget siblings so rebuilding the list cannot panic.
        for row in std::iter::successors(list.first_child(), |w| w.next_sibling()) {
            for control in std::iter::successors(row.first_child(), |w| w.next_sibling()) {
                if control.widget_name() == name && control.is_sensitive() {
                    control.grab_focus();
                    return;
                }
            }
        }
        if let Some(scan) = self.scan.upgrade() {
            scan.grab_focus();
        }
    }

    fn sensitive(&self, enabled: bool) {
        for widget in [
            self.list
                .upgrade()
                .map(|widget| widget.upcast::<gtk::Widget>()),
            self.power.upgrade().map(|widget| widget.upcast()),
            self.scan.upgrade().map(|widget| widget.upcast()),
        ]
        .into_iter()
        .flatten()
        {
            widget.set_sensitive(enabled);
        }
    }

    fn show(self: &Rc<Self>, state: Result<State, String>, error: Option<String>) {
        let Some(list) = self.list.upgrade() else {
            return;
        };
        let Some(power) = self.power.upgrade() else {
            return;
        };
        let Some(scan) = self.scan.upgrade() else {
            return;
        };
        if let Some(row) = self.power_row.upgrade() {
            row.set_visible(state.as_ref().is_ok_and(|state| state.radio.is_some()));
        }
        self.radio.replace(None);
        scan.set_label("Refresh");
        scan.set_sensitive(true);
        let state = match state {
            Ok(state) => state,
            Err(reason) => {
                self.note(
                    &format!("{}. Refresh to try again.", reason.trim_end_matches('.')),
                    true,
                );
                list.set_sensitive(false);
                power.set_sensitive(false);
                return;
            }
        };
        let Some(radio) = state.radio else {
            self.note(
                match self.kind {
                    Kind::Wifi => "No Wi-Fi adapter found.",
                    Kind::Bluetooth => "No Bluetooth adapter found.",
                },
                false,
            );
            power.set_active(false);
            power.set_sensitive(false);
            list.set_sensitive(false);
            self.devices.borrow_mut().clear();
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            return;
        };
        self.radio.replace(Some(radio.clone()));
        power.set_active(radio.enabled);
        power.set_sensitive(radio.available);
        if radio.enabled && radio.available {
            scan.set_label("Scan");
        }
        list.set_sensitive(true);
        if let Some(error) = error {
            self.note(&error, true);
        } else if !radio.available {
            self.note("Wi-Fi is disabled by a hardware switch.", false);
        } else if radio.enabled && state.devices.is_empty() {
            self.note(
                match self.kind {
                    Kind::Wifi => "No networks found. Scan to look again.",
                    Kind::Bluetooth => {
                        "No devices found. Put your device in pairing mode, then scan."
                    }
                },
                false,
            );
        } else {
            self.note("", false);
        }
        if *self.devices.borrow() == state.devices {
            return;
        }
        self.devices.replace(state.devices.clone());
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        for device in state.devices {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.add_css_class("fs-row");
            let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
            labels.set_hexpand(true);
            let label = gtk::Label::new(Some(&device.name));
            label.set_xalign(0.0);
            label.set_wrap(true);
            labels.append(&label);
            let detail = gtk::Label::new(Some(&device.detail));
            detail.add_css_class("fs-row-sub");
            detail.set_xalign(0.0);
            labels.append(&detail);
            row.append(&labels);
            let button = gtk::Button::with_label(device.action());
            button.set_widget_name(device.path.as_str());
            button.set_valign(gtk::Align::Center);
            button.update_property(&[gtk::accessible::Property::Label(&format!(
                "{} {}",
                device.action(),
                device.name
            ))]);
            if device.can_forget() {
                let forget = gtk::Button::with_label("Forget…");
                forget.set_valign(gtk::Align::Center);
                forget.set_widget_name(&format!("forget-{}", device.path));
                forget.update_property(&[gtk::accessible::Property::Label(&format!(
                    "Forget {}",
                    device.name
                ))]);
                let panel = self.clone();
                let device = device.clone();
                forget.connect_clicked(move |button| {
                    let Some(parent) = button.root().and_downcast::<gtk::Window>() else {
                        return;
                    };
                    let Some(radio) = panel.radio.borrow().clone() else {
                        return;
                    };
                    let question = gtk::AlertDialog::builder()
                        .modal(true)
                        .message(format!("Forget {}?", device.name))
                        .detail("You will need to set up this connection again.")
                        .buttons(["Cancel", "Forget"])
                        .cancel_button(0)
                        .default_button(0)
                        .build();
                    let panel = panel.clone();
                    let device = device.clone();
                    panel.modal.set(true);
                    glib::spawn_future_local(async move {
                        let forget = question.choose_future(Some(&parent)).await == Ok(1);
                        panel.modal.set(false);
                        if forget {
                            panel.run("Removing…", move |service| async move {
                                service.forget(&radio, &device).await
                            });
                        }
                        panel.resume_refresh();
                    });
                });
                row.append(&forget);
            }
            let panel = self.clone();
            button.connect_clicked(move |button| {
                let Some(radio) = panel.radio.borrow().clone() else {
                    return;
                };
                if device.takes_password() && !device.connected {
                    password_dialog(button, &panel, radio, device.clone());
                } else {
                    panel.connect(radio, device.clone(), None);
                }
            });
            row.append(&button);
            list.append(&row);
        }
    }

    fn connect(self: &Rc<Self>, radio: Radio, device: Device, password: Option<String>) {
        let pairing = device.action() == "Pair";
        let parent = self
            .list
            .upgrade()
            .and_then(|list| list.root())
            .and_downcast::<gtk::Window>()
            .map(|window| window.downgrade());
        let pending = match device.action() {
            "Pair" => "Pairing…",
            "Disconnect" => "Disconnecting…",
            _ => "Connecting…",
        };
        let panel = self.clone();
        self.run(pending, move |service| async move {
            let agent = if pairing {
                let parent = parent.ok_or("Settings was closed.")?;
                Some(super::pairing::Agent::register(&service, parent, &device).await?)
            } else {
                None
            };
            if agent.is_some() {
                panel.pairing.replace(Some(device.path.clone()));
                if let Some(button) = panel.scan.upgrade() {
                    button.set_label("Cancel pairing");
                    button.set_sensitive(true);
                }
            }
            let result = service.connect(&radio, &device, password.as_deref()).await;
            if let Some(agent) = agent {
                panel.pairing.replace(None);
                agent.release().await;
            }
            result
        });
    }
}

fn password_dialog(button: &gtk::Button, panel: &Rc<Panel>, radio: Radio, device: Device) {
    let Some(parent) = button.root().and_downcast::<gtk::Window>() else {
        return;
    };
    let dialog = gtk::Window::builder()
        .transient_for(&parent)
        .modal(true)
        .destroy_with_parent(true)
        .title("Join Wi-Fi")
        .default_width(360)
        .build();
    dialog.add_css_class("fs-dialog");
    widgets::close_on_escape(&dialog);
    let layout = gtk::Box::new(gtk::Orientation::Vertical, 12);
    layout.add_css_class("fs-dialog-card");
    let title = gtk::Label::new(Some(&device.name));
    title.add_css_class("fs-dialog-title");
    title.set_xalign(0.0);
    title.set_wrap(true);
    layout.append(&title);
    let note = gtk::Label::new(Some(if radio.standalone_iwd() {
        "iwd manages saved networks on this computer."
    } else {
        "This network will be saved for your account."
    }));
    note.add_css_class("fs-row-sub");
    note.set_xalign(0.0);
    note.set_wrap(true);
    layout.append(&note);
    let entry = gtk::PasswordEntry::new();
    entry.set_placeholder_text(Some("Password"));
    entry.set_show_peek_icon(true);
    entry.set_activates_default(true);
    layout.append(&entry);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let connect = gtk::Button::with_label("Join");
    connect.add_css_class("fs-primary");
    connect.set_sensitive(false);
    actions.append(&cancel);
    actions.append(&connect);
    layout.append(&actions);
    dialog.set_child(Some(&layout));
    dialog.set_default_widget(Some(&connect));
    let weak = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    let weak = connect.downgrade();
    entry.connect_changed(move |entry| {
        if let Some(connect) = weak.upgrade() {
            connect.set_sensitive(!entry.text().is_empty());
        }
    });
    let state = panel.clone();
    let weak = dialog.downgrade();
    let input = entry.downgrade();
    connect.connect_clicked(move |_| {
        let (Some(dialog), Some(entry)) = (weak.upgrade(), input.upgrade()) else {
            return;
        };
        let password = entry.text().to_string();
        entry.set_text("");
        state.connect(radio.clone(), device.clone(), Some(password));
        dialog.close();
    });
    panel.modal.set(true);
    let state = Rc::downgrade(panel);
    dialog.connect_close_request(move |_| {
        if let Some(panel) = state.upgrade() {
            panel.modal.set(false);
            panel.resume_refresh();
        }
        glib::Propagation::Proceed
    });
    dialog.present();
    entry.grab_focus();
}
