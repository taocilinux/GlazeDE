# Vendored Smithay 0.7.0 (Glaze patch)

Unmodified Smithay 0.7.0 from crates.io (MIT, see LICENSE.txt), minus `examples/`
and `benches/`, with one backport, one fix and one addition:

- `src/wayland/shell/wlr_layer/handlers.rs`: the layer-surface pre-commit hook
  returns early when the `zwlr_layer_surface_v1` object is no longer alive.
  Upstream fix: Smithay commit ed563d936 ("wlr_layer, session_lock: skip the
  pre-commit hook once the role object is destroyed", 2026-09-21).

- `src/wayland/session_lock/lock.rs`: `unlock_and_destroy` on a lock that was
  never granted stops after the protocol error. Smithay 0.7.0 went on and
  unlocked the session, so any client could unlock the screen.

Why the first one: gtk4-layer-shell 1.3 (KediLinux) commits the wl_surface after destroying
the layer role when a layer window is unmapped. Smithay 0.7.0 then validated the
reset state and killed glaze-shell with "width 0 requested without setting left
and right anchors".

Remove this directory and the `[patch.crates-io]` entry in the workspace
`Cargo.toml` once Glaze moves to a Smithay release containing both fixes.

Addition, for lazy Xwayland in Glaze Core: `src/xwayland/xserver.rs` gains
`XDisplaySockets::reserve` and `XWayland::spawn_reserved`, so the compositor can
grab an X display and its sockets at startup and start Xwayland only when the
first X client connects, like wlroots does. `spawn` is unchanged in behaviour.
