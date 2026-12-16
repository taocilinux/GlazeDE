//! Toasts: small paper cards above the taskbar's far end for shell-level
//! messages (an app that failed to start, a failed window action). They
//! stack upwards, fade in/out on the frame clock and close on click or after
//! a few seconds. Nothing here talks to the network.

use glaze_common::{ipc::Request, model::NotificationInfo};
use glaze_shell_core::status_feed::StatusSnapshot;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;
use std::time::Instant;

use glaze_common::config::PanelPosition;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::Animator;
use crate::panel_ui::Ctx;

struct Banner {
    window: gtk4::Window,
    id: Option<u32>,
    title: gtk4::Label,
    body: gtk4::Label,
    default_action: Cell<bool>,
    updated: Cell<Instant>,
    closing: Cell<bool>,
}

impl Banner {
    fn update(&self, n: &NotificationInfo) {
        self.title.set_text(&n.summary);
        self.body.set_text(&n.body);
        self.body.set_visible(!n.body.trim().is_empty());
        self.default_action
            .set(n.actions.iter().any(|(key, _)| key == "default"));
        self.window
            .set_cursor_from_name(self.default_action.get().then_some("pointer"));
        self.updated.set(Instant::now());
    }
}

thread_local! {
    static CTX: RefCell<Option<(Ctx, PanelPosition, i32)>> = const { RefCell::new(None) };
    static OPEN: RefCell<Vec<Rc<Banner>>> = const { RefCell::new(Vec::new()) };
}

/// Remember the current shell context (called on every taskbar rebuild).
pub fn set_context(ctx: &Ctx, position: PanelPosition, panel_thickness: i32) {
    CTX.with(|c| *c.borrow_mut() = Some((ctx.clone(), position, panel_thickness)));
}

pub fn show(title: &str, body: &str) {
    display(title, body, None);
}

pub fn sync_notifications(snapshot: &StatusSnapshot, previous: &StatusSnapshot) {
    for banner in OPEN.with(|o| o.borrow().clone()) {
        let Some(id) = banner.id else { continue };
        if !snapshot
            .notifications
            .iter()
            .any(|n| n.id == id && snapshot.banner_allowed(n))
        {
            remove(&banner.window);
        }
    }
    for n in snapshot
        .notifications
        .iter()
        .rev()
        .filter(|n| snapshot.banner_allowed(n) && !previous.notifications.contains(n))
    {
        let existing = OPEN.with(|o| o.borrow().iter().find(|b| b.id == Some(n.id)).cloned());
        if let Some(banner) = existing {
            banner.update(n);
        } else {
            display(&n.summary, &n.body, Some(n));
        }
    }
}

pub fn hide_notifications() {
    for banner in OPEN.with(|o| o.borrow().clone()) {
        if banner.id.is_some() {
            remove(&banner.window);
        }
    }
}

fn remove(window: &gtk4::Window) {
    OPEN.with(|o| o.borrow_mut().retain(|b| b.window != *window));
    window.set_visible(false);
    let w = window.clone();
    glib::idle_add_local_once(move || w.destroy());
    restack();
}

// A banner can wrap onto extra lines or disappear from the middle of the stack.
fn restack() {
    let Some((_, position, thickness)) = CTX.with(|c| c.borrow().clone()) else {
        return;
    };
    let edge = if position == PanelPosition::Top {
        Edge::Top
    } else {
        Edge::Bottom
    };
    let mut offset = 10
        + if matches!(position, PanelPosition::Top | PanelPosition::Bottom) {
            thickness
        } else {
            0
        };
    for banner in OPEN.with(|o| o.borrow().clone()) {
        banner.window.set_margin(edge, offset);
        offset += banner.window.surface().map_or(60, |s| s.height().max(60)) + 8;
    }
}

fn display(title: &str, body: &str, notice: Option<&NotificationInfo>) {
    if OPEN.with(|o| o.borrow().len() >= 3) {
        return;
    }
    let Some((ctx, position, thickness)) = CTX.with(|c| c.borrow().clone()) else {
        return;
    };
    if !gtk4_layer_shell::is_supported() {
        return;
    }
    let window = gtk4::Window::new();
    if notice.is_some() {
        window.add_css_class("glaze-notification");
    }
    window.set_title(Some("Glaze notice"));
    window.add_css_class("glaze-toast-window");
    window.init_layer_shell();
    window.set_namespace(Some("glaze-toast"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_exclusive_zone(-1);
    // Not anchored left+right, so the surface must never ask for width 0
    // (wlroots kills the client: "width 0 requested without setting left
    // and right anchors").
    window.set_default_size(300, 60);
    window.set_size_request(260, 40);
    let gap = 10;
    let (v_edge, h_edge) = match position {
        PanelPosition::Top => (Edge::Top, Edge::Right),
        _ => (Edge::Bottom, Edge::Right),
    };
    window.set_anchor(v_edge, true);
    window.set_anchor(h_edge, true);
    window.set_margin(
        h_edge,
        gap + if position == PanelPosition::Right {
            thickness
        } else {
            0
        },
    );

    let card = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    card.add_css_class("glaze-toast");
    let mark = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    mark.add_css_class("glaze-toast-mark");
    card.append(&mark);
    let text = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    let t = gtk4::Label::new(Some(title));
    t.add_css_class("glaze-toast-title");
    t.set_xalign(0.0);
    t.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    t.set_max_width_chars(38);
    let b = gtk4::Label::new(Some(body));
    b.add_css_class("glaze-toast-body");
    b.set_xalign(0.0);
    b.set_wrap(true);
    b.set_max_width_chars(46);
    b.set_lines(3);
    b.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    b.set_selectable(false);
    text.append(&t);
    text.append(&b);
    card.append(&text);
    window.set_child(Some(&card));
    // Glaze animates the whole layer, including the close snapshot.
    let mut motion = ctx.motion;
    if crate::backend::in_glaze_session() {
        motion.duration_scale = 0.0;
    }
    card.set_opacity(0.0);
    let banner = Rc::new(Banner {
        window: window.clone(),
        id: notice.map(|n| n.id),
        title: t,
        body: b,
        default_action: Cell::new(false),
        updated: Cell::new(Instant::now()),
        closing: Cell::new(false),
    });
    if let Some(n) = notice {
        banner.update(n);
    }
    OPEN.with(|o| o.borrow_mut().push(banner.clone()));
    restack();
    window.connect_realize(|w| {
        if let Some(surface) = w.surface() {
            let height = Cell::new(0);
            surface.connect_layout(move |_, _, h| {
                if height.replace(h) != h {
                    glib::idle_add_local_once(restack);
                }
            });
        }
    });
    window.present();

    let anim = Animator::new("toast", &card, motion, ctx.cfg.motion.log_frame_times);
    let c = card.clone();
    anim.animate(
        "o",
        0.0,
        1.0,
        ctx.tokens.metrics.motion_menu_ms as f64,
        move |v| c.set_opacity(v),
        None,
    );
    // The card owns its gesture. Use weak references so closing releases the
    // entire window even if the timeout is still pending.
    let weak = Rc::downgrade(&banner);
    let close = Rc::new(move |activate: bool| {
        let Some(banner) = weak.upgrade() else { return };
        if banner.closing.replace(true) {
            return;
        }
        if activate && banner.default_action.get() {
            if let Some(id) = banner.id {
                (ctx.notification_action)(Request::InvokeNotificationAction {
                    id,
                    key: "default".into(),
                });
            }
        }
        let w = banner.window.clone();
        let c = w.child().unwrap();
        let anim = Animator::new("toast-close", &c, motion, ctx.cfg.motion.log_frame_times);
        anim.animate(
            "o",
            c.opacity(),
            0.,
            ctx.tokens.metrics.motion_micro_ms as f64,
            move |v| c.set_opacity(v),
            Some(Box::new(move || remove(&w))),
        );
    });
    let click = gtk4::GestureClick::new();
    click.set_button(1);
    let activate = close.clone();
    click.connect_released(move |_, _, _, _| activate(true));
    card.add_controller(click);
    let weak = Rc::downgrade(&banner);
    glib::spawn_future_local(async move {
        let mut remaining = Duration::from_secs(8);
        while !remaining.is_zero() {
            glib::timeout_future(remaining).await;
            let Some(b) = weak.upgrade() else { return };
            remaining = Duration::from_secs(8).saturating_sub(b.updated.get().elapsed());
        }
        close(false);
    });
}
