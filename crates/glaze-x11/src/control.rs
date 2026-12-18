//! The control socket, same protocol as glaze-compositor
//! (`glaze_wm::control`), so glaze-shell's `glaze` backend works unchanged.

use std::io::{self, Read, Write};
use std::os::unix::io::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use glaze_common::model::{WindowInfo, WorkspaceInfo};
use glaze_wm::control::{self, ControlTarget, ExtReply, OutputSetting, RectMsg};
use glaze_wm::frame::{FrameColorsMsg, Palette};
use glaze_wm::{LayoutMode, LayoutScope, ModeRequest, Rect};
use tracing::{info, warn};

use crate::state::Glaze;

struct Peer {
    stream: UnixStream,
    buf: Vec<u8>,
}

#[derive(Default)]
pub struct Server {
    pub path: Option<PathBuf>,
    listener: Option<UnixListener>,
    peers: Vec<Peer>,
    subscribers: Vec<UnixStream>,
}

impl Server {
    /// Bind `$GLAZE_COMPOSITOR_SOCKET` (or the default path).
    pub fn bind() -> io::Result<Self> {
        let path = std::env::var_os(control::SOCKET_ENV)
            .map(PathBuf::from)
            .unwrap_or_else(control::default_socket_path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if path.exists() {
            if UnixStream::connect(&path).is_ok() {
                return Err(io::Error::other(format!(
                    "{} is in use by another compositor",
                    path.display()
                )));
            }
            std::fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        info!(path = %path.display(), "control socket");
        Ok(Self {
            path: Some(path),
            listener: Some(listener),
            peers: Vec::new(),
            subscribers: Vec::new(),
        })
    }

    pub fn fds(&self) -> Vec<RawFd> {
        self.listener
            .iter()
            .map(|l| l.as_raw_fd())
            .chain(self.peers.iter().map(|p| p.stream.as_raw_fd()))
            .collect()
    }

    pub fn remove_socket(&mut self) {
        if let Some(p) = self.path.take() {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Push event lines to subscribers; drop the ones that went away.
    pub fn broadcast(&mut self, payload: &str) {
        self.subscribers
            .retain(|s| match (&*s).write(payload.as_bytes()) {
                Ok(_) => true,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => true,
                Err(_) => false,
            });
    }

    pub fn has_subscribers(&self) -> bool {
        !self.subscribers.is_empty()
    }
}

impl Glaze {
    /// Accept connections and answer complete request lines.
    pub fn serve_control(&mut self) {
        let mut srv = std::mem::take(&mut self.control);
        if let Some(l) = &srv.listener {
            loop {
                match l.accept() {
                    Ok((stream, _)) => {
                        if stream.set_nonblocking(true).is_ok() {
                            srv.peers.push(Peer {
                                stream,
                                buf: Vec::new(),
                            });
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => {
                        warn!(%e, "control accept failed");
                        break;
                    }
                }
            }
        }
        let mut keep = Vec::new();
        for mut p in std::mem::take(&mut srv.peers) {
            let mut alive = true;
            let mut chunk = [0u8; 4096];
            loop {
                match p.stream.read(&mut chunk) {
                    Ok(0) => {
                        alive = false;
                        break;
                    }
                    Ok(n) => p.buf.extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(_) => {
                        alive = false;
                        break;
                    }
                }
            }
            while let Some(pos) = p.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = p.buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line).into_owned();
                if line.trim().is_empty() {
                    continue;
                }
                let reply = match control::handle_ext_line(self, &line) {
                    Some(ExtReply::Subscribe) => {
                        if let Ok(clone) = p.stream.try_clone() {
                            srv.subscribers.push(clone);
                        }
                        serde_json::json!({"kind": "ok"})
                    }
                    Some(ExtReply::Json(v)) => v,
                    None => {
                        serde_json::to_value(control::handle_line(self, &line)).unwrap_or_default()
                    }
                };
                let mut out = reply.to_string();
                out.push('\n');
                if p.stream.write_all(out.as_bytes()).is_err() {
                    alive = false;
                    break;
                }
            }
            if alive && p.buf.len() < 1024 * 1024 {
                keep.push(p);
            }
        }
        srv.peers = keep;
        self.control = srv;
    }

    /// Tell subscribers what changed since the last call.
    pub fn flush_ipc_events(&mut self) {
        if !self.control.has_subscribers() {
            self.ipc_new.clear();
            return;
        }
        let mut lines: Vec<String> = self
            .ipc_new
            .drain(..)
            .map(|id| {
                serde_json::json!({"kind":"event","scope":"window","change":"new","id":id})
                    .to_string()
            })
            .collect();
        if self.ipc_dirty {
            self.ipc_dirty = false;
            let sig = serde_json::json!([
                self.wm.window_infos(),
                self.wm.workspace_infos(),
                self.wm.active_mode().as_str()
            ])
            .to_string();
            if sig != self.ipc_last {
                self.ipc_last = sig;
                lines.push(
                    serde_json::json!({"kind":"event","scope":"window","change":"change"})
                        .to_string(),
                );
            }
        }
        if lines.is_empty() {
            return;
        }
        let mut payload = lines.join("\n");
        payload.push('\n');
        self.control.broadcast(&payload);
    }
}

impl ControlTarget for Glaze {
    fn windows(&self) -> Vec<WindowInfo> {
        self.wm.window_infos()
    }
    fn workspaces(&self) -> Vec<WorkspaceInfo> {
        self.wm.workspace_infos()
    }
    fn activate(&mut self, id: &str) -> bool {
        Glaze::activate(self, id)
    }
    fn close(&mut self, id: &str) -> bool {
        Glaze::close(self, id)
    }
    fn set_layout(&mut self, scope: LayoutScope, request: ModeRequest) -> LayoutMode {
        self.wm.set_layout(scope, request);
        self.apply();
        self.wm.active_mode()
    }
    fn workspace_count(&self) -> u32 {
        self.wm.workspace_count()
    }
    fn minimize(&mut self, id: &str) -> bool {
        let ok = self.wm.minimize(id);
        if ok {
            self.apply();
        }
        ok
    }
    fn restore(&mut self, id: &str) -> bool {
        Glaze::activate(self, id)
    }
    fn set_maximized(&mut self, id: &str, on: Option<bool>) -> bool {
        let Some(w) = self.wm.get(id) else {
            return false;
        };
        let target = on.unwrap_or(!w.maximized);
        if self.wm.set_maximized(id, target) {
            self.apply();
        }
        true
    }
    fn set_fullscreen(&mut self, id: &str, on: Option<bool>) -> bool {
        let Some(w) = self.wm.get(id) else {
            return false;
        };
        let target = on.unwrap_or(!w.fullscreen);
        if self.wm.set_fullscreen(id, target) {
            self.apply();
        }
        true
    }
    fn move_to_workspace(&mut self, id: &str, workspace: u32) -> bool {
        if self.wm.get(id).is_none() {
            return false;
        }
        self.wm.move_to_workspace(id, workspace);
        self.apply();
        true
    }
    fn window_state(&self, id: &str) -> Option<(bool, bool, bool)> {
        self.wm
            .get(id)
            .map(|w| (w.maximized, w.fullscreen, w.minimized))
    }
    fn layout_mode(&self, workspace: Option<u32>) -> LayoutMode {
        self.wm
            .layout
            .mode_for(workspace.unwrap_or_else(|| self.wm.active_workspace()))
    }
    fn set_frame_colors(&mut self, c: &FrameColorsMsg) -> bool {
        match Palette::from_tokens(c) {
            Some(p) => {
                info!(focused_bg = %c.focused_bg, "frame colours from the shell");
                self.set_palette(p);
                true
            }
            None => false,
        }
    }
    fn exit(&mut self) {
        info!("log out requested over the control socket");
        self.running = false;
    }
    fn lock(&mut self) {
        self.start_locker();
    }
    fn is_locked(&self) -> bool {
        self.locker.is_some()
    }
    fn set_minimize_rects(&mut self, namespace: &str, rects: &[RectMsg]) -> bool {
        let Some(origin) = self
            .docks
            .iter()
            .find(|d| d.spec.as_ref().is_some_and(|s| s.namespace == namespace))
            .map(|d| (d.rect.x, d.rect.y))
        else {
            return false;
        };
        self.minimize_rects = rects
            .iter()
            .filter(|r| r.w > 0 && r.h > 0)
            .map(|r| {
                (
                    r.id.clone(),
                    Rect::new(origin.0 + r.x, origin.1 + r.y, r.w, r.h),
                )
            })
            .collect();
        true
    }
    fn outputs(&self) -> serde_json::Value {
        self.outputs_json()
    }
    fn set_output(
        &mut self,
        _name: &str,
        _setting: &OutputSetting,
        _save: bool,
    ) -> Result<(), String> {
        Err("changing displays is not supported on X11 yet".into())
    }
}
