//! Shell surfaces on both sessions. On Wayland this is `gtk4-layer-shell`.
//! On X11 under glaze-x11 the same calls are written as a `_GLAZE_LAYER`
//! property (JSON) on the window, and glaze-x11 places it like a layer
//! surface: anchored, kept in its layer, unframed, with its exclusive zone
//! taken out of the work area.
//!
//! Call sites use this module's [`LayerShell`] exactly like the upstream
//! trait, so the panel, menus, toasts and the desktop do not care which
//! session they run in.

use std::cell::RefCell;

use gtk4::prelude::*;
pub use gtk4_layer_shell::{Edge, KeyboardMode, Layer};

/// glaze-session sets this when glaze-x11 is the window manager.
const ENV: &str = "GLAZE_X11_LAYER";
const PROPERTY: &str = "_GLAZE_LAYER";

/// True on an X11 display managed by glaze-x11.
pub fn is_x11_layer() -> bool {
    std::env::var(ENV).is_ok_and(|v| v == "1")
        && gtk4::gdk::Display::default().is_some_and(|d| d.type_().name() == "GdkX11Display")
}

/// Layer surfaces are available (Wayland layer-shell, or glaze-x11).
pub fn is_supported() -> bool {
    is_x11_layer() || gtk4_layer_shell::is_supported()
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct XLayer {
    layer: Layer,
    /// top, bottom, left, right.
    anchors: [bool; 4],
    /// top, right, bottom, left (CSS order, as glaze-x11 reads it).
    margins: [i32; 4],
    exclusive: i32,
    keyboard: KeyboardMode,
}

impl Default for XLayer {
    fn default() -> Self {
        Self {
            layer: Layer::Top,
            anchors: [false; 4],
            margins: [0; 4],
            exclusive: 0,
            keyboard: KeyboardMode::None,
        }
    }
}

struct Entry {
    window: glib::WeakRef<gtk4::Window>,
    namespace: String,
    state: XLayer,
}

thread_local! {
    static LAYERS: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

fn with_entry<R>(w: &gtk4::Window, f: impl FnOnce(&mut Entry) -> R) -> Option<R> {
    LAYERS.with(|l| {
        let mut l = l.borrow_mut();
        l.retain(|e| e.window.upgrade().is_some());
        l.iter_mut()
            .find(|e| e.window.upgrade().as_ref() == Some(w))
            .map(f)
    })
}

fn json(namespace: &str, s: &XLayer) -> String {
    let layer = match s.layer {
        Layer::Background => "background",
        Layer::Bottom => "bottom",
        Layer::Overlay => "overlay",
        _ => "top",
    };
    let keyboard = match s.keyboard {
        KeyboardMode::Exclusive => "exclusive",
        KeyboardMode::OnDemand => "on-demand",
        _ => "none",
    };
    let [t, b, l, r] = s.anchors;
    serde_json::json!({
        "namespace": namespace,
        "layer": layer,
        "anchor": {"top": t, "bottom": b, "left": l, "right": r},
        "margin": s.margins,
        "exclusive": s.exclusive,
        "keyboard": keyboard,
    })
    .to_string()
}

/// Write the property now if the window has an X window yet.
fn publish(w: &gtk4::Window) {
    let Some(value) = with_entry(w, |e| json(&e.namespace, &e.state)) else {
        return;
    };
    let Some(surface) = w.surface() else {
        return;
    };
    if let Ok(x) = surface.downcast::<gdk4_x11::X11Surface>() {
        x.set_utf8_property(PROPERTY, Some(&value));
    }
}

fn edge_index(edge: Edge) -> (usize, usize) {
    // (anchor index: t b l r, margin index: t r b l)
    match edge {
        Edge::Top => (0, 0),
        Edge::Bottom => (1, 2),
        Edge::Left => (2, 3),
        _ => (3, 1),
    }
}

/// The subset of `gtk4_layer_shell::LayerShell` the shell uses.
pub trait LayerShell {
    fn init_layer_shell(&self);
    fn is_layer_window(&self) -> bool;
    fn set_namespace(&self, namespace: Option<&str>);
    fn set_layer(&self, layer: Layer);
    fn set_anchor(&self, edge: Edge, anchor: bool);
    fn set_margin(&self, edge: Edge, margin: i32);
    fn set_exclusive_zone(&self, zone: i32);
    fn exclusive_zone(&self) -> i32;
    fn set_keyboard_mode(&self, mode: KeyboardMode);
    fn keyboard_mode(&self) -> KeyboardMode;
    fn set_monitor(&self, monitor: Option<&gtk4::gdk::Monitor>);
}

/// Update the X11 state, or fall through to layer-shell.
fn x11_or<W: IsA<gtk4::Window>>(
    w: &W,
    x11: impl FnOnce(&mut Entry),
    wayland: impl FnOnce(&gtk4::Window),
) {
    let win = w.upcast_ref::<gtk4::Window>();
    if with_entry(win, x11).is_some() {
        publish(win);
    } else {
        wayland(win);
    }
}

impl<W: IsA<gtk4::Window>> LayerShell for W {
    fn init_layer_shell(&self) {
        let win = self.upcast_ref::<gtk4::Window>();
        if !is_x11_layer() {
            gtk4_layer_shell::LayerShell::init_layer_shell(win);
            return;
        }
        if with_entry(win, |_| ()).is_some() {
            return;
        }
        LAYERS.with(|l| {
            l.borrow_mut().push(Entry {
                window: win.downgrade(),
                namespace: String::new(),
                state: XLayer::default(),
            })
        });
        win.set_decorated(false);
        // The property must be there before the window maps, so glaze-x11
        // never frames it.
        win.connect_realize(publish);
    }

    fn is_layer_window(&self) -> bool {
        let win = self.upcast_ref::<gtk4::Window>();
        with_entry(win, |_| ()).is_some() || gtk4_layer_shell::LayerShell::is_layer_window(win)
    }

    fn set_namespace(&self, namespace: Option<&str>) {
        let ns = namespace.unwrap_or("").to_owned();
        x11_or(
            self,
            |e| e.namespace = ns.clone(),
            |w| gtk4_layer_shell::LayerShell::set_namespace(w, namespace),
        );
    }

    fn set_layer(&self, layer: Layer) {
        x11_or(
            self,
            |e| e.state.layer = layer,
            |w| gtk4_layer_shell::LayerShell::set_layer(w, layer),
        );
    }

    fn set_anchor(&self, edge: Edge, anchor: bool) {
        x11_or(
            self,
            |e| e.state.anchors[edge_index(edge).0] = anchor,
            |w| gtk4_layer_shell::LayerShell::set_anchor(w, edge, anchor),
        );
    }

    fn set_margin(&self, edge: Edge, margin: i32) {
        x11_or(
            self,
            |e| e.state.margins[edge_index(edge).1] = margin,
            |w| gtk4_layer_shell::LayerShell::set_margin(w, edge, margin),
        );
    }

    fn set_exclusive_zone(&self, zone: i32) {
        x11_or(
            self,
            |e| e.state.exclusive = zone,
            |w| gtk4_layer_shell::LayerShell::set_exclusive_zone(w, zone),
        );
    }

    fn exclusive_zone(&self) -> i32 {
        let win = self.upcast_ref::<gtk4::Window>();
        with_entry(win, |e| e.state.exclusive)
            .unwrap_or_else(|| gtk4_layer_shell::LayerShell::exclusive_zone(win))
    }

    fn set_keyboard_mode(&self, mode: KeyboardMode) {
        x11_or(
            self,
            |e| e.state.keyboard = mode,
            |w| gtk4_layer_shell::LayerShell::set_keyboard_mode(w, mode),
        );
    }

    fn set_monitor(&self, monitor: Option<&gtk4::gdk::Monitor>) {
        // glaze-x11 places layer windows on the primary monitor only.
        x11_or(
            self,
            |_| {},
            |w| gtk4_layer_shell::LayerShell::set_monitor(w, monitor),
        );
    }

    fn keyboard_mode(&self) -> KeyboardMode {
        let win = self.upcast_ref::<gtk4::Window>();
        with_entry(win, |e| e.state.keyboard)
            .unwrap_or_else(|| gtk4_layer_shell::LayerShell::keyboard_mode(win))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn property_matches_what_glaze_x11_reads() {
        let s = XLayer {
            layer: Layer::Top,
            anchors: [false, true, true, true],
            margins: [0, 0, 0, 0],
            exclusive: 48,
            keyboard: KeyboardMode::OnDemand,
        };
        let v: serde_json::Value = serde_json::from_str(&json("glaze-panel", &s)).unwrap();
        assert_eq!(v["namespace"], "glaze-panel");
        assert_eq!(v["anchor"]["bottom"], true);
        assert_eq!(v["anchor"]["top"], false);
        assert_eq!(v["exclusive"], 48);
        assert_eq!(v["keyboard"], "on-demand");
        assert_eq!(v["margin"], serde_json::json!([0, 0, 0, 0]));
    }

    #[test]
    fn margins_use_css_order() {
        assert_eq!(edge_index(Edge::Right), (3, 1));
        assert_eq!(edge_index(Edge::Bottom), (1, 2));
    }
}
