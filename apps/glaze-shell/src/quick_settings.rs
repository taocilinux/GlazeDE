//! Query the current devices when opened. All hardware commands run off GTK.
use super::{battery_state, menu_item, network_state, volume_state};
use gtk4::{gio, glib, prelude::*};
use std::process::Command;

#[derive(Clone, Copy)]
enum Adjustment {
    Quieter,
    Louder,
    ToggleMute,
    Dim,
    Brighten,
}
fn output(tool: &str, args: &[&str]) -> Option<String> {
    let result = Command::new(tool).args(args).output().ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).trim().to_owned())
}
fn adjust(action: Adjustment) -> bool {
    use Adjustment::*;
    let sink = "@DEFAULT_AUDIO_SINK@";
    match action {
        Quieter => output("wpctl", &["set-volume", sink, "5%-"]),
        Louder => output("wpctl", &["set-volume", "-l", "1.0", sink, "5%+"]),
        ToggleMute => output("wpctl", &["set-mute", sink, "toggle"]),
        Dim => output("brightnessctl", &["-c", "backlight", "-n", "set", "5%-"]),
        Brighten => output("brightnessctl", &["-c", "backlight", "set", "+5%"]),
    }
    .is_some()
}
fn brightness() -> Option<String> {
    let read = |key| {
        output("brightnessctl", &["-c", "backlight", key])?
            .parse::<u64>()
            .ok()
    };
    let (now, max) = (read("get")?, read("max")?);
    Some(format!(
        "Brightness {}%",
        now.saturating_mul(100).checked_div(max)?
    ))
}

fn control(label: String, items: &[(&str, Adjustment)], read: fn() -> Option<String>) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let text = gtk4::Label::new(Some(&label));
    text.set_xalign(0.);
    text.set_hexpand(true);
    row.append(&text);
    for &(name, action) in items {
        let b = gtk4::Button::with_label(name);
        b.set_size_request(34, 32);
        b.set_tooltip_text(Some(match action {
            Adjustment::Quieter => "Lower volume",
            Adjustment::Louder => "Raise volume",
            Adjustment::ToggleMute => "Toggle mute",
            Adjustment::Dim => "Lower brightness",
            Adjustment::Brighten => "Raise brightness",
        }));
        let weak = row.downgrade();
        let value = text.clone();
        b.connect_clicked(move |_| {
            let Some(row) = weak.upgrade() else { return };
            row.set_sensitive(false);
            let value = value.clone();
            glib::spawn_future_local(async move {
                let result = gio::spawn_blocking(move || adjust(action).then(read).flatten()).await;
                value.set_text(
                    &result
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| "Change failed".into()),
                );
                row.set_sensitive(true);
            });
        });
        row.append(&b);
    }
    row
}

pub(super) fn popover() -> gtk4::Popover {
    use Adjustment::*;
    let pop = gtk4::Popover::new();
    pop.set_has_arrow(false);
    pop.add_css_class("glaze-popover");
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    content.set_size_request(310, -1);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_margin_top(12);
    content.set_margin_bottom(8);
    let status = gtk4::Label::new(None);
    status.set_xalign(0.);
    status.add_css_class("glaze-card-title");
    content.append(&status);
    let controls = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    content.append(&controls);
    let links = gtk4::Grid::new();
    links.set_column_homogeneous(true);
    for (i, (title, page)) in [
        ("Network", "network"),
        ("Bluetooth", "bluetooth"),
        ("Sound", "sound"),
        ("Power", "power"),
    ]
    .into_iter()
    .enumerate()
    {
        let weak = pop.downgrade();
        links.attach(
            &menu_item(title, move || {
                if let Some(p) = weak.upgrade() {
                    p.popdown();
                }
                crate::classic_menu::run_argv(&["glaze-settings", "--page", page]);
            }),
            i as i32 % 2,
            i as i32 / 2,
            1,
            1,
        );
    }
    content.append(&links);
    pop.set_child(Some(&content));
    let generation = std::rc::Rc::new(std::cell::Cell::new(0u64));
    pop.connect_show(move |_| {
        let id = generation.get() + 1;
        generation.set(id);
        let generation = generation.clone();
        let status = status.clone();
        let controls = controls.clone();
        status.set_text("Quick Settings");
        glib::spawn_future_local(async move {
            let Ok((net, battery, audio, light)) = gio::spawn_blocking(|| {
                (
                    network_state().1,
                    battery_state(),
                    volume_state(),
                    brightness(),
                )
            })
            .await
            else {
                return;
            };
            if generation.get() != id {
                return;
            }
            status.set_text(&net);
            while let Some(c) = controls.first_child() {
                controls.remove(&c);
            }
            if let Some((_, text)) = audio {
                controls.append(&control(
                    text,
                    &[("−", Quieter), ("+", Louder), ("Mute", ToggleMute)],
                    || volume_state().map(|x| x.1),
                ));
            }
            if let Some(text) = light {
                controls.append(&control(text, &[("−", Dim), ("+", Brighten)], brightness));
            }
            if let Some((_, text)) = battery {
                let label = gtk4::Label::new(Some(&text));
                label.set_xalign(0.);
                controls.append(&label);
            }
        });
    });
    pop
}
