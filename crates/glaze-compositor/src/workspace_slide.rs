//! Interactive workspace paging. Commit the window-manager change only
//! after both desktop panels settle so the two frames meet at the seam.
use crate::anim::{durations, Easing, Tween};
use crate::state::State;
use std::time::Duration;

pub(crate) struct Slide {
    pub from: u32,
    pub to: u32,
    pub direction: f64,
    distance: f64,
    progress: f64,
    settle: Option<Tween>,
}

impl Slide {
    pub fn settling(&self) -> bool {
        self.settle.is_some()
    }
    pub fn offset(&self, now: Duration, width: i32) -> f64 {
        let progress = self.settle.map_or(self.progress, |anim| anim.value(now));
        self.direction * progress * f64::from(width)
    }
}

pub(crate) fn update(state: &mut State, dx: f64, dy: f64) {
    if state.motion.reduced || state.locked || state.pointer.is_grabbed() {
        return;
    }
    let current = state.wm.active_workspace();
    let target = if dx < 0.0 {
        (current + 1 < state.wm.workspace_count()).then_some(current + 1)
    } else {
        current.checked_sub(1)
    };
    if let Some(slide) = state.workspace_slide.as_mut() {
        if slide.settle.is_none() {
            slide.progress = (dx * slide.direction / slide.distance).clamp(0.0, 1.0);
            state.needs_redraw = true;
        }
    } else if dx.abs() >= 12.0 && dx.abs() > dy.abs() * 1.15 {
        if let Some(target) = target {
            let distance = (f64::from(state.wm.output().w) / 3.0).max(1.0);
            state.workspace_slide = Some(Slide {
                from: current,
                to: target,
                direction: dx.signum(),
                distance,
                progress: (dx.abs() / distance).min(1.0),
                settle: None,
            });
            state.needs_redraw = true;
        }
    }
}

/// Animate a selection from the overview strip or keyboard.
pub(crate) fn select(state: &mut State, to: u32) {
    let from = state.wm.active_workspace();
    if state.locked
        || state.workspace_slide.is_some()
        || to == from
        || to >= state.wm.workspace_count()
    {
        return;
    }
    let duration = state.motion.duration(durations::OPEN);
    if duration.is_zero() {
        if state.wm.switch_workspace(to) {
            state.apply_layout(false);
        }
    } else {
        state.workspace_slide = Some(Slide {
            from,
            to,
            direction: if to > from { -1.0 } else { 1.0 },
            distance: 1.0,
            progress: 0.0,
            settle: Some(Tween::new(
                0.0,
                1.0,
                state.now(),
                duration,
                Easing::OutCubic,
            )),
        });
        state.needs_redraw = true;
    }
}

pub(crate) fn finish(state: &mut State, cancelled: bool) -> bool {
    let now = state.now();
    let duration = state.motion.duration(durations::OPEN);
    let Some(slide) = state.workspace_slide.as_mut() else {
        return false;
    };
    if slide.settle.is_none() {
        let to = f64::from(!cancelled && slide.progress >= 0.22);
        slide.settle = Some(Tween::new(
            slide.progress,
            to,
            now,
            duration,
            Easing::OutCubic,
        ));
        state.needs_redraw = true;
    }
    true
}

/// Workspace shortcut for systems with reduced motion, or when the
/// gesture could not start an interactive slide.
pub(crate) fn change(state: &mut State, direction: f64) {
    if state.locked || state.pointer.is_grabbed() {
        return;
    }
    let current = state.wm.active_workspace();
    let target = if direction < 0.0 {
        Some(current + 1)
    } else {
        current.checked_sub(1)
    };
    if target.is_some_and(|i| state.wm.switch_workspace(i)) {
        state.apply_layout(false);
    }
}

pub(crate) fn retire(state: &mut State, now: Duration) {
    let Some(slide) = state.workspace_slide.as_ref() else {
        return;
    };
    if state.wm.active_workspace() != slide.from {
        state.workspace_slide = None;
        state.needs_redraw = true;
        return;
    }
    let Some(tween) = slide.settle.filter(|anim| anim.is_done(now)) else {
        return;
    };
    let target = slide.to;
    state.workspace_slide = None;
    if tween.to == 1.0 && state.wm.switch_workspace(target) {
        state.apply_layout(false);
    }
    state.needs_redraw = true;
}
