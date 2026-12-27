//! The ext-session-lock client: one lock surface per output, the keyboard
//! and pointer, and the loop that waits for them, for PAM and for the clock.

use std::error::Error;
use std::ffi::CString;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use glaze_common::config::GlazeConfig;
use glaze_core_shell::draw::Painter;
use glaze_lock_ui::{avatar, background, render, Layout, Look, Note, Password, View};
use smithay_client_toolkit as sctk;

use sctk::compositor::{CompositorHandler, CompositorState};
use sctk::output::{OutputHandler, OutputState};
use sctk::registry::{ProvidesRegistryState, RegistryState};
use sctk::seat::keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers};
use sctk::seat::pointer::{
    CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer,
};
use sctk::seat::{Capability, SeatHandler, SeatState};
use sctk::session_lock::{
    SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface,
    SessionLockSurfaceConfigure,
};
use sctk::shm::slot::SlotPool;
use sctk::shm::{Shm, ShmHandler};
use tiny_skia::Pixmap;
use wayland_client::backend::WaylandError;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{
    wl_keyboard::WlKeyboard, wl_output, wl_pointer::WlPointer, wl_seat::WlSeat, wl_shm,
    wl_surface::WlSurface,
};
use wayland_client::{Connection, QueueHandle};

use crate::pam::Pam;

/// The refused-password shake, in held poses like the rest of Glaze's motion.
const SHAKE: [f32; 4] = [-8.0, 6.0, -3.0, 0.0];
const POSE: Duration = Duration::from_millis(80);
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(40);
const LEFT_BUTTON: u32 = 0x110;

struct Screen {
    output: wl_output::WlOutput,
    surface: SessionLockSurface,
    /// Logical size, known after the first configure.
    size: (u32, u32),
    scale: i32,
    /// Background and avatar at the buffer's size.
    art: Option<(Pixmap, Option<Pixmap>)>,
    pool: Option<SlotPool>,
}

struct App {
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    compositor: CompositorState,
    shm: Shm,
    lock: Option<SessionLock>,
    screens: Vec<Screen>,
    keyboard: Option<WlKeyboard>,
    pointer: Option<ThemedPointer>,
    painter: Option<Painter>,
    pam: Arc<Pam>,
    verdict: (mpsc::Sender<Verdict>, mpsc::Receiver<Verdict>),
    /// Written to by the PAM thread to wake the loop.
    waker: UnixStream,
    user: String,
    clock_24h: bool,
    still: bool,
    look: Look,
    password: Password,
    note: Note,
    caps_lock: bool,
    ctrl: bool,
    refused_at: Option<Instant>,
    erase_at: Option<Instant>,
    /// `-f`: told once the screen is locked.
    ready: Option<OwnedFd>,
    dirty: bool,
    denied: bool,
    unlocked: bool,
}

type Verdict = Result<(), Option<String>>;

pub fn run(detach: bool) -> Result<(), Box<dyn Error>> {
    // Before any thread exists: the child goes on, the parent waits for it to lock.
    let ready = if detach { Some(fork()?) } else { None };
    // Keep the password out of core dumps and away from debuggers.
    // SAFETY: a plain prctl without pointers.
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) };

    let (login, user) = account().ok_or("no account for this user")?;
    // Nothing is locked until the password can be checked.
    let pam = Arc::new(Pam::open(&login)?);
    let config = config();

    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();
    let (mut wake, waker) = UnixStream::pair()?;
    wake.set_nonblocking(true)?;
    let mut app = App {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh)?,
        shm: Shm::bind(&globals, &qh)?,
        lock: None,
        screens: Vec::new(),
        keyboard: None,
        pointer: None,
        painter: None,
        pam,
        verdict: mpsc::channel(),
        waker,
        user,
        clock_24h: config.panel.clock_24h,
        still: config.appearance.reduced_motion,
        look: Look::new(&config),
        password: Password::default(),
        note: Note::None,
        caps_lock: false,
        ctrl: false,
        refused_at: None,
        erase_at: None,
        ready,
        dirty: false,
        denied: false,
        unlocked: false,
    };
    queue.roundtrip(&mut app)?;
    let lock = SessionLockState::new(&globals, &qh)
        .lock(&qh)
        .map_err(|_| "this compositor can't lock the session")?;
    app.lock = Some(lock);
    for output in app.outputs.outputs().collect::<Vec<_>>() {
        app.add_screen(&qh, output);
    }

    while !app.unlocked {
        if app.denied {
            return Err("the session is already locked".into());
        }
        app.advance();
        if std::mem::take(&mut app.dirty) {
            app.draw();
        }
        retry_later(queue.flush())?;
        if let Some(guard) = queue.prepare_read() {
            let mut fds =
                [guard.connection_fd().as_raw_fd(), wake.as_raw_fd()].map(|fd| libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
            let wait = app.next_change().as_millis() as libc::c_int + 1;
            // SAFETY: `fds` is a valid array of two entries.
            unsafe { libc::poll(fds.as_mut_ptr(), 2, wait) };
            if fds[0].revents != 0 {
                retry_later(guard.read())?;
            }
            if fds[1].revents != 0 {
                let _ = wake.read(&mut [0; 8]);
            }
        }
        queue.dispatch_pending(&mut app)?;
        if let Ok(verdict) = app.verdict.1.try_recv() {
            app.decide(verdict);
        }
    }
    if let Some(lock) = app.lock.take() {
        lock.unlock();
    }
    // The compositor must have seen the unlock before this connection closes.
    conn.roundtrip()?;
    Ok(())
}

/// A setting this version doesn't know must not cost the user the others.
fn config() -> GlazeConfig {
    let path = glaze_common::paths::config_file();
    let mut config = glaze_common::config_check::load_checked(&path).config;
    // SAFETY: localtime_r writes only into `tm`.
    let hour = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&libc::time(std::ptr::null_mut()), &mut tm);
        tm.tm_hour as u32
    };
    let look = &mut config.appearance;
    look.scheme = look.scheme_mode.resolve(look.scheme, hour);
    config
}

/// Write the lock screen as it would look now to stdout, as a PNG half the
/// size of a 1280x800 screen. Locks nothing. Settings shows this.
pub fn preview() -> Result<(), Box<dyn Error>> {
    const SCALE: f32 = 0.5;
    let config = config();
    let look = Look::new(&config);
    let (_, user) = account().ok_or("no account for this user")?;
    let (time, date, _) = now(config.panel.clock_24h);
    let view = View {
        time: &time,
        date: &date,
        user: &user,
        typed: 0,
        note: &Note::None,
        caps_lock: false,
        shift: 0.0,
    };
    let back = background(&look, 640, 400);
    let face = avatar((44.0 * SCALE) as u32);
    let frame = render(
        &mut Painter::new(),
        &look,
        &back,
        face.as_ref(),
        SCALE,
        &view,
    );
    std::io::stdout().write_all(&frame.encode_png()?)?;
    Ok(())
}

/// A socket that has nothing (more) to read or no room to write is fine: the
/// loop comes back to it.
fn retry_later<T>(result: Result<T, WaylandError>) -> Result<(), WaylandError> {
    match result {
        Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        other => other.map(|_| ()),
    }
}

/// Go on in a child process. The parent exits with 0 once the child has
/// locked the screen, or with 1 when it died before that.
fn fork() -> Result<OwnedFd, Box<dyn Error>> {
    let mut ends = [0; 2];
    // SAFETY: `ends` holds two descriptors; the process has one thread, so
    // the child may go on normally after fork.
    unsafe {
        if libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let (read, write) = (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1]));
        match libc::fork() {
            -1 => Err(std::io::Error::last_os_error().into()),
            0 => {
                libc::setsid();
                Ok(write)
            }
            _ => {
                drop(write);
                let locked = std::fs::File::from(read).read(&mut [0; 1]).unwrap_or(0) == 1;
                std::process::exit(if locked { 0 } else { 1 });
            }
        }
    }
}

/// Login name and the name to show for the user of this process.
fn account() -> Option<(String, String)> {
    // SAFETY: single-threaded here; the strings are copied before anything
    // else can call getpwuid.
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if entry.is_null() {
            return None;
        }
        let text = |p: *const libc::c_char| {
            if p.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        };
        let login = text((*entry).pw_name);
        let gecos = text((*entry).pw_gecos);
        let full = gecos.split(',').next().unwrap_or_default().trim();
        let shown = if full.is_empty() { &login } else { full };
        Some((login.clone(), shown.to_owned()))
    }
}

/// The clock and date lines, and how long until the clock changes.
fn now(clock_24h: bool) -> (String, String, Duration) {
    // SAFETY: localtime_r and strftime write only into the given buffers.
    unsafe {
        let mut at: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_REALTIME, &mut at);
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&at.tv_sec, &mut tm);
        let time = if clock_24h {
            format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
        } else {
            format!("{}:{:02}", (tm.tm_hour + 11) % 12 + 1, tm.tm_min)
        };
        let mut buf = [0u8; 128];
        let n = libc::strftime(
            buf.as_mut_ptr().cast(),
            buf.len(),
            c"%A %e %B".as_ptr(),
            &tm,
        );
        let date = String::from_utf8_lossy(&buf[..n]).replace("  ", " ");
        let left = 60 - (tm.tm_sec as u64).min(59);
        (time, date, Duration::from_secs(left))
    }
}

impl App {
    fn add_screen(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let Some(lock) = &self.lock else { return };
        if self.screens.iter().any(|s| s.output == output) {
            return;
        }
        let surface = lock.create_lock_surface(self.compositor.create_surface(qh), &output, qh);
        let scale = self
            .outputs
            .info(&output)
            .map_or(1, |i| i.scale_factor.max(1));
        self.screens.push(Screen {
            output,
            surface,
            size: (0, 0),
            scale,
            art: None,
            pool: None,
        });
    }

    /// Time until something changes without any input.
    fn next_change(&self) -> Duration {
        let mut wait = now(self.clock_24h).2;
        let at = Instant::now();
        if let Some(t) = self.erase_at {
            wait = wait.min(t.saturating_duration_since(at));
        }
        if self.refused_at.is_some() {
            wait = wait.min(POSE / 2);
        }
        wait
    }

    /// Whatever is due by the clock: the minute, a held Backspace, the shake.
    fn advance(&mut self) {
        let at = Instant::now();
        if self.erase_at.is_some_and(|t| t <= at) {
            self.password.pop();
            self.erase_at = Some(at + REPEAT_EVERY);
            self.dirty = true;
        }
        if let Some(t) = self.refused_at {
            self.dirty = true;
            if at.duration_since(t) >= POSE * SHAKE.len() as u32 {
                self.refused_at = None;
            }
        }
        if now(self.clock_24h).2 == Duration::from_secs(60) {
            self.dirty = true;
        }
    }

    fn submit(&mut self) {
        if self.note == Note::Checking {
            return;
        }
        // The entry never holds a NUL: control characters are not accepted.
        let Ok(password) = CString::new(self.password.bytes()) else {
            return;
        };
        self.password.clear();
        self.erase_at = None;
        self.note = Note::Checking;
        self.dirty = true;
        let pam = self.pam.clone();
        let tell = self.verdict.0.clone();
        let waker = self.waker.try_clone();
        std::thread::spawn(move || {
            let verdict = pam.check(&password);
            for b in &mut password.into_bytes() {
                // SAFETY: `b` is a valid reference; volatile so the wipe stays.
                unsafe { std::ptr::write_volatile(b, 0) };
            }
            let _ = tell.send(verdict);
            if let Ok(mut waker) = waker {
                let _ = waker.write_all(&[1]);
            }
        });
    }

    fn decide(&mut self, verdict: Verdict) {
        self.dirty = true;
        match verdict {
            Ok(()) => self.unlocked = true,
            Err(said) => {
                let why = said.unwrap_or_else(|| "Wrong password, try again".to_owned());
                self.note = Note::Refused(why);
                self.refused_at = (!self.still).then(Instant::now);
            }
        }
    }

    fn draw(&mut self) {
        if self.screens.iter().all(|s| s.size.0 == 0) {
            return;
        }
        // Reading the fonts takes a moment, so it waits until the lock is requested.
        let painter = self.painter.get_or_insert_with(Painter::new);
        let (time, date, _) = now(self.clock_24h);
        let pose = self.refused_at.map(|t| {
            let i = (t.elapsed().as_millis() / POSE.as_millis()) as usize;
            SHAKE.get(i).copied().unwrap_or(0.0)
        });
        let view = View {
            time: &time,
            date: &date,
            user: &self.user,
            typed: self.password.chars(),
            note: &self.note,
            caps_lock: self.caps_lock,
            shift: pose.unwrap_or(0.0),
        };
        for s in self.screens.iter_mut().filter(|s| s.size.0 > 0) {
            let (w, h) = (s.size.0 * s.scale as u32, s.size.1 * s.scale as u32);
            let look = &self.look;
            let (back, face) = s
                .art
                .get_or_insert_with(|| (background(look, w, h), avatar(44 * s.scale as u32)));
            let frame = render(painter, look, back, face.as_ref(), s.scale as f32, &view);
            let bytes = (w * h * 4) as usize;
            let pool = match &mut s.pool {
                Some(pool) => pool,
                empty => match SlotPool::new(bytes, &self.shm) {
                    Ok(pool) => empty.insert(pool),
                    Err(e) => {
                        eprintln!("glaze-lock-ui: no memory for a frame: {e}");
                        continue;
                    }
                },
            };
            let made =
                pool.create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Xrgb8888);
            let (buffer, canvas) = match made {
                Ok(made) => made,
                Err(e) => {
                    eprintln!("glaze-lock-ui: no buffer for a frame: {e}");
                    continue;
                }
            };
            for (out, px) in canvas
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(frame.data().as_chunks::<4>().0)
            {
                *out = [px[2], px[1], px[0], 255];
            }
            let surface = s.surface.wl_surface();
            surface.set_buffer_scale(s.scale);
            surface.damage_buffer(0, 0, w as i32, h as i32);
            if buffer.attach_to(surface).is_ok() {
                surface.commit();
            }
        }
    }
}

impl SessionLockHandler for App {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        if let Some(ready) = self.ready.take() {
            let _ = std::fs::File::from(ready).write_all(&[1]);
        }
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.denied = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        configure: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        let wl = surface.wl_surface();
        if let Some(s) = self
            .screens
            .iter_mut()
            .find(|s| s.surface.wl_surface() == wl)
        {
            if s.size != configure.new_size {
                s.size = configure.new_size;
                s.art = None;
            }
            self.dirty = true;
        }
    }
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
    ) {
        self.erase_at = None;
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.erase_at = None;
        if self.note == Note::Checking {
            return;
        }
        match event.keysym {
            Keysym::Return | Keysym::KP_Enter => return self.submit(),
            Keysym::Escape => self.password.clear(),
            Keysym::u | Keysym::U if self.ctrl => self.password.clear(),
            Keysym::BackSpace if self.ctrl => self.password.clear(),
            Keysym::BackSpace => {
                self.password.pop();
                self.erase_at = Some(Instant::now() + REPEAT_DELAY);
            }
            _ => {
                if self.ctrl || !event.utf8.is_some_and(|t| self.password.push(&t)) {
                    return;
                }
            }
        }
        self.note = Note::None;
        self.dirty = true;
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if event.keysym == Keysym::BackSpace {
            self.erase_at = None;
        }
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: u32,
    ) {
        self.ctrl = modifiers.ctrl;
        self.dirty |= self.caps_lock != modifiers.caps_lock;
        self.caps_lock = modifiers.caps_lock;
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        conn: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    if let Some(pointer) = &self.pointer {
                        let _ = pointer.set_cursor(conn, CursorIcon::Default);
                    }
                }
                PointerEventKind::Press {
                    button: LEFT_BUTTON,
                    ..
                } => {
                    let mut screens = self.screens.iter();
                    let hit = screens
                        .find(|s| *s.surface.wl_surface() == event.surface)
                        .is_some_and(|s| {
                            Layout::new(s.size.0 as f32, s.size.1 as f32, &self.look)
                                .button
                                .contains(event.position.0, event.position.1)
                        });
                    if hit {
                        self.submit();
                    }
                }
                _ => {}
            }
        }
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seats.get_keyboard(qh, &seat, None).ok();
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            let cursor = self.compositor.create_surface(qh);
            let shm = self.shm.wl_shm();
            self.pointer = self
                .seats
                .get_pointer_with_theme(qh, &seat, shm, cursor, ThemeSpec::default())
                .ok();
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        capability: Capability,
    ) {
        match capability {
            Capability::Keyboard => {
                self.erase_at = None;
                if let Some(keyboard) = self.keyboard.take() {
                    keyboard.release();
                }
            }
            Capability::Pointer => self.pointer = None,
            _ => {}
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.add_screen(qh, output);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.screens.retain(|s| s.output != output);
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        factor: i32,
    ) {
        let mut screens = self.screens.iter_mut();
        if let Some(s) = screens.find(|s| s.surface.wl_surface() == surface) {
            if s.scale != factor.max(1) {
                s.scale = factor.max(1);
                s.art = None;
                self.dirty = true;
            }
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: u32) {}

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    sctk::registry_handlers![OutputState, SeatState];
}

sctk::delegate_compositor!(App);
sctk::delegate_output!(App);
sctk::delegate_seat!(App);
sctk::delegate_keyboard!(App);
sctk::delegate_pointer!(App);
sctk::delegate_session_lock!(App);
sctk::delegate_shm!(App);
sctk::delegate_registry!(App);
