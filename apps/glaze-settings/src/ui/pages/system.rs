//! Sound, Network and Power: live status from the system tools that exist,
//! simple controls where they are safe, and explanatory empty states when a
//! tool is missing (nothing is invented).

use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::{gio, glib};

use glaze_common::config::LidAction;

use crate::catalog::Page;
use crate::store::Doc;
use crate::sysinfo::{self, SoundTool};
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;

pub fn sound(app: &App) -> gtk::Widget {
    let page = PageBuilder::new(app, Page::Sound);
    let card = Card::new("Output", None);
    match sysinfo::probe_volume() {
        None => {
            let e = widgets::empty_state(
                app,
                "volume-mute",
                "No sound server found",
                "Neither PipeWire (wpctl) nor PulseAudio (pactl) answered. Install pipewire-pulse and wireplumber to control volume here; the taskbar hides its volume icon until then.",
            );
            app.register("sound.volume", &e, &e);
            app.register("sound.mute", &e, &e);
            card.add(&e);
        }
        Some((tool, vol)) => {
            card.note.set_text(match tool {
                SoundTool::Wpctl => "Default output through PipeWire (wpctl).",
                SoundTool::Pactl => "Default output through PulseAudio (pactl).",
            });
            card.note.set_visible(true);
            let (r, _) = widgets::slider(
                app,
                "sound.volume",
                0.0,
                1.0,
                0.01,
                vol.level.min(1.0),
                None,
                |v| format!("{:.0} %", v * 100.0),
                move |_, v| sysinfo::set_volume(tool, v),
            );
            card.add(&r.root);
            let sw = gtk::Switch::new();
            sw.set_active(vol.muted);
            let r = widgets::row(app, "sound.mute", None, &sw);
            let err = r.error.clone();
            sw.connect_active_notify(move |s| match sysinfo::set_mute(tool, s.is_active()) {
                Ok(()) => err.set_visible(false),
                Err(e) => {
                    err.set_text(&e);
                    err.set_visible(true);
                }
            });
            card.add(&r.root);
        }
    }
    page.add(&card.frame);
    page.finish()
}

pub fn network(app: &App) -> gtk::Widget {
    let page = PageBuilder::new(app, Page::Network);
    page.add(&super::radios::wifi(app).frame);
    let card = Card::new("Wired connections", Some("Checking…"));
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    app.register("network.status", &card.frame, &card.frame);
    card.add(&list);
    let note = card.note.downgrade();
    list.connect_map(move |list| {
        let list = list.downgrade();
        let note = note.clone();
        glib::spawn_future_local(async move {
            let links = gio::spawn_blocking(|| {
                sysinfo::probe_network()
                    .map(|(_, links)| links)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|link| {
                        link.kind == "ethernet"
                            && !std::path::Path::new("/sys/class/net")
                                .join(&link.device)
                                .join("wireless")
                                .exists()
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let (Some(list), Some(note)) = (list.upgrade(), note.upgrade()) else {
                return;
            };
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            note.set_text("No wired connections found.");
            note.set_visible(links.is_empty());
            for link in links {
                let name = if link.connection.is_empty() {
                    &link.device
                } else {
                    &link.connection
                };
                let detail = if link.addresses.is_empty() {
                    "Disconnected".into()
                } else {
                    link.addresses.join(", ")
                };
                list.append(&widgets::info_row(name, &detail));
            }
        });
    });
    page.add(&card.frame);
    page.finish()
}

pub fn power(app: &App) -> gtk::Widget {
    let page = PageBuilder::new(app, Page::Power);
    let card = Card::new("Power source", None);
    let supplies = sysinfo::read_supplies(std::path::Path::new("/sys/class/power_supply"));
    let bats: Vec<_> = supplies.iter().filter(|s| s.kind == "Battery").collect();
    let ac = supplies
        .iter()
        .find(|s| s.kind == "Mains")
        .and_then(|s| s.online);
    if bats.is_empty() {
        let body = match ac {
            Some(true) => {
                "Running on mains power. No battery was found (a desktop or a virtual machine)."
            }
            _ => "No battery was found (a desktop or a virtual machine).",
        };
        let e = widgets::empty_state(app, "power", "No battery", body);
        app.register("power.battery", &e, &e);
        card.add(&e);
    } else {
        for (i, b) in bats.iter().enumerate() {
            let pct = b
                .capacity
                .map(|c| format!("{c} %"))
                .unwrap_or_else(|| "unknown".into());
            let lvl = gtk::LevelBar::for_interval(0.0, 100.0);
            lvl.set_value(b.capacity.unwrap_or(0) as f64);
            lvl.set_size_request(160, -1);
            let sub = format!(
                "{} · {}{}",
                pct,
                b.status,
                if ac == Some(true) { " · on mains" } else { "" }
            );
            let r = widgets::row(app, "power.battery", Some(&sub), &lvl);
            if i == 0 {
                app.register("power.battery", &r.root, &lvl);
            }
            card.add(&r.root);
        }
    }
    page.add(&card.frame);
    if has_lid() {
        let lid = Card::new("Lid", None);
        let current = app.cfg().power.lid();
        let (r, _) = widgets::dropdown(
            app,
            "power.lid_action",
            &["Sleep", "Hibernate", "Shut down", "Do nothing"].map(str::to_string),
            LidAction::ALL
                .iter()
                .position(|a| *a == current)
                .unwrap_or(0),
            Some("With a monitor connected, closing the lid only turns the laptop screen off."),
            false,
            |a, i| {
                a.set(
                    Doc::Main,
                    "power.lid_action",
                    LidAction::ALL[i].id().into(),
                    "When I close the lid",
                )
            },
        );
        lid.add(&r.root);
        page.add(&lid.frame);
    }
    page.finish()
}

/// A laptop lid switch exists (libinput's "Lid Switch" device, or ACPI).
fn has_lid() -> bool {
    std::fs::read_to_string("/proc/bus/input/devices")
        .is_ok_and(|d| d.lines().any(|l| l.contains("Lid Switch")))
        || std::fs::read_dir("/proc/acpi/button/lid").is_ok_and(|mut d| d.next().is_some())
}
