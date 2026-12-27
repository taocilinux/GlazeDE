//! Settings-window CSS, generated from the Glaze design tokens.
//!
//! The `@define-color glaze_*` header and the shared Glaze rules come from
//! `ThemeTokens::to_gtk_css_with`; this module adds the settings layout
//! (sidebar, paper cards, rows) and restyles the stock GTK controls in the
//! flat cut-paper language: hairline warm strokes, small radii, no blur, no
//! gradients, terracotta accent fills. Every colour is a `@glaze_*` role and
//! every size, radius, stroke, font and duration comes from the tokens, so
//! Clay/Celadon, light/dark and user overrides all reach this window.
//!
//! Pointer states follow macOS: controls with an edge do not react to hover,
//! only borderless toolbar buttons do. A press shows at once and fades out on
//! release. Whatever is picked (sidebar row, menu item, search result) is a
//! solid accent fill, which turns grey while the window is inactive.

use glaze_design::{Color, ColorScheme, CssOptions, ThemeTokens};

/// Inputs that change the CSS besides the tokens.
#[derive(Debug, Clone, PartialEq)]
pub struct StyleInputs {
    pub reduced_motion: bool,
    /// Multiplier on durations (1 / motion.speed, x0.65 for snappy).
    pub duration_scale: f64,
    pub reduced_effects: bool,
}

/// Opacity of the keyboard focus ring over the surface below it.
const RING_ALPHA: f32 = 0.85;

fn px(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    if (r - r.round()).abs() < 1e-9 {
        format!("{}px", r.round() as i64)
    } else {
        format!("{r}px")
    }
}

/// How far each surface is mixed from the canvas towards the ink.
fn lifts(t: &ThemeTokens) -> [f32; 3] {
    if t.scheme == ColorScheme::Light {
        return [0.0, 0.035, 0.0];
    }
    // A near-black canvas swallows the edges between groups, so lift it a
    // little. Pure black is the OLED setting and stays black.
    let c = t.palette.canvas.to_rgb();
    let sum = u32::from(c.r) + u32::from(c.g) + u32::from(c.b);
    let base = if (1..60).contains(&sum) { 0.055 } else { 0.0 };
    [base, base + 0.03, base + 0.06]
}

/// The accent for page icons, moved towards the ink until it is easy to see on
/// every ground, also in a selected row. A user can pick any accent.
pub fn icon_accent(t: &ThemeTokens) -> Color {
    let p = &t.palette;
    let under = lifts(t).map(|l| p.canvas.mix(p.ink, l).mix(p.ink, 0.13));
    (0..10)
        .map(|k| p.accent.mix(p.ink, k as f32 / 10.0))
        .find(|c| under.iter().all(|u| c.contrast_ratio(*u) >= 3.0))
        .unwrap_or(p.ink)
}

/// The window's three surfaces, as CSS colours.
struct Grounds {
    ground: String,
    sidebar: String,
    sheet: String,
    float: String,
}

impl Grounds {
    fn of(t: &ThemeTokens) -> Grounds {
        let mix = |k: f32| format!("mix(@glaze_canvas, @glaze_ink, {k})");
        let [ground, sidebar, sheet] = lifts(t);
        Grounds {
            ground: mix(ground),
            sidebar: mix(sidebar),
            sheet: if t.scheme == ColorScheme::Light {
                "@glaze_surface_raised".into()
            } else {
                mix(sheet)
            },
            float: if t.scheme == ColorScheme::Light {
                "@glaze_surface_raised".into()
            } else {
                mix(sheet + 0.035)
            },
        }
    }
}

pub fn css(t: &ThemeTokens, s: &StyleInputs) -> String {
    let mut out = t.to_gtk_css_with(CssOptions {
        reduced_motion: s.reduced_motion,
        focus_rings: true,
        duration_scale: s.duration_scale,
        reduced_effects: s.reduced_effects,
        texture_url: None,
    });
    let m = &t.metrics;
    let ty = &t.typography;
    let scale = if s.reduced_motion {
        0.0
    } else {
        s.duration_scale.clamp(0.0, 8.0)
    };
    let dur = |ms: u32| ((ms as f64) * scale).round() as u32;
    let micro = dur(m.motion_micro_ms);
    let menu = dur(m.motion_menu_ms);
    let ease = "cubic-bezier(0.2, 0, 0, 1)";
    let sw = px(m.stroke_width.max(0.0));
    // Controls keep a visible edge even when the user sets stroke weight 0.
    let swc = px(m.stroke_width.max(1.0));
    let r = m.control_radius;
    let cr = m.menu_radius;
    let h = m.control_height.max(24);
    let fs = m.font_size_pt + 0.75;
    let small = (m.font_size_pt - 0.5).max(7.0);
    let ui = t.ui_font_stack();
    let display = t.display_font_stack();
    let effects = !s.reduced_effects;
    let shadow = if effects && !t.shadows.popover.is_none() {
        format!(
            "{}px {}px 0 0 {}",
            t.shadows.popover.x,
            t.shadows.popover.y,
            t.shadows.color(&t.palette).to_css()
        )
    } else {
        "none".into()
    };
    let raised = if effects {
        "0 1px 0 0 alpha(@glaze_border, 0.9)".to_string()
    } else {
        "none".to_string()
    };
    let sunken = "inset 0 1px 0 0 alpha(@glaze_ink, 0.10)";

    // The picked segment has to lift off its track in both schemes.
    let pill = if t.scheme == ColorScheme::Dark {
        "mix(@glaze_surface_raised, @glaze_ink, 0.24)"
    } else {
        "@glaze_surface_raised"
    };
    // One pressed tone for every neutral control: darker paper in light,
    // lighter in dark.
    let pressed = "mix(@glaze_surface, @glaze_ink, 0.16)";
    let knob = "border: 1px solid alpha(black, 0.18); background-color: white; background-image: none; box-shadow: none;";

    out.push_str(&format!(
        r#"
/* ---- glaze-settings ---------------------------------------------------- */
window.fs-window, window.fs-dialog {{
  background-color: @glaze_canvas;
  color: @glaze_text_primary;
  font-family: {ui};
  font-size: {fs:.2}pt;
}}
window.fs-window > .fs-body {{ background-color: @glaze_canvas; border-radius: inherit; }}
headerbar.fs-headerbar, headerbar.fs-headerbar:backdrop {{
  background: none; color: @glaze_text_primary; border: none; box-shadow: none;
  min-height: 48px; padding: 0 10px 0 0;
}}
headerbar.fs-headerbar .fs-page-title {{ margin-left: 24px; }}
headerbar.fs-headerbar .fs-wincontrols {{ margin-left: 8px; }}
.fs-sidebar .fs-wincontrols {{ margin: 11px 12px 0; }}
headerbar.fs-headerbar windowcontrols button, .fs-window .fs-wincontrols button.fs-wincontrol {{
  min-width: 26px; min-height: 26px; padding: 0; margin: 0 1px;
  border: none; background: none; box-shadow: none; border-radius: {r}px; color: @glaze_ink;
}}
headerbar.fs-headerbar windowcontrols button:hover, .fs-window .fs-wincontrols button.fs-wincontrol:hover {{ background-color: alpha(@glaze_ink, 0.08); }}
headerbar.fs-headerbar windowcontrols button:active, .fs-window .fs-wincontrols button.fs-wincontrol:active {{ background-color: alpha(@glaze_ink, 0.18); }}
headerbar.fs-headerbar windowcontrols button.close:hover, .fs-window .fs-wincontrols button.fs-wincontrol.close:hover {{ background-color: @glaze_accent; color: @glaze_accent_text; }}
headerbar.fs-headerbar windowcontrols button.close:active, .fs-window .fs-wincontrols button.fs-wincontrol.close:active {{ background-color: shade(@glaze_accent, 0.86); }}
.fs-window:backdrop headerbar.fs-headerbar .fs-page-title, .fs-window:backdrop headerbar.fs-headerbar image {{ opacity: 0.6; }}

/* Sidebar */
.fs-sidebar {{
  background-color: @glaze_panel;
  border-right: {sw} solid @glaze_border;
}}
list.fs-nav {{ background: none; }}
list.fs-nav > row.fs-nav-heading {{ min-height: 10px; background: none; box-shadow: none; }}
list.fs-nav > row {{
  background: none; margin: 1px 8px; padding: 0; border-radius: {r}px; min-height: 30px;
}}
list.fs-nav > row > box {{ padding: 5px 10px; }}
list.fs-nav > row:hover {{ background: none; }}
list.fs-nav > row.fs-dim {{ opacity: 0.45; }}
.fs-nav-count {{
  background-color: @glaze_accent_soft; color: @glaze_accent_soft_text; border-radius: 8px;
  padding: 0 6px; font-size: {small:.2}pt; font-weight: 600;
}}

/* A page's icon: white glyph on one of Glaze's pigments. */

/* Picked rows. No transition: the highlight moves with the click. */
list.fs-nav > row:selected, list.fs-results > row:selected {{
  background: @glaze_accent; color: @glaze_accent_text; box-shadow: none; transition: none;
}}
list.fs-nav > row:selected label, list.fs-results > row:selected label {{ color: @glaze_accent_text; }}
list.fs-nav > row:selected .fs-nav-count {{ background-color: alpha(@glaze_accent_text, 0.18); }}
.fs-window:backdrop list.fs-nav > row:selected, .fs-window:backdrop list.fs-results > row:selected {{
  background: alpha(@glaze_ink, 0.14); color: @glaze_text_primary;
}}
.fs-window:backdrop list.fs-nav > row:selected label, .fs-window:backdrop list.fs-results > row:selected label {{ color: @glaze_text_primary; }}

/* Search */
.fs-search {{
  background-color: @glaze_surface; border: {sw} solid @glaze_border; border-radius: {r}px;
  min-height: 30px; margin: 12px 10px 4px 10px;
  transition: border-color {micro}ms {ease}, box-shadow {micro}ms {ease};
}}
.fs-search:focus-within {{ border-color: @glaze_focus; box-shadow: 0 0 0 3px {ring}; }}
.fs-search > text {{ padding: 0 6px; }}
.fs-search image {{ color: @glaze_text_secondary; }}

/* Pages */
.fs-page {{ margin: 16px 20px 24px; }}
.fs-desktop-preview {{
  border: {swc} solid @glaze_border; border-radius: {cr}px;
}}
.fs-page-title {{ font-family: {display}; font-weight: 400; font-size: {pt:.2}pt; }}
.fs-card {{
  background-color: @glaze_surface_raised;
  border: {sw} solid @glaze_border;
  border-radius: {cr}px;
}}
.fs-card-head {{ padding: 9px 16px 5px; }}
.fs-card-title {{ font-family: {ui}; font-weight: 600; font-size: {fs:.2}pt; }}
.fs-card-note {{ color: @glaze_text_secondary; font-size: {small:.2}pt; }}
.fs-advanced > box > title {{ padding: 6px 4px; color: @glaze_text_secondary; font-family: {ui}; font-weight: 400; font-size: {fs:.2}pt; }}
.fs-advanced > box > title > expander {{ margin-right: 6px; }}
.fs-advanced > box > title:active {{ color: @glaze_text_primary; }}
.fs-card .fs-advanced > box > title {{ padding: 8px 0; }}
.fs-sep {{ background-color: alpha(@glaze_border, 0.7); min-height: {sw}; margin: 0 16px; }}
.fs-row {{ padding: 6px 16px; min-height: 30px; transition: background-color {menu}ms {ease}; border-radius: {cr}px; }}
.fs-row.fs-flash {{ background-color: @glaze_accent_soft; }}
.fs-row-title {{ color: @glaze_text_primary; }}
.fs-row-sub {{ color: @glaze_text_secondary; font-size: {small:.2}pt; }}
.fs-row:disabled .fs-row-title {{ color: @glaze_text_secondary; }}
.fs-error {{ color: @glaze_danger; font-size: {small:.2}pt; }}
.fs-warn {{ color: @glaze_warning; font-size: {small:.2}pt; }}
.fs-ok {{ color: @glaze_success; font-size: {small:.2}pt; }}
.fs-badge {{
  background-color: @glaze_surface_sunken; color: @glaze_text_secondary; border: {sw} solid @glaze_border;
  border-radius: 8px; padding: 0 6px; font-size: {tiny:.2}pt;
}}
.fs-value {{ color: @glaze_text_secondary; font-feature-settings: "tnum"; min-width: 44px; }}
.fs-keycap {{
  background-color: @glaze_surface; border: {sw} solid @glaze_border; border-radius: {rs}px;
  box-shadow: 0 1px 0 0 @glaze_border; padding: 1px 6px; font-size: {small:.2}pt; font-weight: 500;
}}
.fs-mono {{ font-family: {mono}; font-size: {small:.2}pt; color: @glaze_text_secondary; }}
.fs-empty {{ padding: 26px 24px; }}
.fs-empty-title {{ font-family: {ui}; font-weight: 600; font-size: {ct:.2}pt; }}
.fs-banner {{
  background-color: alpha(@glaze_danger, 0.10); border: {sw} solid alpha(@glaze_danger, 0.55);
  border-radius: {cr}px; padding: 10px 14px; margin: 14px 32px 0 32px;
}}
.fs-banner label {{ color: @glaze_text_primary; }}
.fs-result-crumb {{ color: @glaze_text_secondary; font-size: {small:.2}pt; }}
list.fs-results {{ background: none; }}
list.fs-results > row {{ border-radius: {r}px; padding: 8px 12px; margin: 1px 0; }}
list.fs-results > row:hover {{ background: none; }}
list.fs-plain {{ background: none; }}
list.fs-plain > row {{ padding: 0; border-radius: {r}px; }}
list.fs-plain > row:hover {{ background: none; }}
list.fs-plain > row.fs-drop-target {{ box-shadow: inset 0 2px 0 0 @glaze_accent; }}
list.fs-plain > row.fs-hidden-item label.fs-row-title {{ color: @glaze_text_secondary; }}

/* Toast */
.fs-toast {{
  background-color: @glaze_surface_raised; border: {sw} solid @glaze_border; border-radius: {cr}px;
  box-shadow: {shadow}; padding: 6px 6px 6px 14px; margin: 0 0 18px 0;
}}
.fs-toast.fs-toast-error {{ border-color: @glaze_danger; }}

/* Controls ------------------------------------------------------------- */
/* The base rules stay at one class of weight, so every special button below
   can replace them. Do not add :not() here. */
button.fs-btn, .fs-page button, window.fs-dialog button {{
  min-height: {h}px; padding: 0 12px; border-radius: {r}px;
  background-color: @glaze_surface; background-image: none; color: @glaze_text_primary;
  border: {sw} solid @glaze_control_border; box-shadow: {raised}; text-shadow: none;
  transition: background-color {micro}ms {ease}, border-color {micro}ms {ease}, box-shadow {micro}ms {ease};
}}
button.fs-btn:hover, .fs-page button:hover, window.fs-dialog button:hover {{ background-color: @glaze_surface; }}
button.fs-btn:active, .fs-page button:active, window.fs-dialog button:active, .fs-page button:checked {{
  background-color: {pressed}; box-shadow: {sunken}; transition: none;
}}
button.fs-btn:disabled, .fs-page button:disabled, window.fs-dialog button:disabled {{ opacity: 0.45; box-shadow: none; }}
.fs-page button.fs-theme-option {{ min-height: 34px; }}
.fs-page button.fs-theme-option.fs-selected {{
  background-color: @glaze_accent_soft; color: @glaze_accent_soft_text;
  border-color: @glaze_focus; box-shadow: none;
}}
.fs-page .fs-colour-picker button {{ border: {swc} solid mix(@glaze_border, @glaze_ink, 0.48); }}
.fs-page .fs-colour-picker button:active {{ opacity: 0.75; }}

/* Borderless buttons: the only ones with a hover. */
headerbar.fs-headerbar button.fs-btn, .fs-page button.fs-ghost {{
  background-color: transparent; border-color: transparent; box-shadow: none;
}}
headerbar.fs-headerbar button.fs-btn {{ padding: 0 9px; }}
.fs-page button.fs-icon-btn {{ min-width: {h}px; padding: 0; }}
headerbar.fs-headerbar button.fs-btn:hover, .fs-page button.fs-ghost:hover {{ background-color: alpha(@glaze_ink, 0.08); }}
headerbar.fs-headerbar button.fs-btn:active, .fs-page button.fs-ghost:active {{ background-color: alpha(@glaze_ink, 0.18); box-shadow: none; }}

.fs-page button.fs-primary, window.fs-dialog button.fs-primary {{
  background-color: @glaze_accent; color: @glaze_accent_text; border-color: shade(@glaze_accent, 0.85);
}}
button.fs-primary label {{ color: @glaze_accent_text; }}
.fs-page button.fs-primary:active, window.fs-dialog button.fs-primary:active {{ background-color: shade(@glaze_accent, 0.86); }}
button.fs-danger, .fs-page button.fs-danger, window.fs-dialog button.fs-danger {{ color: @glaze_danger; }}
window.fs-dialog button.fs-danger.fs-primary {{ background-color: @glaze_danger; color: @glaze_canvas; border-color: @glaze_danger; }}
window.fs-dialog button.fs-danger.fs-primary:active {{ background-color: shade(@glaze_danger, 0.86); }}
window.fs-dialog button.fs-danger.fs-primary label {{ color: @glaze_canvas; }}
.fs-page button.fs-link {{ background: none; border: none; box-shadow: none; padding: 0 4px; min-height: 0; color: @glaze_focus; }}
.fs-page button.fs-link:hover label {{ text-decoration: underline; }}
.fs-page button.fs-link:active {{ opacity: 0.6; }}

/* Segmented control: a quiet track, only the picked segment is drawn. */
.fs-segmented {{
  background-color: alpha(@glaze_ink, 0.08); border: none; border-radius: {r}px; padding: 2px;
  box-shadow: {track};
}}
.fs-page .fs-segmented > button {{
  min-height: {seg}px; padding: 0 12px; border: {sw} solid transparent; background-color: transparent;
  box-shadow: none; border-radius: {rs}px; color: @glaze_text_primary;
}}
.fs-page .fs-segmented > button:active {{ background-color: alpha(@glaze_ink, 0.10); }}
.fs-page .fs-segmented > button:checked {{
  background-color: {pill}; border-color: @glaze_border; box-shadow: {raised};
  transition: background-color {micro}ms {ease}, border-color {micro}ms {ease};
}}

/* Switch: the knob slides, a press dims the track. */
switch {{
  background-color: @glaze_surface_sunken; border: {swc} solid mix(@glaze_border, @glaze_ink, 0.35); border-radius: 11px;
  min-width: 38px; min-height: 20px; padding: 0; box-shadow: {sunken}; color: transparent;
  transition: background-color {menu}ms {ease}, border-color {menu}ms {ease};
}}
switch:checked {{ background-color: @glaze_accent; border-color: shade(@glaze_accent, 0.85); }}
switch > slider {{
  min-width: 16px; min-height: 16px; margin: 1px; border-radius: 9px; {knob}
  transition: all {menu}ms {ease};
}}
switch:active > slider {{ background-color: shade(white, 0.90); }}
switch image {{ color: transparent; }}
switch:disabled {{ opacity: 0.5; }}

/* Slider */
scale {{ padding: 8px 6px; min-width: 180px; }}
scale > trough {{
  background-color: @glaze_surface_sunken; border: {sw} solid @glaze_border; border-radius: 3px;
  min-height: 4px; box-shadow: none;
}}
scale > trough > highlight {{ background-color: @glaze_accent; border-radius: 3px; min-height: 4px; min-width: 0; margin: 0; border: none; }}
scale > trough > slider {{
  min-width: 18px; min-height: 18px; margin: -8px; border-radius: 10px; {knob}
  transition: background-color {micro}ms {ease};
}}
scale > trough > slider:active, scale.dragging > trough > slider {{ background-color: shade(white, 0.90); transition: none; }}
scale > marks.bottom label {{ color: @glaze_text_secondary; font-size: {tiny:.2}pt; }}
scale > marks indicator {{ background-color: @glaze_border; min-height: 4px; min-width: 1px; }}

/* Entries, spins, dropdowns */
entry, spinbutton {{
  min-height: {h}px; border-radius: {r}px; background-color: @glaze_surface; color: @glaze_text_primary;
  border: {sw} solid @glaze_border; box-shadow: {sunken}; background-image: none; padding: 0 8px;
  transition: border-color {micro}ms {ease}, box-shadow {micro}ms {ease};
}}
entry:focus-within, spinbutton:focus-within {{ border-color: @glaze_focus; box-shadow: 0 0 0 3px {ring}; outline: none; }}
entry.error, spinbutton.error {{ border-color: @glaze_danger; box-shadow: 0 0 0 1px @glaze_danger; color: @glaze_text_primary; }}
entry selection, spinbutton selection {{ background-color: @glaze_accent_soft; color: @glaze_accent_soft_text; }}
spinbutton {{ padding: 0; }}
spinbutton > text {{ padding: 0 6px; min-width: 40px; }}
.fs-page spinbutton > button {{
  border: none; border-left: {sw} solid @glaze_border; border-radius: 0; box-shadow: none;
  background-color: transparent; min-width: 24px; padding: 0; color: @glaze_ink;
}}
.fs-page spinbutton > button:active {{ background-color: alpha(@glaze_ink, 0.18); }}
dropdown > button {{ min-width: 160px; }}
.fs-page dropdown.fs-keyboard-layout > button:not(:disabled):not(:focus-visible),
entry.fs-keyboard-test:not(:focus-within) {{ border-color: @glaze_text_secondary; }}
dropdown.fs-keyboard-layout popover label, dropdown.fs-keyboard-layout popover entry {{
  font-family: {ui}; font-size: {fs:.2}pt;
}}
dropdown > button > box > stack > row.activatable {{ background: none; }}
popover.menu > contents, dropdown popover > contents, popover.background > contents {{
  background-color: @glaze_surface_raised; border: {sw} solid @glaze_border; border-radius: {cr}px;
  box-shadow: {shadow}; padding: 4px; color: @glaze_text_primary;
}}
popover > arrow {{ background: none; border: none; }}
/* Menus: the row under the pointer is the selected one, filled with the accent. */
popover listview, popover list, popover scrolledwindow {{ background: none; margin: 0; padding: 0; border: none; }}
popover listview > row image {{ margin-left: 8px; }}
popover listview > row, popover list > row {{ border-radius: {rs}px; padding: 4px 8px; min-height: 24px; transition: none; }}
popover listview > row:hover, popover list > row:hover {{ background: none; }}
popover listview > row:selected, popover list > row:selected {{ background: @glaze_accent; color: @glaze_accent_text; }}
popover listview > row:selected label, popover list > row:selected label {{ color: @glaze_accent_text; }}
checkbutton {{ padding: 2px; }}
checkbutton > check {{
  min-width: 15px; min-height: 15px; border-radius: {rs}px; border: {swc} solid @glaze_ink;
  background-color: @glaze_surface; background-image: none; box-shadow: none; color: @glaze_accent_text;
  transition: background-color {micro}ms {ease};
}}
checkbutton:active > check {{ background-color: {pressed}; transition: none; }}
checkbutton > check:checked {{ background-color: @glaze_accent; border-color: shade(@glaze_accent, 0.8); }}
checkbutton:active > check:checked {{ background-color: shade(@glaze_accent, 0.86); }}

/* Battery */
levelbar trough {{ background-color: alpha(@glaze_ink, 0.12); border: none; border-radius: 4px; padding: 0; min-height: 8px; }}
levelbar block {{ min-height: 8px; border: none; border-radius: 4px; }}
levelbar block.filled {{ background-color: @glaze_accent; }}
levelbar block.empty {{ background-color: transparent; }}

/* Tiles: theme, wallpaper, swatches */
.fs-page button.fs-tile {{
  padding: 7px 0; border-radius: {cr}px; background-color: transparent; border-color: transparent; box-shadow: none;
}}
.fs-page button.fs-tile:active .fs-thumb-frame {{ opacity: 0.75; }}
.fs-page button.fs-tile.fs-selected .fs-thumb-frame {{ box-shadow: 0 0 0 3px @glaze_accent; }}
button.fs-tile picture, button.fs-tile .fs-thumb {{ border-radius: {rs}px; }}
flowbox.fs-tiles > flowboxchild {{ padding: 4px 0; border-radius: {cr}px; }}
flowbox.fs-tiles > flowboxchild:selected {{ background: none; }}
.fs-tile-title {{ font-weight: 600; }}
.fs-tile-sub {{ color: @glaze_text_secondary; font-size: {small:.2}pt; }}
.fs-page button.fs-swatch {{
  min-width: 22px; min-height: 22px; padding: 0; border-radius: 12px; border: 1px solid alpha(@glaze_ink, 0.35);
  box-shadow: none; transition: box-shadow {micro}ms {ease};
}}
.fs-page button.fs-swatch:active {{ opacity: 0.75; }}
.fs-page button.fs-swatch.fs-selected {{ outline: 2px solid @glaze_ink; outline-offset: 2px; }}
.fs-page button.fs-swatch.fs-selected:focus-visible {{ outline-color: @glaze_focus; outline-width: 3px; }}
.fs-thumb-frame {{ border: {sw} solid @glaze_border; border-radius: {rs}px; background-color: @glaze_surface_sunken; }}
/* Login screen: a distribution greeter without a background is black. */
.fs-thumb-frame.fs-thumb-black {{ background-color: rgb(0,0,0); }}
/* Miniature of LightDM GTK greeter's default look: dark top bar, white box. */
.fs-greeter-bar {{ background-color: rgb(46,46,46); min-height: 4px; }}
.fs-login-preview {{ background: rgb(42,39,38); border-radius: 8px; padding: 10px 16px; }}
.fs-greeter-box {{ background-color: rgb(255,255,255); border-radius: 2px; padding: 5px 6px; }}
.fs-greeter-avatar {{ background-color: rgb(223,230,240); border-radius: 999px; min-width: 12px; min-height: 12px; }}
.fs-greeter-field {{ border: 1px solid rgb(53,132,228); border-radius: 1px; min-width: 26px; min-height: 4px; }}
.fs-greeter-user {{ background-color: rgb(236,236,236); border-radius: 1px; min-width: 26px; min-height: 4px; }}

/* Scrollbars: thin ink rails */
scrollbar {{ background: none; border: none; }}
scrollbar slider {{ margin: 0; background-color: alpha(@glaze_ink, 0.28); min-width: 5px; min-height: 5px; border-radius: 3px; border: none; }}
scrollbar slider:hover {{ background-color: alpha(@glaze_ink, 0.45); }}

/* Dialogs */
window.fs-dialog .fs-dialog-title {{ font-family: {ui}; font-weight: 600; font-size: {ct:.2}pt; }}
window.fs-dialog .fs-dialog-card {{ padding: 18px 20px 14px 20px; }}
.fs-preview-box {{ border: {sw} solid @glaze_border; border-radius: {rs}px; background-color: @glaze_surface_sunken; }}
/* GTK4 sets :focus-visible on every ancestor of the focus widget, so ring
   only the focused widget itself; entries show focus with their border. */
*:focus-visible {{ outline: none; }}
*:focus:focus-visible {{ outline: 3px solid {ring}; outline-offset: 1px; }}
/* The accent fill already marks the row the keyboard is on. */
list.fs-nav > row:selected:focus:focus-visible, list.fs-results > row:selected:focus:focus-visible {{ outline: none; }}
/* An expander's ring belongs on its title; GTK draws its own there too. */
.fs-advanced:focus:focus-visible {{ outline: none; }}
.fs-advanced:focus:focus-visible > box > title {{ outline: 3px solid {ring}; outline-offset: -2px; border-radius: {r}px; }}
text:focus:focus-visible, entry *:focus:focus-visible, spinbutton *:focus:focus-visible {{ outline: none; }}
"#,
        pt = ty.clock_size_pt + 9.0,
        ct = ty.clock_size_pt + 2.25,
        tiny = (small - 0.5).max(6.5),
        rs = (r - 1).max(0),
        seg = (h - 6).max(18),
        mono = t.typography.mono_stack(),
        // Wide and translucent like the macOS ring, and still 3:1 or more
        // on every surface (see the tests).
        ring = format!("alpha(@glaze_focus, {})", RING_ALPHA),
        track = "none",
    ));
    {
        let g = Grounds::of(t);
        let (radius, inner, pill_r) = if r == 0 { (0, 0, 0) } else { (10, 6, 5) };
        // A pop-up button's two small arrows. GTK has no such icon of its own.
        let arrows = format!(
            "url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='64' height='64' viewBox='0 0 16 16'%3E%3Cpath d='M5 6.5 8 3.5l3 3M5 9.5l3 3 3-3' fill='none' stroke='{}' stroke-width='1.4' stroke-linecap='round' stroke-linejoin='round'/%3E%3C/svg%3E\")",
            t.palette.ink.to_rgb().to_hex().replace('#', "%23")
        );
        out.push_str(&format!(
            r#"
/* Flat sheets on a calm ground: no outlines around groups or controls. */
window.fs-window > .fs-body {{ background-color: {ground}; }}
.fs-window .fs-sidebar {{ background-color: {sidebar}; border-right: 1px solid alpha(@glaze_ink, 0.09); }}
.fs-window .fs-search {{ margin: 10px 10px 8px; min-height: 28px; border: none; border-radius: {inner}px; background: alpha(@glaze_ink, 0.08); }}
.fs-window headerbar .fs-search {{ margin: 0 0 0 12px; }}
.fs-window list.fs-nav > row:not(.fs-nav-heading) {{ margin: 0 10px; border-radius: {inner}px; min-height: 32px; }}
.fs-window .fs-narrow list.fs-nav {{ margin-top: 12px; }}
.fs-window .fs-narrow list.fs-nav > row > box {{ padding: 0 9px; }}
.fs-window .fs-lock-preview {{ border-radius: {radius}px; }}
.fs-window .fs-desktop-preview {{ margin: 6px 0; }}
.fs-window list.fs-nav > row > box {{ padding: 0 8px; }}
.fs-window list.fs-nav > row:selected {{ background: alpha(@glaze_ink, 0.13); }}
.fs-window list.fs-nav > row:selected label {{ color: @glaze_text_primary; font-weight: 600; }}
.fs-window list.fs-nav > row:selected .fs-nav-count {{ background-color: @glaze_accent_soft; color: @glaze_accent_soft_text; }}
.fs-window:backdrop list.fs-nav > row:selected {{ background: alpha(@glaze_ink, 0.08); }}

.fs-window .fs-page {{ margin: 6px 24px 28px; }}
.fs-window .fs-page-title {{ font-family: {ui}; font-size: {title:.2}pt; font-weight: 700; }}
.fs-window .fs-card, .fs-window list.fs-results {{ background: {sheet}; border: none; border-radius: {radius}px; box-shadow: 0 0 0 1px alpha(@glaze_ink, 0.05); }}
.fs-window .fs-card-head {{ padding: 0 12px 7px; }}
.fs-window .fs-card-title {{ font-weight: 700; }}
.fs-window .fs-section {{ margin: 0 12px -13px; font-weight: 700; font-size: {fs:.2}pt; }}
.fs-window .fs-sep {{ background: alpha(@glaze_ink, 0.10); min-height: 1px; margin: 0 12px; }}
.fs-window .fs-row {{ min-height: 32px; padding: 5px 12px; border-radius: {radius}px; }}
.fs-window .fs-advanced > box > title {{ font-family: {ui}; font-size: {fs:.2}pt; padding: 4px 12px; }}
.fs-window list.fs-results {{ padding: 4px; }}

/* Buttons are fills, not outlines. */
.fs-window button.fs-btn, .fs-window .fs-page button {{ min-height: 26px; padding: 0 12px; border-color: transparent; border-radius: {inner}px; background-color: alpha(@glaze_ink, 0.10); box-shadow: none; }}
.fs-window button.fs-btn:hover, .fs-window .fs-page button:hover {{ background-color: alpha(@glaze_ink, 0.10); }}
.fs-window button.fs-btn:active, .fs-window .fs-page button:active {{ background-color: alpha(@glaze_ink, 0.20); box-shadow: none; }}
.fs-window headerbar.fs-headerbar button.fs-btn, .fs-window .fs-page button.fs-ghost {{ background-color: transparent; }}
.fs-window headerbar.fs-headerbar button.fs-btn:hover, .fs-window .fs-page button.fs-ghost:hover {{ background-color: alpha(@glaze_ink, 0.08); }}
.fs-window headerbar.fs-headerbar button.fs-btn:active, .fs-window .fs-page button.fs-ghost:active {{ background-color: alpha(@glaze_ink, 0.18); }}
.fs-window .fs-page button.fs-primary {{ background-color: @glaze_accent; }}
.fs-window .fs-page button.fs-primary:active {{ background-color: shade(@glaze_accent, 0.86); }}
.fs-window .fs-page button.fs-link, .fs-window .fs-page button.fs-tile, .fs-window .fs-page button.fs-tile:hover, .fs-window .fs-page button.fs-tile:active {{ background-color: transparent; }}
.fs-window .fs-page spinbutton > button, .fs-window .fs-page spinbutton > button:hover {{ background-color: transparent; border-radius: 0; padding: 0; }}
.fs-window .fs-page button.fs-swatch {{ min-height: 18px; min-width: 18px; padding: 0; border-radius: 12px; border-color: alpha(@glaze_ink, 0.22); }}
.fs-window .fs-page button.fs-icon-btn {{ min-width: 26px; padding: 0; }}
.fs-window .fs-keycap {{ background: alpha(@glaze_ink, 0.09); border: none; box-shadow: none; border-radius: {pill_r}px; padding: 2px 7px; }}
.fs-window .fs-badge {{ background: alpha(@glaze_ink, 0.09); border: none; }}

/* Pop-up buttons: the value, then a small arrow tile. The fill comes on hover. */
.fs-window .fs-page dropdown > button {{ min-width: 0; min-height: 26px; padding: 0 4px 0 8px; margin-right: -4px; border-color: transparent; border-radius: {inner}px; background: none; box-shadow: none; }}
.fs-window .fs-page dropdown > button:hover {{ background: alpha(@glaze_ink, 0.07); }}
.fs-window .fs-page dropdown > button:active, .fs-window .fs-page dropdown > button:checked {{ background: alpha(@glaze_ink, 0.14); }}
.fs-window .fs-page dropdown > button > box {{ border-spacing: 8px; }}
.fs-window .fs-page dropdown > button > box > arrow {{
  -gtk-icon-source: {arrows}; -gtk-icon-size: 14px; color: @glaze_text_primary;
  min-width: 18px; min-height: 18px; margin: 4px 0; border-radius: {pill_r}px; background-color: alpha(@glaze_ink, 0.12);
}}

/* Segments: the picked one is a raised pill on a quiet track. */
.fs-window .fs-segmented {{ background-color: alpha(@glaze_ink, 0.09); border-radius: {inner}px; padding: 2px; }}
.fs-window .fs-page .fs-segmented > button {{ min-height: 22px; border: none; border-radius: {pill_r}px; background-color: transparent; }}
.fs-window .fs-page .fs-segmented > button:active {{ background-color: alpha(@glaze_ink, 0.08); }}
.fs-window .fs-page .fs-segmented > button:checked {{ background-color: {pill}; box-shadow: 0 0 0 1px alpha(@glaze_ink, 0.06); }}

.fs-window .fs-page switch {{ min-width: 36px; min-height: 20px; border: none; border-radius: 10px; box-shadow: none; background: alpha(@glaze_ink, 0.22); }}
.fs-window .fs-page switch:checked {{ background: @glaze_accent; }}
.fs-window .fs-page switch:active {{ background: alpha(@glaze_ink, 0.32); }}
.fs-window .fs-page switch:checked:active {{ background: shade(@glaze_accent, 0.88); }}
.fs-window .fs-page switch slider {{ min-width: 16px; min-height: 16px; margin: 2px; border: none; box-shadow: 0 0 0 1px alpha(black, 0.10); }}
.fs-window .fs-page scale > trough {{ border: none; background-color: alpha(@glaze_ink, 0.16); }}
.fs-window .fs-page entry, .fs-window .fs-page spinbutton {{ min-height: 26px; border-radius: {inner}px; }}

/* Menus and dialogs float above the sheets. */
.fs-window popover > contents {{ background-color: {float}; border: none; border-radius: {menu_r}px; box-shadow: 0 0 0 1px alpha(@glaze_ink, 0.16); font-family: {ui}; font-size: {fs:.2}pt; }}
.fs-window popover listview > row {{ border-radius: {pill_r}px; }}
window.fs-dialog {{ background-color: {sheet}; }}
window.fs-dialog button {{ min-height: 26px; border-color: transparent; border-radius: {inner}px; background-color: alpha(@glaze_ink, 0.10); box-shadow: none; }}
window.fs-dialog button:hover {{ background-color: alpha(@glaze_ink, 0.10); }}
window.fs-dialog button:active {{ background-color: alpha(@glaze_ink, 0.20); box-shadow: none; }}

.fs-window .fs-toast {{ background-color: {sheet}; border: none; border-radius: {radius}px; box-shadow: 0 0 0 1px alpha(@glaze_ink, 0.16), 0 2px 0 0 alpha(black, 0.12); }}
.fs-window .fs-toast.fs-toast-error {{ box-shadow: 0 0 0 1px @glaze_danger; }}
"#,
            ground = g.ground,
            sidebar = g.sidebar,
            sheet = g.sheet,
            float = g.float,
            menu_r = if r == 0 { 0 } else { 9 },
            title = fs + 2.5,
        ));
    }
    out.push_str(r#"
.fs-window .fs-page .fs-card .fs-row .fs-schemes > button { padding: 4px; border: 0; background:none; box-shadow:none; color:@glaze_text_secondary; }
.fs-schemes .fs-scheme-preview { border-radius: 7px; }
.fs-window .fs-page flowbox.fs-themes { padding: 8px 12px 6px; background: none; }
.fs-themes > flowboxchild { padding: 0; background: none; }
.fs-window .fs-page button.fs-theme-pick, .fs-window .fs-page button.fs-theme-pick:hover, .fs-window .fs-page button.fs-theme-pick:active { padding: 0; border: 0; background: none; box-shadow: none; border-radius: 10px; }
.fs-window .fs-page button.fs-swatch { background-origin: border-box; }
.fs-window .fs-page button.fs-swatch.fs-swatch-small { min-height: 12px; min-width: 12px; }
.fs-window .fs-page button.fs-swatch.fs-swatch-small.fs-selected { outline-width: 1.5px; outline-offset: 1.5px; }
.fs-theme-picture { border-radius: 10px; outline: 1px solid alpha(@glaze_ink, 0.16); outline-offset: -1px; }
.fs-theme-pick:active .fs-theme-picture { opacity: 0.75; }
.fs-theme-pick.fs-selected .fs-theme-picture { outline: 3px solid @glaze_accent; outline-offset: 2px; }
.fs-theme-foot { min-height: 26px; padding: 0 2px; }
.fs-theme-pick.fs-selected + .fs-theme-foot .fs-tile-title { font-weight: 700; }
.fs-window .fs-page menubutton.fs-more > button { min-height: 22px; min-width: 26px; padding: 0; border: 0; background: none; box-shadow: none; border-radius: 6px; }
.fs-window .fs-page menubutton.fs-more > button:hover, .fs-window .fs-page menubutton.fs-more > button:checked { background-color: alpha(@glaze_ink, 0.1); }
.fs-window popover button.fs-menu-item { min-height: 26px; padding: 0 12px; border: 0; background: none; box-shadow: none; border-radius: 5px; }
.fs-window popover button.fs-menu-item:hover, .fs-window popover button.fs-menu-item:focus { background-color: @glaze_accent; color: @glaze_accent_text; }
.fs-schemes button:active .fs-scheme-preview { opacity: 0.75; }
.fs-schemes button:checked .fs-scheme-preview { outline: 3px solid @glaze_accent; outline-offset: 1px; }
.fs-schemes button:checked label { color:@glaze_text_primary; font-weight:600; }
"#);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_design::ThemeKind;

    fn inputs() -> StyleInputs {
        StyleInputs {
            reduced_motion: false,
            duration_scale: 1.0,
            reduced_effects: false,
        }
    }

    #[test]
    fn no_raw_hex_in_settings_rules_and_no_blur() {
        for k in ThemeKind::ALL {
            for sc in ColorScheme::ALL {
                let t = ThemeTokens::for_kind(k, sc);
                let all = css(&t, &inputs());
                let ours = all.split("/* ---- glaze-settings").nth(1).unwrap();
                assert!(
                    !ours.contains('#') || ours.matches('#').count() == 0,
                    "raw hex in settings CSS"
                );
                for line in ours.lines().filter(|l| l.contains("box-shadow")) {
                    // Offsets are "x y blur spread": blur must be 0 where present.
                    assert!(
                        !line.contains("px 3px 3px") && !line.contains("blur"),
                        "{line}"
                    );
                }
            }
        }
    }

    /// Text on every state fill, and the see-through focus ring, for each
    /// shipped theme.
    #[test]
    fn state_fills_and_focus_ring_have_contrast() {
        for k in ThemeKind::ALL {
            for sc in ColorScheme::ALL {
                let p = ThemeTokens::for_kind(k, sc).palette;
                let name = format!("{k:?} {sc:?}");
                assert!(p.accent_text.contrast_ratio(p.accent) >= 4.5, "{name}");
                let tokens = ThemeTokens::for_kind(k, sc);
                for lift in lifts(&tokens) {
                    // Also under a hovered or resting control's own fill.
                    for fill in [0.0, 0.035, 0.10] {
                        let under = p.canvas.mix(p.ink, lift).mix(p.ink, fill);
                        let r = p.text_primary.contrast_ratio(under);
                        assert!(r >= 4.5, "{name} text on {lift}+{fill}: {r:.2}");
                    }
                    let under = p.canvas.mix(p.ink, lift);
                    let r = p.text_secondary.contrast_ratio(under);
                    assert!(r >= 4.5, "{name} small text on {lift}: {r:.2}");
                }
                for t in [0.16, 0.24] {
                    let fill = p.surface.mix(p.ink, t);
                    let r = p.text_primary.contrast_ratio(fill);
                    assert!(r >= 4.5, "{name} text on {t}: {r:.2}");
                }
                for under in [p.canvas, p.panel, p.surface] {
                    let ring = under.mix(p.focus, RING_ALPHA);
                    let r = ring.contrast_ratio(under);
                    assert!(r >= 3.0, "{name} ring: {r:.2}");
                }
            }
        }
    }

    /// Page icons follow the accent, whichever one is picked.
    #[test]
    fn page_icons_stay_visible_with_any_accent() {
        for k in ThemeKind::ALL {
            for sc in ColorScheme::ALL {
                let mut t = ThemeTokens::for_kind(k, sc);
                let own = t.palette.accent;
                for a in [
                    own,
                    Color::rgb(0, 0, 0),
                    Color::rgb(255, 255, 255),
                    Color::rgb(255, 221, 0),
                    Color::rgb(20, 20, 90),
                ] {
                    t.palette.accent = a;
                    let c = icon_accent(&t);
                    for lift in lifts(&t) {
                        let under = t.palette.canvas.mix(t.palette.ink, lift);
                        for u in [under, under.mix(t.palette.ink, 0.13)] {
                            let r = c.contrast_ratio(u);
                            assert!(r >= 3.0, "{k:?} {sc:?} {a:?}: {r:.2}");
                        }
                    }
                }
            }
        }
    }

    /// Heavy base selectors used to beat the segmented and flat buttons.
    #[test]
    fn base_button_rule_stays_light() {
        let t = ThemeTokens::for_kind(ThemeKind::Clay, ColorScheme::Light);
        let c = css(&t, &inputs());
        let ours = c.split("/* ---- glaze-settings").nth(1).unwrap();
        assert!(!ours.contains(".fs-page button:not("));
    }

    #[test]
    fn reduced_motion_zeroes_settings_transitions() {
        let t = ThemeTokens::for_kind(ThemeKind::Clay, ColorScheme::Light);
        let mut i = inputs();
        i.reduced_motion = true;
        let c = css(&t, &i);
        let ours = c.split("/* ---- glaze-settings").nth(1).unwrap();
        assert!(ours.contains("transition: background-color 0ms"));
        assert!(!ours.contains("140ms"));
    }
}
