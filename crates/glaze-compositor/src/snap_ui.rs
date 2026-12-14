//! Snap layout picker and companion-window chooser. Input and drawing use
//! the same logical coordinates, including on fractional-scale outputs.
use super::*;
use glaze_wm::{snap_zone, Rect, SnapZone};

pub(crate) struct Panel {
    work: Rect,
    owner: String,
    area: Rect,
    choices: Vec<(Rect, String, SnapZone)>,
}

impl Panel {
    pub(crate) fn valid(&self, state: &State) -> bool {
        self.work == state.wm.work_area()
            && state.wm.focused() == Some(&self.owner)
            && self.choices.iter().all(|(_, id, _)| {
                state
                    .wm
                    .get(id)
                    .is_some_and(|w| !w.minimized && w.workspace == state.wm.active_workspace())
            })
    }
}

fn layouts(area: Rect) -> Vec<(Rect, SnapZone)> {
    use SnapZone::*;
    let groups: &[&[_]] = &[
        &[LeftHalf, RightHalf],
        &[TopHalf, BottomHalf],
        &[TopLeft, TopRight, BottomLeft, BottomRight],
    ];
    let width = (area.w - 16) / 3;
    groups
        .iter()
        .enumerate()
        .flat_map(|(i, zones)| {
            let r = Rect::new(
                area.x + 4 + i as i32 * (width + 4),
                area.y + 6,
                width,
                area.h - 12,
            );
            zones.iter().map(move |&zone| (snap_zone(zone, r, 3), zone))
        })
        .collect()
}

pub(crate) fn open(state: &mut State, id: String) {
    if state.locked
        || state.overview
        || state.pointer.is_grabbed()
        || state.workspace_slide.is_some()
    {
        return;
    }
    let work = state.wm.work_area();
    if work.w < 180 || work.h < 80 {
        return;
    }
    let width = work.w.min(352);
    let area = Rect::new(work.x + (work.w - width) / 2, work.y + 6, width, 74);
    let choices = layouts(area)
        .into_iter()
        .map(|(r, z)| (r, id.clone(), z))
        .collect();
    state.snap_panel = Some(Panel {
        work: state.wm.work_area(),
        owner: id,
        area,
        choices,
    });
    state.needs_redraw = true;
}

pub(crate) fn assist(state: &mut State, id: &str, zone: SnapZone) {
    use SnapZone::*;
    let other = match zone {
        LeftHalf => RightHalf,
        RightHalf => LeftHalf,
        TopHalf => BottomHalf,
        BottomHalf => TopHalf,
        _ => return,
    };
    let area = snap_zone(other, state.wm.work_area(), 0);
    let windows: Vec<_> = state
        .wm
        .windows()
        .iter()
        .rev()
        .filter(|w| {
            w.id != id
                && w.workspace == state.wm.active_workspace()
                && !w.minimized
                && !w.fullscreen
        })
        .collect();
    let n = windows.len() as i32;
    if n == 0 || windows.iter().any(|w| w.snapped == Some(other)) {
        return;
    }
    let cols = ((n as f64 * area.w as f64 / area.h.max(1) as f64)
        .sqrt()
        .round() as i32)
        .clamp(1, n);
    let rows = (n + cols - 1) / cols;
    let (w, h) = (area.w / cols, area.h / rows);
    if w < 52 || h < 52 {
        return;
    }
    let choices = windows
        .into_iter()
        .enumerate()
        .map(|(i, win)| {
            let i = i as i32;
            (
                Rect::new(
                    area.x + i % cols * w + 10,
                    area.y + i / cols * h + 10,
                    w - 20,
                    h - 20,
                ),
                win.id.clone(),
                other,
            )
        })
        .collect();
    state.snap_panel = Some(Panel {
        work: state.wm.work_area(),
        owner: id.into(),
        area,
        choices,
    });
    state.needs_redraw = true;
}

fn hovered(state: &State, r: Rect) -> bool {
    let p = state.pointer_location;
    r.contains_point(p.x.floor() as i32, p.y.floor() as i32)
}

pub(crate) fn click(state: &mut State, left: bool) {
    let Some(panel) = state.snap_panel.take() else {
        return;
    };
    state.needs_redraw = true;
    if !left {
        return;
    }
    if let Some((_, id, zone)) = panel
        .choices
        .into_iter()
        .find(|(r, _, _)| hovered(state, *r))
    {
        if state
            .wm
            .get(&id)
            .is_some_and(|w| w.workspace == state.wm.active_workspace())
            && state.wm.snap(&id, zone)
        {
            state.activate_window(&id);
            if panel.owner == id {
                assist(state, &id, zone)
            }
        }
    }
}

pub(crate) fn elements(
    renderer: &mut GlesRenderer,
    state: &State,
    out: &mut Vec<GlazeElement>,
    scale: f64,
    off: (f64, f64),
) {
    let Some(panel) = &state.snap_panel else {
        return;
    };
    let p = state.palette;
    let block = |r: Rect, c: Rgba| {
        solid(
            &mut SolidColorBuffer::default(),
            local(r.into(), off),
            c,
            1.0,
            scale,
        )
    };
    for (r, id, _) in &panel.choices {
        if *id != panel.owner {
            overview::thumbnail(renderer, out, state, id, r.shrink(5), scale, off, 1.0);
        }
        out.extend(block(
            *r,
            if hovered(state, *r) {
                p.accent
            } else {
                p.stroke
            },
        ));
    }
    out.extend(block(panel.area.shrink(1), p.title_bg));
    out.extend(block(panel.area, p.stroke));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picker_has_eight_distinct_targets() {
        for width in [180, 351, 352] {
            let area = Rect::new(32, 6, width, 74);
            let cells = layouts(area);
            assert_eq!(cells.len(), 8);
            for (r, zone) in &cells {
                assert!(area.contains(r));
                assert_eq!(
                    cells
                        .iter()
                        .filter(|(s, _)| s.contains_point(r.x + r.w / 2, r.y + r.h / 2))
                        .count(),
                    1
                );
                assert_eq!(cells.iter().filter(|(_, z)| z == zone).count(), 1);
            }
        }
    }
}
