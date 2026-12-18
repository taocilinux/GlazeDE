# GlazeDE on X11

An X11 session for GlazeDE, with our own small window manager, `glaze-x11`, so the desktop looks and behaves the same as on Wayland. Glaze Core gets the same session once it's finished.

## Why

Some people just prefer Xorg and want it as their everyday desktop (the first one to ask did, for exactly that reason). Others need X11: tools that only work there, old or legacy NVIDIA GPUs that Wayland can't drive well, remote desktop through xrdp or VNC. They should still get Glaze, not a different desktop with Glaze's taskbar stuck on top.

## Goals

- A "GlazeDE (X11)" entry at login next to the Wayland one, same config, same shell, same Settings.
- Windows behave like in glaze-compositor: stacking by default, Glaze frames with the three buttons, drag-to-edge snapping with the preview, tiling toggle, four workspaces, Alt+Tab, Super shortcuts, minimise to the taskbar.
- The same animations where the X server can composite, nothing broken where it can't.
- Works with no GPU acceleration (xrdp, VNC, old cards): CPU rendering only.

## Non-goals

- Replacing the Wayland session. Wayland stays the default and gets new features first.
- Multi-seat, touch gestures, fractional scaling on X11. Integer scaling only (`GDK_SCALE`).
- A Wayland compatibility layer inside X.

## Anti-goals (it failed if)

- The shell needs a second copy of its taskbar logic for X11.
- The window manager rewrites window rules, frames or animation curves instead of sharing them, so the two sessions drift apart.
- A missing Composite extension (some xrdp and VNC setups) leaves a black screen or a broken desktop.

## Approaches considered

1. Openbox underneath, glaze-shell on top through an EWMH backend. Quick, but windows don't snap, animate or look like Glaze. Rejected by Xavi in favour of our own.
2. Smithay's X11 backend. That runs glaze-compositor as a window inside an X session, it isn't an X11 desktop. Rejected.
3. Our own small window manager in Rust, sharing glaze-compositor's portable code. Chosen.

## How it fits together

### Shared window logic

glaze-compositor's portable modules move into the `glaze-wm` crate, unchanged apart from paths: `wm` (windows, stacking, focus, workspaces, minimise, maximise, fullscreen, Alt+Tab, keybinding actions), `frame` (insets, buttons, hit-testing, palettes, the CPU title-bar painter), `anim` (tweens, window animations, `MotionConfig`) and `control` (the control socket protocol). glaze-compositor re-exports them so its own code keeps compiling with the same paths. Both window managers then follow one rule: policy changes go through `wm`, and the backend mirrors the result onto real windows.

Two more pieces live in glaze-compositor's Linux-only `input.rs` today and get pulled out the same way, so X11 doesn't copy them: the compositor binding table (`CompAction`, `comp_binding()`) and the drag-to-edge snap decision (`drag_zone` and the preview rect from `update_snap_preview`, minus the Smithay drawing). They go into `glaze-wm` as plain functions over `wm` state. `frame` brings `ab_glyph` into `glaze-wm`; the crate description and its "no platform calls" note get updated to say it reads fonts from disk.

The task view (`overview.rs`) and the Super+Z snap panel (`snap_ui.rs`) stay Wayland-only in the first version: their keys do nothing on X11 until they're split the same way. (Builder's call, to keep the first version shippable.)

### glaze-x11

A new binary crate, `crates/glaze-x11`, on `x11rb` (pure Rust, no Xlib). It:

- Becomes the window manager (`SubstructureRedirect` on the root), reparents each managed client into a frame window and paints the frame with the shared `frame` painter through XShm or `PutImage`.
- Speaks ICCCM and the EWMH subset apps and tools rely on: `_NET_SUPPORTED`, `_NET_CLIENT_LIST(_STACKING)`, `_NET_ACTIVE_WINDOW`, `_NET_WM_STATE` (maximised, fullscreen, hidden, above, demands attention), `_NET_WM_WINDOW_TYPE` (dialogs, splash, dock, notification, utility get the right treatment), `_NET_WM_NAME`, `_NET_CURRENT_DESKTOP`, `_NET_NUMBER_OF_DESKTOPS`, `_NET_WM_DESKTOP`, `_NET_WORKAREA`, `_NET_FRAME_EXTENTS`, `_NET_CLOSE_WINDOW`, `_NET_WM_MOVERESIZE`, `_MOTIF_WM_HINTS` (no frame for windows that draw their own, like GTK4 apps), `WM_DELETE_WINDOW`, `WM_TAKE_FOCUS`, `_NET_WM_PING`.
- Grabs the same keys as glaze-compositor (`glaze_wm::Keymap::default_glaze()` plus the compositor bindings) with `XGrabKey`, including Alt+Tab with release-to-commit.
- Serves the same control socket as glaze-compositor (`$GLAZE_COMPOSITOR_SOCKET`) with the shared `control` protocol, so glaze-shell's existing `glaze` backend works on X11 with no changes.
- Handles screens through RandR the way glaze-compositor does today: `wm` knows one output and one work area. On X11 that is the primary monitor; other monitors extend the desktop and windows can be dragged there, but snapping, maximise and the shell only target the primary one. Hotplug and resolution changes update it. Real multi-monitor support is a `wm` change for both sessions and comes later. (Builder's call, matches the Wayland session.)
- Answers `get-outputs` on the control socket from RandR so Settings > Displays can show the screens. `set-output` returns a clear "not supported on X11 yet" error and Settings shows it instead of failing silently. (Builder's call.)

### Compositing and animation

When the server has Composite, Render and Damage (Xorg, Xvfb and xrdp's Xorg all do), glaze-x11 is also the compositing manager: it redirects windows off-screen and draws the screen itself with XRender into the composite overlay window. Every animation in the catalogue that is translate, scale or fade runs this way: open, close (from a snapshot `Picture`), minimise and restore to and from the task button, snap and maximise glides, workspace slide, menus and toasts fading and rising. Scale uses `XRenderSetPictureTransform` with bilinear filtering. Frame shadows are pre-rendered ARGB strips. Only damaged areas get redrawn, pacing is a 60 Hz timer.

Without Composite, or with `GLAZE_X11_COMPOSITE=0`, it runs as a plain reparenting window manager: everything works, motion is off. The same happens if the frame time stays over 25 ms for a few seconds, logged once.

### glaze-shell on X11

The shell's `gtk4-layer-shell` calls (about 30) go behind one small module, `surface`, with the same operations: namespace, layer, anchors, margins, exclusive zone, keyboard mode. On Wayland it calls `gtk4-layer-shell` as today. On X11 it writes them as a `_GLAZE_LAYER` property (JSON) on the GTK surface's X window (`gdk4-x11`). glaze-x11 reads that property and treats the window like a layer surface: places it by its anchors, keeps it in its layer, never frames it, reserves its exclusive zone in the work area and animates it like glaze-compositor does. The shell picks the path from `GdkDisplay`'s type at runtime. One build covers both sessions.

Keyboard focus matches Wayland: a layer window that asks for exclusive keyboard focus (Start, menus) gets the X input focus from glaze-x11, but glaze-x11's own `XGrabKey` grabs stay active, so Super and Alt+Tab work with Start open exactly as on Wayland. No `XGrabKeyboard` from the shell. The single-instance check stops reading `WAYLAND_DISPLAY` and uses the display name from GDK. (Builder's calls.)

The Sway-only title-bar button strips (`wincontrols.rs`) stay off, as they already are with glaze-compositor.

### Session

`glaze-session run --x11` (from `/usr/share/xsessions/glaze-x11.desktop`) starts `glaze-x11` on the display the display manager gave it, waits for the control socket, then starts the same components as the Wayland session with `GDK_BACKEND=x11` and `QT_QPA_PLATFORM=xcb`. Exiting from the shell's power menu goes through the control socket's `exit`, like on Wayland. If glaze-x11 crashes, glaze-session restarts it once (clients survive because they're reparented back to the root on exit, `XAddToSaveSet`); a second crash within a minute ends the session back to the login screen with the error in the journal. (Builder's call.)

### Locking

xsecurelock does the locking (Xavi's call). It's in Debian, and it's built so a crash in its auth or saver part can't leave the screen unlocked. glaze-x11 runs it for the control socket's `lock` request, Super+L and logind's `Lock` signal, and through `xss-lock` before suspend, so `loginctl lock-session` and the sleep inhibitor work like on Wayland. While it runs, glaze-x11 reports `is_locked` so `exit` and `test-input` stay refused. It's styled through its environment variables (Glaze dark background, the user's name, Taoci font), not patched. `xsecurelock` and `xss-lock` become dependencies of the X11 session package.

## Constraints

- Rust, same workspace and toolchain as the rest of Glaze. No Xlib, no C.
- Builds and tests run on the x86 build host (`ari@ari-mirror`), never on the Mac or a phone. Tests run under Xvfb.
- The Wayland session must not change behaviour. The module move is checked by the existing glaze-compositor tests passing unchanged.
- Public text in the usual plain voice, no AI attribution.

## Left to the builder

- Exact EWMH edge cases beyond the list above (transient stacking, modal dialogs, `_NET_WM_USER_TIME` focus stealing rules), following what Openbox and xfwm4 do.
- Whether frames use XShm or plain `PutImage` (XShm when present, the fallback for xrdp).
- Cursor shapes on resize bands (Xcursor via `x11rb` cursor helpers).
- How the integration test drives input (xdotool under Xvfb is fine).
