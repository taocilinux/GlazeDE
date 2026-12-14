//! Presentation/input backends.
//!
//! - [`winit`]: nested inside a Wayland or X11 parent (development).
//! - [`udev`]: the session backend on a tty (DRM/KMS + GBM + EGL/GLES,
//!   libinput, libseat), M4.
//!
//! Everything above this module (state, input, render, policy) is
//! backend-agnostic: a backend only has to
//!
//! 1. create the `Output`s and map them into `state.space`,
//! 2. feed `InputEvent`s to [`crate::input::process_input_event`],
//! 3. call [`crate::render::output_elements`] per frame and present the
//!    damage, then [`crate::render::send_frames`], and
//! 4. snapshot windows for close animations ([`BackendData::capture_window`]).

pub mod udev;
pub mod winit;

use smithay::desktop::Window;

use crate::state::{GhostSurface, State};

pub enum BackendData {
    Winit(Box<winit::WinitData>),
    Udev(Box<udev::UdevData>),
}

impl BackendData {
    pub fn capture_window(&mut self, window: &Window) -> Vec<GhostSurface> {
        match self {
            BackendData::Winit(data) => {
                crate::render::capture_window(data.backend.renderer(), window)
            }
            BackendData::Udev(data) => match data.renderer() {
                Some(r) => crate::render::capture_window(r, window),
                None => Vec::new(),
            },
        }
    }

    pub fn capture_surface(
        &mut self,
        surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    ) -> Vec<GhostSurface> {
        match self {
            BackendData::Winit(data) => {
                crate::render::capture_surface(data.backend.renderer(), surface)
            }
            BackendData::Udev(data) => match data.renderer() {
                Some(r) => crate::render::capture_surface(r, surface),
                None => Vec::new(),
            },
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            BackendData::Winit(_) => "winit",
            BackendData::Udev(_) => "udev",
        }
    }
}

/// Run after every event-loop dispatch.
pub fn post_dispatch(state: &mut State) {
    match state.backend.as_ref() {
        Some(BackendData::Udev(_)) => udev::render_pending(state),
        Some(BackendData::Winit(data)) => {
            winit::request_redraw_before_monitor_is_known(state, data)
        }
        None => {}
    }
}

/// Ctrl+Alt+F<n>: switch VT (session backend only).
pub fn change_vt(state: &mut State, vt: i32) {
    if let Some(BackendData::Udev(data)) = state.backend.as_mut() {
        udev::change_vt(data, vt);
    }
}
