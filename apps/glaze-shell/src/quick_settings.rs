//! Quick controls share the Settings radio adapter. Device I/O runs off GTK.
use super::battery_state;
use glaze_radios::{Kind, Service};
use gtk4::{gio, glib, prelude::*};
use std::{cell::Cell, process::Command, rc::Rc, time::Duration};

fn output(tool: &str, args: &[&str]) -> Option<String> {
    let r = Command::new(tool).args(args).output().ok()?;
    r.status
        .success()
        .then(|| String::from_utf8_lossy(&r.stdout).trim().to_owned())
}
const SINK: &str = "@DEFAULT_AUDIO_SINK@";
fn audio() -> Option<(u32, bool)> {
    let s = output("wpctl", &["get-volume", SINK])?;
    let v = s.split_whitespace().nth(1)?.parse::<f64>().ok()?;
    Some(((v * 100.).round() as u32, s.contains("MUTED")))
}
fn brightness() -> Option<u32> {
    let read = |key| {
        output("brightnessctl", &["-c", "backlight", key])?
            .parse::<u64>()
            .ok()
    };
    Some(read("get")?.saturating_mul(100).checked_div(read("max")?)? as u32)
}
#[derive(Clone, Copy)]
enum Level {
    Sound,
    Light,
}
impl Level {
    fn write(self, value: u32) -> bool {
        let percent = format!("{value}%");
        match self {
            Self::Sound => output("wpctl", &["set-volume", SINK, &percent]),
            Self::Light => output("brightnessctl", &["-c", "backlight", "-n", "set", &percent]),
        }
        .is_some()
    }
}

fn slider(kind: Level, initial: u32) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let (title, min) = match kind {
        Level::Sound => ("Volume", 0.),
        Level::Light => ("Brightness", 1.),
    };

    let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, min, 100., 1.);
    scale.update_property(&[gtk4::accessible::Property::Label(title)]);
    scale.set_hexpand(true);
    scale.set_value(initial as f64);
    let value = gtk4::Label::new(Some(&format!("{initial}%")));
    value.set_width_chars(5);
    value.set_xalign(1.);
    row.append(&scale);
    row.append(&value);
    // Run at most one write per control. A drag replaces the pending value.
    let pending = Rc::new(Cell::new(None));
    let busy = Rc::new(Cell::new(false));
    let last = Rc::new(Cell::new(initial));
    let restoring = Rc::new(Cell::new(false));
    scale.connect_value_changed(move |s| {
        if restoring.get() {
            return;
        }
        let n = s.value().round() as u32;
        value.set_text(&format!("{n}%"));
        pending.set(Some(n));
        if busy.replace(true) {
            return;
        }
        let (busy, pending, last, restoring) = (
            busy.clone(),
            pending.clone(),
            last.clone(),
            restoring.clone(),
        );
        let (s, value) = (s.clone(), value.clone());
        glib::spawn_future_local(async move {
            loop {
                glib::timeout_future(Duration::from_millis(45)).await;
                let Some(n) = pending.take() else { break };
                if gio::spawn_blocking(move || kind.write(n))
                    .await
                    .unwrap_or(false)
                {
                    last.set(n);
                } else if pending.get().is_none() {
                    restoring.set(true);
                    s.set_value(last.get() as f64);
                    restoring.set(false);
                    value.set_text(&format!("{}%", last.get()));
                    crate::toast::show(title, "Could not apply the change.");
                }
                if pending.get().is_none() {
                    break;
                }
            }
            busy.set(false);
        });
    });
    row
}

fn radio(pop: &gtk4::Popover, kind: Kind, title: &'static str) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    row.add_css_class("glaze-radio");
    let (icon, page) = match kind {
        Kind::Wifi => ("network-wireless-signal-excellent-symbolic", "network"),
        Kind::Bluetooth => ("bluetooth-symbolic", "bluetooth"),
    };
    // Shown once an adapter answers: a PC without one gets no dead switch.
    row.set_visible(false);
    let label = shortcut(pop, icon, page, &format!("{title} settings"));
    label.set_hexpand(true);
    label.set_halign(gtk4::Align::Start);
    let switch = gtk4::Switch::new();
    switch.set_valign(gtk4::Align::Center);
    switch.update_property(&[gtk4::accessible::Property::Label(title)]);
    switch.set_sensitive(false);
    row.append(&label);
    row.append(&switch);
    let shown = row.clone();
    glib::spawn_future_local(async move {
        let result = async {
            let service = Service::open(kind).await?;
            let radio = service.power().await?;
            Ok::<_, String>((service, radio))
        }
        .await;
        let (service, radio) = match result {
            Ok((service, Some(radio))) => (service, radio),
            Ok((_, None)) => return,
            Err(e) => {
                switch.set_tooltip_text(Some(&e));
                shown.set_visible(true);
                return;
            }
        };
        shown.set_visible(true);
        switch.set_active(radio.enabled);
        switch.set_sensitive(radio.available);
        switch.set_tooltip_text(Some(&format!("{title} · {}", service.backend_label())));
        switch.connect_active_notify(move |s| {
            if !s.is_sensitive() {
                return;
            }
            let want = s.is_active();
            s.set_sensitive(false);
            let (s, radio) = (s.clone(), radio.clone());
            glib::spawn_future_local(async move {
                let result = async {
                    let service = Service::open(kind).await?;
                    service.set_enabled(&radio, want).await
                }
                .await;
                if let Err(e) = result {
                    s.set_active(!want);
                    crate::toast::show(title, &e);
                }
                s.set_sensitive(true);
            });
        });
    });
    row
}

fn profiles(text: &str) -> Vec<&'static str> {
    ["power-saver", "balanced", "performance"]
        .into_iter()
        .filter(|name| {
            text.lines().any(|line| {
                line.trim_start_matches([' ', '*', '\t'])
                    .trim_end_matches(':')
                    .trim()
                    == *name
            })
        })
        .collect()
}
fn profile_row() -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let label = gtk4::Label::new(Some("Power mode"));
    label.set_hexpand(true);
    label.set_xalign(0.);
    row.append(&label);
    // Use the actual picker for the pending state so theme metrics match.
    let picker = gtk4::DropDown::from_strings(&["Loading…"]);
    picker.set_sensitive(false);
    picker.update_property(&[gtk4::accessible::Property::Label("Power mode")]);
    row.append(&picker);
    let weak = row.downgrade();
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(|| {
            let active = output("powerprofilesctl", &["get"])?;
            let modes = profiles(&output("powerprofilesctl", &["list"])?);
            let index = modes.iter().position(|name| *name == active)?;
            (modes.len() > 1).then_some((index as u32, modes))
        })
        .await;
        let Some(row) = weak.upgrade() else { return };
        let Ok(Some((index, choices))) = result else {
            row.set_visible(false);
            return;
        };
        let labels: Vec<_> = choices
            .iter()
            .map(|name| match *name {
                "power-saver" => "Power saver",
                "performance" => "Performance",
                _ => "Balanced",
            })
            .collect();
        picker.set_model(Some(&gtk4::StringList::new(&labels)));
        picker.set_sensitive(true);
        let last = Rc::new(Cell::new(index));
        picker.set_selected(last.get());
        picker.connect_selected_notify(move |p| {
            let index = p.selected();
            if !p.is_sensitive() || index == last.get() {
                return;
            }
            let Some(&name) = choices.get(index as usize) else {
                return;
            };
            p.set_sensitive(false);
            let (p, last) = (p.clone(), last.clone());
            glib::spawn_future_local(async move {
                if gio::spawn_blocking(move || output("powerprofilesctl", &["set", name]))
                    .await
                    .ok()
                    .flatten()
                    .is_some()
                {
                    last.set(index)
                } else {
                    p.set_selected(last.get());
                    crate::toast::show("Power mode", "Could not change the power profile.")
                }
                p.set_sensitive(true);
            });
        });
    });
    row
}

// Reserve a stable order while the independent device queries run. Dropping
// the popover contents also discards any late replies from the previous open.
fn load_control<T: Send + 'static>(
    controls: &gtk4::Box,
    query: impl FnOnce() -> Option<T> + Send + 'static,
    build: impl FnOnce(T) -> gtk4::Widget + 'static,
) {
    let slot = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    slot.set_visible(false);
    controls.append(&slot);
    let weak = slot.downgrade();
    glib::spawn_future_local(async move {
        let Ok(Some(value)) = gio::spawn_blocking(query).await else {
            return;
        };
        if let Some(slot) = weak.upgrade() {
            slot.append(&build(value));
            slot.set_visible(true);
        }
    });
}

fn shortcut(pop: &gtk4::Popover, icon: &str, page: &'static str, title: &str) -> gtk4::Button {
    let b = gtk4::Button::from_icon_name(icon);
    b.add_css_class("glaze-control-icon");
    b.set_tooltip_text(Some(title));
    b.update_property(&[gtk4::accessible::Property::Label(title)]);
    let weak = pop.downgrade();
    b.connect_clicked(move |_| {
        if let Some(p) = weak.upgrade() {
            p.popdown();
        }
        crate::classic_menu::run_argv(&["glaze-settings", "--page", page]);
    });
    b
}

fn mute_icon(b: &gtk4::Button, muted: bool) {
    let (icon, title) = if muted {
        ("audio-volume-muted-symbolic", "Unmute")
    } else {
        ("audio-volume-high-symbolic", "Mute")
    };
    b.set_icon_name(icon);
    b.set_tooltip_text(Some(title));
    b.update_property(&[gtk4::accessible::Property::Label(title)]);
}

pub(super) fn popover() -> gtk4::Popover {
    let pop = gtk4::Popover::new();
    pop.set_has_arrow(false);
    pop.add_css_class("glaze-popover");
    pop.add_css_class("glaze-quick");
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    content.set_size_request(292, -1);
    content.set_margin_start(14);
    content.set_margin_end(14);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    let title = gtk4::Label::new(Some("Quick Settings"));
    title.set_xalign(0.);
    title.add_css_class("glaze-quick-title");
    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    title.set_hexpand(true);
    header.append(&title);
    let battery = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    header.append(&battery);
    content.append(&header);
    let radios = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    radios.set_homogeneous(true);
    content.append(&radios);
    let controls = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    content.append(&controls);
    let sound = shortcut(&pop, "audio-speakers-symbolic", "sound", "Sound settings");
    let power = shortcut(&pop, "system-shutdown-symbolic", "power", "Power settings");
    header.append(&sound);
    header.append(&power);
    pop.set_child(Some(&content));
    pop.connect_show(move |pop| {
        for section in [&radios, &controls, &battery] {
            while let Some(c) = section.first_child() {
                section.remove(&c)
            }
        }
        radios.append(&radio(pop, Kind::Wifi, "Wi-Fi"));
        radios.append(&radio(pop, Kind::Bluetooth, "Bluetooth"));
        load_control(&controls, audio, |(percent, muted)| {
            let row = slider(Level::Sound, percent);
            let b = gtk4::Button::new();
            b.add_css_class("glaze-control-icon");
            mute_icon(&b, muted);
            b.connect_clicked(|b| {
                b.set_sensitive(false);
                let b = b.clone();
                glib::spawn_future_local(async move {
                    match gio::spawn_blocking(|| {
                        output("wpctl", &["set-mute", SINK, "toggle"])?;
                        audio()
                    })
                    .await
                    .ok()
                    .flatten()
                    {
                        Some((_, muted)) => mute_icon(&b, muted),
                        None => crate::toast::show("Volume", "Could not change mute state."),
                    }
                    b.set_sensitive(true);
                });
            });
            row.prepend(&b);
            row.upcast()
        });
        load_control(&controls, brightness, |level| {
            let row = slider(Level::Light, level);
            let icon = gtk4::Image::from_icon_name("display-brightness-symbolic");
            icon.set_tooltip_text(Some("Brightness"));
            icon.set_width_request(28);
            row.prepend(&icon);
            row.upcast()
        });
        if glib::find_program_in_path("powerprofilesctl").is_some() {
            controls.append(&profile_row());
        }
        load_control(
            &battery,
            || battery_state().map(|(_, text)| text),
            |text| {
                let l = gtk4::Label::new(Some(text.strip_prefix("Battery ").unwrap_or(&text)));
                l.set_tooltip_text(Some(&text));
                l.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                l.set_max_width_chars(22);
                l.set_xalign(0.);
                l.add_css_class("glaze-card-sub");
                l.upcast()
            },
        );
    });
    pop
}

#[test]
fn exposes_only_advertised_modes() {
    assert_eq!(
        profiles("  performance:\n* balanced:\n  Driver: mock\n"),
        vec!["balanced", "performance"]
    );
}
