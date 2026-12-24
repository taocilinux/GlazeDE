//! Click catcher: an outside click on an open shell menu only closes it.
//!
//! While a menu is open the shell maps one near-transparent layer-shell
//! surface over the work area (exclusive zone 0: it stops at the taskbar).
//! It belongs to the shell, so a click on it does not reach the window
//! underneath. GTK sees a press on another of its own surfaces while an
//! autohide popover holds the grab, hides the popover and consumes the press
//! (`check_autohide` in GDK), so `ON_CLICK` rarely runs; the compositor
//! animates the close from the popup's last frame (`State::ghost_popup`).
//! Clicks on the taskbar still reach the taskbar. Between menus the layer
//! stays mapped with an empty input region, and the compositor never draws
//! it.

use std::cell::RefCell;
use std::rc::Rc;

use crate::surface::{Edge, KeyboardMode, Layer, LayerShell};
use gtk4::prelude::*;

thread_local! {
    static CATCHER: RefCell<Option<gtk4::Window>> = const { RefCell::new(None) };
    static ON_CLICK: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

fn window() -> Option<gtk4::Window> {
    if !crate::surface::is_supported() {
        return None;
    }
    CATCHER.with(|c| {
        if let Some(w) = c.borrow().as_ref() {
            return Some(w.clone());
        }
        let w = gtk4::Window::new();
        w.set_title(Some("Glaze menu dismiss"));
        w.add_css_class("glaze-click-catcher");
        w.init_layer_shell();
        w.set_namespace(Some("glaze-click-catcher"));
        w.set_layer(Layer::Top);
        for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            w.set_anchor(e, true);
        }
        // 0 = stay inside other surfaces' exclusive zones (not over the bar).
        w.set_exclusive_zone(0);
        w.set_keyboard_mode(KeyboardMode::None);
        w.set_decorated(false);
        let area = gtk4::DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        w.set_child(Some(&area));
        let css = gtk4::CssProvider::new();
        // GTK draws nothing for a fully transparent window, so its surface
        // never gets a buffer and is never mapped. 1/255 alpha is the least
        // that still renders; it is invisible on screen.
        css.load_from_string(
            "window.glaze-click-catcher { background: none; \
               background-color: rgba(0,0,0,0.005); box-shadow: none; } \
             window.glaze-click-catcher > * \
             { background: none; background-color: transparent; box-shadow: none; }",
        );
        gtk4::style_context_add_provider_for_display(
            &WidgetExt::display(&w),
            &css,
            gtk4::STYLE_PROVIDER_PRIORITY_USER,
        );
        let click = gtk4::GestureClick::new();
        click.set_button(0);
        click.connect_pressed(|_, _, _, _| {
            if let Some(f) = ON_CLICK.with(|o| o.borrow().clone()) {
                f();
            }
        });
        w.add_controller(click);
        *c.borrow_mut() = Some(w.clone());
        Some(w)
    })
}

/// Close the open menu when the taskbar is pressed anywhere but on the button
/// that opened it, which toggles the menu itself.
pub fn watch_panel(panel: &gtk4::Window) {
    let click = gtk4::GestureClick::new();
    click.set_button(0);
    click.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let weak = panel.downgrade();
    click.connect_pressed(move |gesture, _, x, y| {
        let Some(panel) = weak.upgrade() else { return };
        // Presses inside a popover pass through here too.
        let on_panel = gesture.current_event().and_then(|e| e.surface()) == panel.surface();
        let mut widget = panel.pick(x, y, gtk4::PickFlags::DEFAULT);
        let mut on_opener = false;
        while let Some(w) = widget {
            on_opener |= w.has_css_class("glaze-open");
            widget = w.parent();
        }
        if on_panel && !on_opener {
            if let Some(close) = ON_CLICK.with(|o| o.borrow().clone()) {
                close();
            }
        }
    });
    panel.add_controller(click);
}

fn set_catching(window: &gtk4::Window, catching: bool) {
    if let Some(surface) = window.surface() {
        if catching {
            surface.set_input_region(None);
        } else {
            let empty = gtk4::cairo::Region::create();
            surface.set_input_region(Some(&empty));
        }
        window.queue_draw();
    }
}

/// Enable the catcher until this popover closes.
pub fn guard(pop: &gtk4::Popover, close: Rc<dyn Fn()>) {
    let Some(w) = window() else { return };
    ON_CLICK.with(|o| *o.borrow_mut() = Some(close.clone()));
    if !w.is_visible() {
        w.present();
    }
    set_catching(&w, true);

    let handler: Rc<RefCell<Option<gtk4::glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
    let h2 = handler.clone();
    let id = pop.connect_closed(move |p| {
        // A different popover can acquire the catcher before this one closes.
        let owns_catcher = ON_CLICK.with(|o| {
            o.borrow()
                .as_ref()
                .is_some_and(|active| Rc::ptr_eq(active, &close))
        });
        if owns_catcher {
            release();
        }
        if let Some(id) = h2.borrow_mut().take() {
            p.disconnect(id);
        }
    });
    *handler.borrow_mut() = Some(id);
    // Hidden without `closed` (e.g. its parent was destroyed): same release.
    let close2 = ON_CLICK.with(|o| o.borrow().clone());
    let unmap_handler: Rc<RefCell<Option<gtk4::glib::SignalHandlerId>>> =
        Rc::new(RefCell::new(None));
    let u2 = unmap_handler.clone();
    let uid = pop.connect_unmap(move |p| {
        let owns = ON_CLICK.with(|o| match (o.borrow().as_ref(), close2.as_ref()) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            _ => false,
        });
        if owns {
            release();
        }
        if let Some(id) = u2.borrow_mut().take() {
            p.disconnect(id);
        }
    });
    *unmap_handler.borrow_mut() = Some(uid);
}

/// Disable the catcher when a menu closes or the shell rebuilds its panels.
pub fn release() {
    ON_CLICK.with(|o| *o.borrow_mut() = None);
    CATCHER.with(|c| {
        if let Some(w) = c.borrow().as_ref() {
            // GTK destroys the layer role before committing its detach when
            // hidden. Smithay 0.7 validates that commit against reset anchors.
            set_catching(w, false);
        }
    });
}
