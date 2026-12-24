//! Nested backend: a winit window inside a Wayland (or X11) parent, rendered
//! with Smithay's GLES renderer (llvmpipe in the dev VM).
//!
//! Pacing: winit is created with vsync off (Smithay's default), so frames are
//! paced by a calloop timer at the parent monitor refresh rate. A frame is only
//! rendered when something is dirty (client commit, input, layout change) or
//! an animation is running; the damage tracker limits each frame to what
//! changed. The DRM backend will pace on real vblank events instead.

use std::fs::OpenOptions;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use calloop::timer::{TimeoutAction, Timer};
use smithay::backend::input::InputEvent;
use smithay::backend::libinput::LibinputInputBackend;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::winit::{self, WinitEvent, WinitGraphicsBackend};
use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::reexports::input::{Libinput, LibinputInterface};
use smithay::reexports::winit::dpi::LogicalSize;
use smithay::reexports::winit::window::Window as WinitWindow;
use smithay::utils::Transform;
use tracing::{info, warn};

use crate::backend::BackendData;
use crate::state::State;

pub const OUTPUT_NAME: &str = "Glaze-nested-1";
const MONITOR_RECHECK: Duration = Duration::from_millis(250);
const STATS_EVERY: Duration = Duration::from_secs(5);

pub struct WinitData {
    pub backend: WinitGraphicsBackend<GlesRenderer>,
    pub damage_tracker: OutputDamageTracker,
    // A session override survives a resize, even if the host scale differs.
    scale_override: Option<f64>,
}

pub fn outputs_json(state: &State) -> serde_json::Value {
    let Some(output) = state.output.as_ref() else {
        return serde_json::json!([]);
    };
    let Some(mode) = output.current_mode() else {
        return serde_json::json!([]);
    };
    serde_json::json!([{
        "name":output.name(), "description":"Nested display", "nested":true,
        "enabled":true, "scale":output.current_scale().fractional_scale(),
        "modes":[{"width":mode.size.w,"height":mode.size.h,
            "refresh":f64::from(mode.refresh)/1000.0,"current":true}]
    }])
}

pub fn set_output(
    state: &mut State,
    name: &str,
    setting: &crate::control::OutputSetting,
    save: bool,
) -> Result<(), String> {
    if name != OUTPUT_NAME {
        return Err(format!("Unknown output {name}"));
    }
    if save || setting.mode.is_some() || setting.position.is_some() || setting.transform.is_some() {
        return Err("Nested displays support session scale changes only".into());
    }
    let Some(scale) = setting.scale.filter(|s| (0.5..=4.).contains(s)) else {
        return Err("Scale must be between 50% and 400%".into());
    };
    let Some(BackendData::Winit(data)) = state.backend.as_mut() else {
        return Err("No nested backend".into());
    };
    let output = state.output.as_ref().ok_or("No nested output")?;
    data.scale_override = Some(scale);
    output.change_current_state(None, None, Some(Scale::Fractional(scale)), None);
    state.update_work_area();
    state.needs_redraw = true;
    Ok(())
}

fn monitor_refresh(window: &WinitWindow) -> Option<i32> {
    Some(refresh_or_default(
        window.current_monitor()?.refresh_rate_millihertz(),
    ))
}

/// 60 Hz for a monitor that reports no rate (Xvfb, some remote desktops). GTK
/// divides by the rate the output announces, so 0 crashes every GTK app.
fn refresh_or_default(rate: Option<u32>) -> i32 {
    rate.and_then(|rate| i32::try_from(rate).ok())
        .filter(|rate| *rate > 0)
        .unwrap_or(60_000)
}

fn frame_period(refresh_mhz: i32) -> Duration {
    Duration::from_secs_f64(1000.0 / f64::from(refresh_mhz))
}

struct TouchpadDevice;

impl LibinputInterface for TouchpadDevice {
    fn open_restricted(&mut self, path: &Path, flags: i32) -> Result<OwnedFd, i32> {
        let access = flags & libc::O_ACCMODE;
        OpenOptions::new()
            .read(access != libc::O_WRONLY)
            .write(access != libc::O_RDONLY)
            .custom_flags(flags & !libc::O_ACCMODE)
            .open(path)
            .map(OwnedFd::from)
            .map_err(|e| -e.raw_os_error().unwrap_or(libc::EIO))
    }

    fn close_restricted(&mut self, fd: OwnedFd) {
        drop(fd);
    }
}

fn add_touchpad_source(state: &mut State) -> io::Result<()> {
    let Ok(path) = std::env::var("GLAZE_NESTED_TOUCHPAD") else {
        return Ok(());
    };
    let mut input = Libinput::new_from_path(TouchpadDevice);
    if input.path_add_device(&path).is_none() {
        warn!(%path, "nested touchpad unavailable");
        return Ok(());
    }
    state
        .loop_handle
        .insert_source(LibinputInputBackend::new(input), |event, _, state| {
            let focused = matches!(&state.backend,
            Some(BackendData::Winit(data)) if data.backend.window().has_focus());
            if focused
                && matches!(
                    event,
                    InputEvent::GestureSwipeBegin { .. }
                        | InputEvent::GestureSwipeUpdate { .. }
                        | InputEvent::GestureSwipeEnd { .. }
                )
            {
                crate::input::process_input_event(state, event);
            }
        })
        .map_err(|e| io::Error::other(format!("nested touchpad source: {e}")))?;
    info!(%path, "nested live touchpad swipes enabled");
    Ok(())
}

/// Create the winit window, the output, and the event and frame sources.
pub fn init(state: &mut State, size: (i32, i32)) -> io::Result<()> {
    let attrs = WinitWindow::default_attributes()
        .with_inner_size(LogicalSize::new(size.0 as f64, size.1 as f64))
        .with_title("Glaze compositor (nested)")
        .with_visible(true);
    let (mut backend, winit_loop) = winit::init_from_attributes::<GlesRenderer>(attrs)
        .map_err(|e| io::Error::other(format!("winit/EGL init failed: {e}")))?;
    let gl_name = crate::render::gl_renderer_name(backend.renderer());
    state.set_renderer(&gl_name);

    let scale_override = std::env::var("GLAZE_NESTED_SCALE")
        .ok()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|scale| scale.is_finite() && *scale > 0.0);
    let output_scale =
        move |parent_scale| Scale::Fractional(scale_override.unwrap_or(parent_scale));
    let size = backend.window_size();
    let mode = Mode {
        size,
        refresh: monitor_refresh(backend.window()).unwrap_or(0),
    };
    let output = Output::new(
        OUTPUT_NAME.to_owned(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Glaze".into(),
            model: "Nested".into(),
        },
    );
    let _global = output.create_global::<State>(&state.display_handle);
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        Some(output_scale(backend.scale_factor())),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
    state.space.map_output(&output, (0, 0));
    state.output = Some(output.clone());
    state.outputs = vec![output.clone()];
    let damage_tracker = OutputDamageTracker::from_output(&output);
    info!(
        width = size.w,
        height = size.h,
        refresh_mhz = mode.refresh,
        renderer = "gles",
        "winit backend ready"
    );
    state.backend = Some(BackendData::Winit(Box::new(WinitData {
        backend,
        damage_tracker,
        scale_override,
    })));
    state.update_work_area();

    state
        .loop_handle
        .insert_source(winit_loop, move |event, _, state| match event {
            WinitEvent::Resized { size, scale_factor } => {
                let Some(output) = state.output.clone() else {
                    return;
                };
                let mode = Mode {
                    size,
                    refresh: output.current_mode().map_or(0, |m| m.refresh),
                };
                output.change_current_state(
                    Some(mode),
                    None,
                    Some(Scale::Fractional(match &state.backend {
                        Some(BackendData::Winit(data)) => {
                            data.scale_override.unwrap_or(scale_factor)
                        }
                        _ => scale_factor,
                    })),
                    None,
                );
                output.set_preferred(mode);
                info!(width = size.w, height = size.h, "nested window resized");
                state.update_work_area();
                state.needs_redraw = true;
            }
            WinitEvent::Input(event) => crate::input::process_input_event(state, event),
            WinitEvent::Redraw => {
                state.needs_redraw = true;
                if awaiting_refresh(state) {
                    render_frame(state);
                }
            }
            WinitEvent::CloseRequested => {
                info!("parent closed the nested window");
                state.request_exit();
            }
            WinitEvent::Focus(false) => {
                crate::input::swipe_end(state, true);
                crate::input::release_nested_keys(state);
            }
            WinitEvent::Focus(true) => {}
        })
        .map_err(|e| io::Error::other(format!("winit source: {e}")))?;

    state
        .loop_handle
        .insert_source(Timer::immediate(), |deadline, _, state| {
            let Some(output) = state.output.as_ref() else {
                return TimeoutAction::Drop;
            };
            let Some(mut mode) = output.current_mode() else {
                return TimeoutAction::Drop;
            };
            if let Some(BackendData::Winit(data)) = state.backend.as_ref() {
                if let Some(refresh) = monitor_refresh(data.backend.window()) {
                    if refresh != mode.refresh {
                        mode.refresh = refresh;
                        output.change_current_state(Some(mode), None, None, None);
                        output.set_preferred(mode);
                        info!(refresh_mhz = refresh, "nested monitor refresh changed");
                    }
                }
            }
            if mode.refresh == 0 {
                return TimeoutAction::ToDuration(MONITOR_RECHECK);
            }
            render_frame(state);
            TimeoutAction::ToInstant((deadline + frame_period(mode.refresh)).max(Instant::now()))
        })
        .map_err(|e| io::Error::other(format!("frame timer: {e}")))?;
    add_touchpad_source(state)
}

fn awaiting_refresh(state: &State) -> bool {
    state
        .output
        .as_ref()
        .and_then(Output::current_mode)
        .is_some_and(|mode| mode.refresh == 0)
}

pub fn request_redraw_before_monitor_is_known(state: &State, data: &WinitData) {
    if awaiting_refresh(state) && state.wants_tick() {
        data.backend.window().request_redraw();
    }
}

/// Render and present one frame if anything is dirty or animating.
pub fn render_frame(state: &mut State) {
    state.retire_animations();
    let animating = state.animating();
    if !state.needs_redraw && !animating {
        return;
    }
    let Some(output) = state.output.clone() else {
        return;
    };
    let Some(BackendData::Winit(mut data)) = state.backend.take() else {
        return;
    };
    let clear = state.palette.desktop.premultiplied();
    let t0 = Instant::now();
    let age = data.backend.buffer_age().unwrap_or(0);
    let result = match data.backend.bind() {
        Ok((renderer, mut fb)) => {
            let elements = crate::render::output_elements(renderer, state, &output);
            match data
                .damage_tracker
                .render_output(renderer, &mut fb, age, &elements, clear)
            {
                Ok(r) => Ok(r.damage.cloned()),
                Err(e) => Err(format!("render: {e:?}")),
            }
        }
        Err(e) => Err(format!("bind: {e:?}")),
    };
    let rendered = match result {
        Ok(Some(damage)) => match data.backend.submit(Some(&damage)) {
            Ok(()) => true,
            Err(e) => {
                warn!(?e, "submit failed");
                false
            }
        },
        Ok(None) => false,
        Err(e) => {
            warn!(e, "frame failed");
            false
        }
    };
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    state.backend = Some(BackendData::Winit(data));
    state.needs_redraw = false;

    if rendered {
        state.frame_stats.push(ms);
        state.frames_total += 1;
        tracing::trace!(target: "glaze_frames", frame = state.frames_total, render_ms = ms, "submitted");
    }
    crate::render::send_frames(state, &output, state.now());
    state.after_render(&output);

    if state.last_stats_log.elapsed() >= STATS_EVERY {
        let secs = state.last_stats_log.elapsed().as_secs_f64();
        let n = state.frame_stats.len();
        if let Some((min, avg, p95, max)) = state.frame_stats.take_summary() {
            info!(
                frames = n,
                fps = format!("{:.1}", n as f64 / secs),
                min_ms = format!("{min:.2}"),
                avg_ms = format!("{avg:.2}"),
                p95_ms = format!("{p95:.2}"),
                max_ms = format!("{max:.2}"),
                total = state.frames_total,
                "frame-time (render+submit, CPU wall clock)"
            );
        }
        state.last_stats_log = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::refresh_or_default;

    #[test]
    fn a_monitor_without_a_rate_is_never_announced_as_zero() {
        assert_eq!(refresh_or_default(Some(144_000)), 144_000);
        for unknown in [None, Some(0), Some(u32::MAX)] {
            assert_eq!(refresh_or_default(unknown), 60_000);
        }
    }
}
