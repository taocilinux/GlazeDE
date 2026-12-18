//! `_GLAZE_LAYER`: glaze-shell's layer-shell request on X11, and EWMH dock
//! struts. Placement and the work area are pure functions so they are tested
//! without an X server.

use glaze_wm::Rect;

/// Stacking band of a layer window, as in wlr-layer-shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Layer {
    Background,
    Bottom,
    #[default]
    Top,
    Overlay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Keyboard {
    #[default]
    None,
    Exclusive,
    OnDemand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Anchor {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

/// What glaze-shell writes into `_GLAZE_LAYER` (JSON, UTF-8).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LayerSpec {
    pub namespace: String,
    pub layer: Layer,
    pub anchor: Anchor,
    /// top, right, bottom, left.
    pub margin: [i32; 4],
    pub exclusive: i32,
    pub keyboard: Keyboard,
}

impl LayerSpec {
    /// Parse the property value. Unknown fields are ignored, missing ones
    /// take the layer-shell defaults.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("");
        let b =
            |a: &serde_json::Value, k: &str| a.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
        let a = v.get("anchor").cloned().unwrap_or_default();
        let mut margin = [0; 4];
        if let Some(m) = v.get("margin").and_then(|m| m.as_array()) {
            for (i, x) in m.iter().take(4).enumerate() {
                margin[i] = x.as_i64().unwrap_or(0) as i32;
            }
        }
        Some(Self {
            namespace: s("namespace").to_owned(),
            layer: match s("layer") {
                "background" => Layer::Background,
                "bottom" => Layer::Bottom,
                "overlay" => Layer::Overlay,
                _ => Layer::Top,
            },
            anchor: Anchor {
                top: b(&a, "top"),
                bottom: b(&a, "bottom"),
                left: b(&a, "left"),
                right: b(&a, "right"),
            },
            margin,
            exclusive: v.get("exclusive").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
            keyboard: match s("keyboard") {
                "exclusive" => Keyboard::Exclusive,
                "on-demand" | "on_demand" => Keyboard::OnDemand,
                _ => Keyboard::None,
            },
        })
    }

    /// Where a window of `size` goes on `output`.
    pub fn place(&self, output: Rect, size: (i32, i32)) -> Rect {
        let [mt, mr, mb, ml] = self.margin;
        let a = self.anchor;
        let w = if a.left && a.right {
            (output.w - ml - mr).max(1)
        } else {
            size.0.max(1)
        };
        let h = if a.top && a.bottom {
            (output.h - mt - mb).max(1)
        } else {
            size.1.max(1)
        };
        let x = match (a.left, a.right) {
            (true, _) => output.x + ml,
            (false, true) => output.x + output.w - w - mr,
            (false, false) => output.x + (output.w - w) / 2,
        };
        let y = match (a.top, a.bottom) {
            (true, _) => output.y + mt,
            (false, true) => output.y + output.h - h - mb,
            (false, false) => output.y + (output.h - h) / 2,
        };
        Rect::new(x, y, w, h)
    }

    /// The edge this window reserves and by how much, like layer-shell: only
    /// when anchored to one edge (alone or spanning its two neighbours).
    pub fn reserve(&self) -> Option<Strut> {
        if self.exclusive <= 0 {
            return None;
        }
        let a = self.anchor;
        let [mt, mr, mb, ml] = self.margin;
        let n = self.exclusive;
        match (a.top, a.bottom, a.left, a.right) {
            (true, false, _, _) if a.left == a.right => Some(Strut {
                top: n + mt,
                ..Strut::default()
            }),
            (false, true, _, _) if a.left == a.right => Some(Strut {
                bottom: n + mb,
                ..Strut::default()
            }),
            (_, _, true, false) if a.top == a.bottom => Some(Strut {
                left: n + ml,
                ..Strut::default()
            }),
            (_, _, false, true) if a.top == a.bottom => Some(Strut {
                right: n + mr,
                ..Strut::default()
            }),
            _ => None,
        }
    }
}

/// Space reserved at each output edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Strut {
    pub left: i32,
    pub right: i32,
    pub top: i32,
    pub bottom: i32,
}

impl Strut {
    /// From `_NET_WM_STRUT(_PARTIAL)` (left, right, top, bottom, ...), which
    /// counts from the screen edges; converted to `output` edges.
    pub fn from_ewmh(v: &[u32], screen: (i32, i32), output: Rect) -> Self {
        let g = |i: usize| v.get(i).copied().unwrap_or(0) as i32;
        Self {
            left: (g(0) - output.x).max(0),
            right: (g(1) - (screen.0 - output.x - output.w)).max(0),
            top: (g(2) - output.y).max(0),
            bottom: (g(3) - (screen.1 - output.y - output.h)).max(0),
        }
    }
}

/// The work area: `output` minus the largest reservation on each edge.
pub fn work_area(output: Rect, struts: &[Strut]) -> Rect {
    let m = struts.iter().fold(Strut::default(), |a, s| Strut {
        left: a.left.max(s.left),
        right: a.right.max(s.right),
        top: a.top.max(s.top),
        bottom: a.bottom.max(s.bottom),
    });
    Rect::new(
        output.x + m.left,
        output.y + m.top,
        (output.w - m.left - m.right).max(1),
        (output.h - m.top - m.bottom).max(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: Rect = Rect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
    };

    fn panel() -> LayerSpec {
        LayerSpec::parse(
            br#"{"namespace":"glaze-panel","layer":"top","anchor":{"bottom":true,"left":true,"right":true},"margin":[0,0,0,0],"exclusive":48,"keyboard":"none"}"#,
        )
        .unwrap()
    }

    #[test]
    fn taskbar_spans_the_bottom_and_reserves_it() {
        let p = panel();
        assert_eq!(p.namespace, "glaze-panel");
        assert_eq!(p.place(OUT, (300, 48)), Rect::new(0, 1032, 1920, 48));
        assert_eq!(
            p.reserve(),
            Some(Strut {
                bottom: 48,
                ..Strut::default()
            })
        );
        assert_eq!(
            work_area(OUT, &[p.reserve().unwrap()]),
            Rect::new(0, 0, 1920, 1032)
        );
    }

    #[test]
    fn corner_menu_has_no_reservation() {
        let m = LayerSpec::parse(
            br#"{"namespace":"glaze-start","anchor":{"bottom":true,"left":true},"margin":[0,0,56,8],"keyboard":"exclusive"}"#,
        )
        .unwrap();
        assert_eq!(m.layer, Layer::Top);
        assert_eq!(m.keyboard, Keyboard::Exclusive);
        assert_eq!(
            m.place(OUT, (600, 700)),
            Rect::new(8, 1080 - 700 - 56, 600, 700)
        );
        assert_eq!(m.reserve(), None);
    }

    #[test]
    fn unanchored_is_centred() {
        let s = LayerSpec::parse(br#"{"namespace":"osd","layer":"overlay"}"#).unwrap();
        assert_eq!(s.place(OUT, (200, 100)), Rect::new(860, 490, 200, 100));
        assert!(LayerSpec::parse(b"not json").is_none());
    }

    #[test]
    fn ewmh_struts_are_per_output() {
        // A 48 px bottom panel on the left monitor of a 3840x1080 screen.
        let out = Rect::new(0, 0, 1920, 1080);
        let s = Strut::from_ewmh(&[0, 0, 0, 48], (3840, 1080), out);
        assert_eq!(s.bottom, 48);
        assert_eq!(work_area(out, &[s]).h, 1032);
    }
}
