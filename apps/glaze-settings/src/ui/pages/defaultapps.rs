//! Default applications for common files and links.

use gtk4 as gtk;
use gtk4::prelude::*;

use crate::catalog::Page;
use crate::desktop_apps::{self, ROLES};
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;

pub fn build(app: &App) -> gtk::Widget {
    let page = PageBuilder::new(app, Page::DefaultApps);
    let apps = app.installed_apps();
    let files = desktop_apps::mimeapps_files();
    let caches = desktop_apps::mimeinfo_caches();
    let user_file = files[0].clone();
    let card = Card::new("Applications", None);
    for role in ROLES {
        let id: &'static str = match role.id {
            "browser" => "default_apps.browser",
            "files" => "default_apps.files",
            "editor" => "default_apps.editor",
            "images" => "default_apps.images",
            "pdf" => "default_apps.pdf",
            _ => "default_apps.mail",
        };
        let mut cands = desktop_apps::candidates(&apps, role);
        let explicit = desktop_apps::installed_default(&files, role.mimes[0], &apps);
        let system = desktop_apps::system_default(&caches, role.mimes[0], &apps);
        let current = explicit.clone().or_else(|| system.clone());
        // A default that is installed but hidden from menus (e.g. a browser's
        // "userapp-*.desktop") is still the default: list it.
        if let Some(c) = &current {
            if !cands.iter().any(|a| a.id == *c) {
                if let Some(a) = apps.iter().find(|a| a.id == *c) {
                    cands.insert(0, a);
                }
            }
        }
        if cands.is_empty() {
            let l = gtk::Label::new(Some("No installed app"));
            l.add_css_class("fs-row-sub");
            let r = widgets::row(app, id, None, &l);
            card.add(&r.root);
            continue;
        }
        let mut labels: Vec<String> = Vec::new();
        let mut ids: Vec<String> = Vec::new();
        if current
            .as_ref()
            .is_none_or(|c| !cands.iter().any(|a| a.id == *c))
        {
            labels.push(match &current {
                Some(c) => format!("{c} (not installed)"),
                None => "Not set".into(),
            });
            ids.push(String::new());
        }
        for a in &cands {
            let sys = explicit.is_none() && system.as_deref() == Some(a.id.as_str());
            labels.push(if sys {
                format!("{} (system choice)", a.name)
            } else {
                a.name.clone()
            });
            ids.push(a.id.clone());
        }
        let sel = current
            .as_ref()
            .and_then(|c| ids.iter().position(|i| i == c))
            .unwrap_or(0);
        let uf = user_file.clone();
        let role = *role;
        let (r, _) = widgets::dropdown(app, id, &labels, sel, None, false, move |a, i| {
            if ids[i].is_empty() {
                return Err("choose an installed app".into());
            }
            desktop_apps::set_role_default(&uf, &role, &ids[i])?;
            a.toast(&format!("{}: {}", role.title, ids[i]), false);
            Ok(())
        });
        card.add(&r.root);
    }
    page.add(&card.frame);
    page.finish()
}
