<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/glaze-lockup-on-dark.svg">
  <img src="assets/glaze-lockup.svg" alt="Glaze" width="300">
</picture>
</p>

# GlazeDE

Glaze is the desktop environment for Taoci GNU/Linux, a native Wayland desktop laid out like Windows 2000, taskbar and start menu included, drawn in a flat cut-paper style with ink accents.

It's written in Rust with a GTK4 shell (`gtk4-layer-shell`) and its own Smithay compositor, with Sway kept as a fallback. It runs on `x86_64` and `aarch64`, it's the default desktop on Taoci, and it's packaged for KediLinux too. `Glaze Celadon` is the default theme, Taoci defaults to `Glaze Clay`, and `Glaze Classic` is the older heritage look. No Electron, no HTML, no proprietary assets.

## Layout

- Compositor and windows: `glaze-compositor` (Smithay, winit and DRM/udev, server-side frames), `glaze-x11` (the same window management and animations on Xorg), `glaze-wm` (snapping, tiling, workspaces, keybindings, frames), `glaze-backend` (Glaze socket, Sway IPC, wlr-foreign-toplevel).
- Shell and apps: `apps/glaze-shell` (panel, start menu, menus, desktop surface), `apps/glaze-settings` and `apps/glaze-files` use separate GTK4 workspaces. Their GTK-free logic lives in `glaze-shell-core` and `glaze-desktop`.
- Session and services: `glaze-session` (environment, component supervisor, session restore), `glaze-service` (app registry, search, launch, notifications and tray, control socket), `glaze-power`, and the `glaze` CLI in `glaze-cli`.
- Shared core: `glaze-common` (config, IPC, XDG paths), `glaze-design` (tokens, GTK CSS, motion), `glaze-state`, `glaze-cache`, `glaze-i18n`, `glaze-a11y` (WCAG 2.2 AA contrast audit), plus `taoci-care` for Taoci's self-repair jobs.
- Artwork: `assets/` (original wallpapers, ink icons, brand SVGs) and `themes/` (bundled theme token files).
- Packaging: `packaging/taocilinux` (session profile and the live ISO recipe), `packaging/kedilinux`, `packaging/sway` (the fallback compositor config), and `packaging/fedora`, an old RPM spec kept for reference.

The full map is in [`docs/architecture.md`](docs/architecture.md).

## Build and test

The portable crates build and test on macOS, Linux and Windows:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

On Linux with the GTK4 dev libraries, `./scripts/build.sh` builds the workspace and the GTK4 apps, and `./scripts/test.sh` runs the checks above plus the a11y audit (`cargo run -p glaze-a11y --bin glaze-a11y-report`), cross-target and GTK checks. `./tests/smoke.sh` is a quick portable smoke test. `./scripts/run-nested.sh` opens the panel and launcher in a nested window, and `./scripts/vm/sync-build.sh` syncs and builds inside the Taoci QEMU VM.

## Current state

The default desktop has the full-width taskbar and the two-pane launcher, and its default tiles and pins prefer installed Taoci apps. Custom pins and tile groups are saved in the user's Glaze config and state.

On the Debian ARM64 dev VM, `scripts/vm/sync-build.sh` uses `~/glaze`, and `scripts/vm/m4-build.sh --release` builds and deploys that checkout for the separate tty2 compositor session. The shell has been run there on both Sway and Glaze's own DRM compositor.

There's also an Xorg session, "Glaze (X11)", run by `glaze-x11`. It's tested under Xvfb so far, see [`docs/x11.md`](docs/x11.md).

## Docs

[`GLAZE.md`](GLAZE.md) (spec) · [`ROADMAP.md`](ROADMAP.md) · [`docs/user-guide.md`](docs/user-guide.md) · [`docs/decisions.md`](docs/decisions.md) · [`docs/visual-spec.md`](docs/visual-spec.md) · [`docs/testing.md`](docs/testing.md) · [`docs/x11.md`](docs/x11.md) · [`docs/adr/`](docs/adr/)

MIT licensed, see [`LICENSE-MIT`](LICENSE-MIT). The page icons in Settings are Google's Material Icons, under [Apache 2.0](apps/glaze-settings/resources/icons/material/LICENSE).
