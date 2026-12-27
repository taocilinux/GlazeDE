//! `ext_session_lock_v1`: the screen locker (`glaze-lock-ui`, or swaylock)
//! locks the session. While locked Glaze draws only the
//! lock surfaces over a flat paper background, sends input only to them and
//! ignores every shortcut except VT switching, so no client and no shortcut
//! can bypass it. If the locker dies the session stays locked (paper
//! background only) until a new locker unlocks it (Super+L starts one).

use smithay::reexports::wayland_server::protocol::wl_output::WlOutput;
use smithay::reexports::wayland_server::Resource;
use smithay::utils::SERIAL_COUNTER;
use smithay::wayland::session_lock::{
    LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker,
};
use tracing::{info, warn};

use crate::state::State;

impl SessionLockHandler for State {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        // One locker at a time: a second one could unlock the session without
        // the password. Dropping `confirmation` tells it that it was refused.
        if self.locker_alive() {
            warn!("the session is already locked; refusing another locker");
            return;
        }
        info!("session locked");
        self.snap_panel = None;
        self.locked = true;
        self.workspace_slide = None;
        self.overview_swipe = None;
        crate::render::overview::close(self);
        self.locked_since = self.now();
        self.lock_surfaces.retain(|(_, s)| s.alive());
        // Nothing but the lock (and the paper background) is drawn from the
        // next frame on; keyboard focus leaves every client.
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
        self.needs_redraw = true;
        confirmation.lock();
        self.release_sleep();
    }

    fn unlock(&mut self) {
        info!("session unlocked");
        self.locked = false;
        self.lock_surfaces.clear();
        self.needs_redraw = true;
        self.apply_layout(false);
    }

    fn new_surface(&mut self, surface: LockSurface, wl_output: WlOutput) {
        // A refused locker may have asked for its surface already.
        let client = surface.wl_surface().client();
        if self
            .lock_surfaces
            .iter()
            .any(|(_, s)| s.alive() && s.wl_surface().client() != client)
        {
            return;
        }
        let Some(output) = smithay::output::Output::from_resource(&wl_output) else {
            warn!("lock surface for an unknown output");
            return;
        };
        let size = self
            .space
            .output_geometry(&output)
            .map(|g| g.size)
            .unwrap_or_else(|| (1280, 800).into());
        surface.with_pending_state(|s| {
            s.size = Some((size.w as u32, size.h as u32).into());
        });
        surface.send_configure();
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        keyboard.set_focus(
            self,
            Some(surface.wl_surface().clone()),
            SERIAL_COUNTER.next_serial(),
        );
        self.lock_surfaces.push((output, surface));
        self.needs_redraw = true;
    }
}

impl State {
    /// Locked, with a locker that still shows its lock surfaces.
    pub fn locker_alive(&self) -> bool {
        self.locked && self.lock_surfaces.iter().any(|(_, s)| s.alive())
    }

    /// Locked but the locker died: start a new one (at most every 5 s). The
    /// screen meanwhile shows only the paper background.
    pub fn check_locker(&mut self) {
        if !self.locked || self.locker_alive() {
            return;
        }
        if self
            .last_locker_spawn
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(5))
        {
            return;
        }
        warn!("the screen locker is gone while locked; starting a new one");
        let _ = self.start_locker();
    }

    /// Super+L / the shell's Lock: start the configured screen locker.
    /// `GLAZE_LOCKER` (a shell command) wins; else `taoci-lock-ui` when
    /// installed (the shared Taoci lock service, future); else Glaze's own
    /// `glaze-lock-ui`, with swaylock in Glaze paper colours for when that is
    /// missing or can't lock. False when there is no locker to start.
    pub fn start_locker(&mut self) -> bool {
        if self.locker_alive() {
            return true;
        }
        let cmd = std::env::var("GLAZE_LOCKER")
            .ok()
            .filter(|c| !c.trim().is_empty())
            .or_else(|| program_on_path("taoci-lock-ui").then(|| "taoci-lock-ui".to_owned()))
            .or_else(|| {
                let own = program_on_path("glaze-lock-ui").then(|| "glaze-lock-ui".to_owned());
                let swaylock = program_on_path("swaylock").then(|| {
                    let dark = self.palette.title_bg.luma() < 0.4;
                    let (bg, ring, text) = if dark {
                        ("2B2926", "D97757", "F3EFE6")
                    } else {
                        ("F5F2EA", "D97757", "2B2926")
                    };
                    format!(
                        "swaylock -c {bg} --inside-color {bg} --ring-color {ring} \
                         --key-hl-color {text} --text-color {text} --line-color {bg} \
                         --separator-color {bg} --indicator-radius 72 --indicator-thickness 6"
                    )
                });
                match (own, swaylock) {
                    (Some(own), Some(swaylock)) => Some(format!("{own} || {swaylock}")),
                    (own, swaylock) => own.or(swaylock),
                }
            });
        match cmd {
            Some(cmd) => {
                info!(cmd = %cmd, "starting the screen locker");
                self.last_locker_spawn = Some(std::time::Instant::now());
                self.spawn(&cmd);
                true
            }
            None => {
                warn!("no screen locker (install glaze-lock-ui or swaylock, or set GLAZE_LOCKER); not locking");
                false
            }
        }
    }
}

fn program_on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

smithay::delegate_session_lock!(State);
