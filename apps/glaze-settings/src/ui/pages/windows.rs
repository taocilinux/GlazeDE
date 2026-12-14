//! Window layout and the keyboard shortcut reference.

use gtk4 as gtk;
use gtk4::prelude::*;

use crate::catalog::Page;
use crate::keys;
use crate::store::Doc;
use crate::sysinfo;
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;

fn in_sway() -> bool {
    std::env::var_os("SWAYSOCK").is_some() && compositor_socket().is_none()
}

pub(crate) fn compositor_socket() -> Option<std::path::PathBuf> {
    let p = std::env::var_os("GLAZE_COMPOSITOR_SOCKET")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| glaze_common::paths::runtime_dir().join("glaze/compositor.sock"));
    p.exists().then_some(p)
}

/// Send `set-window-layout` to glaze-compositor (best effort).
fn compositor_layout(mode: &str, workspace: Option<u32>) -> Option<String> {
    let req = glaze_common::ipc::Request::SetWindowLayout {
        mode: mode.into(),
        workspace,
    };
    compositor_request(req)
}

fn compositor_request(req: glaze_common::ipc::Request) -> Option<String> {
    use std::io::{BufRead, BufReader, Write};
    let path = compositor_socket()?;
    let mut s = std::os::unix::net::UnixStream::connect(path).ok()?;
    let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(500)));
    s.write_all(req.to_line().ok()?.as_bytes()).ok()?;
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).ok()?;
    Some(line)
}

pub fn setting_available(id: &str) -> bool {
    match id {
        "windows.default_layout" | "windows.workspace_layouts" => !in_sway(),
        "windows.gaps" | "windows.focus_follows_mouse" | "windows.mouse_warping" => in_sway(),
        _ => !id.starts_with("keys.") || !in_sway(),
    }
}

pub fn build(app: &App) -> gtk::Widget {
    let page = PageBuilder::new(app, Page::Windows);
    if in_sway() {
        page.add(&sway_options(app).frame);
        return page.finish();
    }
    let advanced = widgets::Advanced::new(app, Page::Windows);
    let count = compositor_request(glaze_common::ipc::Request::ListWorkspaces)
        .and_then(|line| serde_json::from_str(&line).ok())
        .and_then(|response| match response {
            glaze_common::ipc::Response::Workspaces { workspaces } => Some(workspaces.len() as u32),
            _ => None,
        })
        .unwrap_or(4);
    let layout = Card::new("Layout", None);
    let def = app
        .extra("windows.default_layout")
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "stacking".into());
    layout.add(
        &widgets::choice(
            app,
            "windows.default_layout",
            &["Stacking", "Tiling"],
            if def == "tiling" { 1 } else { 0 },
            Some("Stack windows freely or tile them side by side."),
            move |a, i| {
                let mode = ["stacking", "tiling"][i];
                a.set(
                    Doc::Extra,
                    "windows.default_layout",
                    mode.into(),
                    &format!("Default layout: {mode}"),
                )?;
                // The compositor resets overrides when changing the global mode.
                let _ = compositor_layout(mode, None);
                for ws in 0..count {
                    let path = format!("windows.workspace_layouts.{}", ws + 1);
                    if let Some(value) = a.extra(&path) {
                        if let Some(local) = value.as_str().filter(|v| *v != mode) {
                            let _ = compositor_layout(local, Some(ws));
                        }
                    }
                }
                Ok(())
            },
        )
        .root,
    );
    page.add(&layout.frame);

    let workspaces = Card::new("Workspace layouts", None);
    let mut first_workspace = None;
    for ws in 0..count {
        let path = format!("windows.workspace_layouts.{}", ws + 1);
        let cur = app
            .extra(&path)
            .and_then(|v| v.as_str().map(str::to_string));
        let sel = match cur.as_deref() {
            Some("stacking") => 1,
            Some("tiling") => 2,
            _ => 0,
        };
        let labels = [
            "Follow default".to_string(),
            "Stacking".to_string(),
            "Tiling".to_string(),
        ];
        let (r, dd) = widgets::dropdown(
            app,
            "windows.workspace_layouts",
            &labels,
            sel,
            Some(&format!("Workspace {}", ws + 1)),
            false,
            move |a, i| {
                let path = format!("windows.workspace_layouts.{}", ws + 1);
                if i == 0 {
                    a.remove(
                        Doc::Extra,
                        &path,
                        &format!("Workspace {} layout: default", ws + 1),
                    )?;
                    let default = a.extra("windows.default_layout");
                    let mode = default
                        .as_ref()
                        .and_then(|v| v.as_str())
                        .unwrap_or("stacking");
                    let _ = compositor_layout(mode, Some(ws));
                    Ok(())
                } else {
                    let mode = ["stacking", "tiling"][i - 1];
                    a.set(
                        Doc::Extra,
                        &path,
                        mode.into(),
                        &format!("Workspace {} layout: {mode}", ws + 1),
                    )?;
                    let _ = compositor_layout(mode, Some(ws));
                    Ok(())
                }
            },
        );
        if ws == 0 {
            first_workspace = Some((r.root.clone(), dd));
        }
        workspaces.add(&r.root);
    }
    if let Some((row, dropdown)) = first_workspace {
        app.register("windows.workspace_layouts", &row, &dropdown);
    }
    advanced.add(&workspaces.frame);

    let common = Card::new("Desktops and snapping", None);
    let shortcuts = Card::new("Keyboard shortcuts", None);
    for action in keys::ACTIONS {
        let keycap = gtk::Label::new(Some(&action.display()));
        keycap.add_css_class("fs-keycap");
        let (card, hint) = match action.entry_id {
            "keys.snap-layouts" => (
                &common,
                Some("You can also right-click the Glaze maximise button."),
            ),
            "keys.task-view" => (
                &common,
                Some("Swipe up with three fingers to see all windows."),
            ),
            "keys.next-workspace" => (
                &common,
                Some("Swipe left or right with three fingers to switch desktops."),
            ),
            "keys.prev-workspace"
            | "keys.snap-left"
            | "keys.snap-right"
            | "keys.restore-or-minimize" => (&common, None),
            _ => (&shortcuts, None),
        };
        card.add(&widgets::row(app, action.entry_id, hint, &keycap).root);
    }
    page.add(&common.frame);
    advanced.add(&shortcuts.frame);
    page.add(&advanced.root);
    page.finish()
}

fn sway_options(app: &App) -> Card {
    let gaps = app
        .extra("windows.gaps")
        .and_then(|v| v.as_integer())
        .unwrap_or(8);
    let focus = Card::new("Window behaviour", None);
    focus.add(
        &widgets::spin(
            app,
            "windows.gaps",
            0.0,
            48.0,
            gaps as f64,
            Some("Space between tiled windows, in pixels."),
            |a, v| {
                a.set(
                    Doc::Extra,
                    "windows.gaps",
                    toml::Value::Integer(v),
                    "Tiling gaps",
                )?;
                sysinfo::act("swaymsg", &["gaps", "inner", "all", "set", &v.to_string()])
            },
        )
        .0
        .root,
    );

    let ffm = app
        .extra("windows.focus_follows_mouse")
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "no".into());
    let vals = ["no", "yes", "always"];
    focus.add(
        &widgets::choice(
            app,
            "windows.focus_follows_mouse",
            &["Click to focus", "Follow mouse", "Always follow"],
            vals.iter().position(|v| *v == ffm).unwrap_or(0),
            None,
            move |a, i| {
                a.set(
                    Doc::Extra,
                    "windows.focus_follows_mouse",
                    vals[i].into(),
                    "Focus follows mouse",
                )?;
                sysinfo::act("swaymsg", &["focus_follows_mouse", vals[i]])
            },
        )
        .root,
    );
    let warp = app
        .extra("windows.mouse_warping")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let sw = gtk::Switch::new();
    sw.set_active(warp);
    let r = widgets::row(
        app,
        "windows.mouse_warping",
        Some("Move the pointer to a window focused from the keyboard."),
        &sw,
    );
    let a = app.clone();
    sw.connect_active_notify(move |s| {
        if a.building.get() {
            return;
        }
        if a.set(
            Doc::Extra,
            "windows.mouse_warping",
            s.is_active().into(),
            "Pointer follows focus",
        )
        .is_ok()
        {
            let _ = sysinfo::act(
                "swaymsg",
                &[
                    "mouse_warping",
                    if s.is_active() { "output" } else { "none" },
                ],
            );
        }
    });
    focus.add(&r.root);
    focus
}
