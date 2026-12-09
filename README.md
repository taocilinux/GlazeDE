# Glaze

Development happens in [taocilinux/GlazeDE](https://github.com/taocilinux/GlazeDE).

A native Wayland desktop environment for **Taoci GNU/Linux** (Debian 13, `aarch64` primary, `x86_64` secondary).
Windows 2000 desktop structure, evolved into a flat cut-paper look with ink accents (`Glaze Clay` default, `Glaze Classic` heritage variant).

Rust core, GTK4 shell (`gtk4-layer-shell`), staged compositor (Sway fallback -> native Smithay `glaze-compositor`).
No Electron, no HTML, no proprietary assets.

## Layout

```text
crates/glaze-design/       design tokens, GTK CSS emission, theme overrides, textures, motion
crates/glaze-common/       config, models, IPC protocol, XDG paths (re-exports design tokens)
crates/glaze-service/      app registry, search, launch, notifications/tray, control socket
crates/glaze-session/      session environment, component supervisor, session restore
crates/glaze-compositor/   native Smithay compositor (winit + DRM/udev) + SSD frames
crates/glaze-backend/      compositor backends (Glaze socket, Sway IPC, wlr-foreign-toplevel)
crates/glaze-shell-core/   GTK-free shell logic (launcher, panel, taskbar, tray, status feed)
crates/glaze-cli/          the `glaze` CLI
crates/glaze-desktop/      desktop icons, grid, context menus
crates/glaze-wm/           snapping, tiling, workspaces, keybindings
crates/glaze-state/        recents and frecency
crates/glaze-cache/        registry cache
crates/glaze-i18n/         locale detection and catalogues
crates/glaze-a11y/         accessibility descriptors and WCAG 2.2 AA contrast audit
crates/glaze-power/        session/power actions with confirmation
apps/glaze-shell/          panel, start menu, menus, desktop surface (own workspace: needs GTK4)
apps/glaze-settings/       native GTK4 settings app (own workspace)
themes/                    bundled theme token files
assets/                    original wallpapers, ink icons, brand SVGs
packaging/taocilinux/       TaociLinux session profile, Sway/helper bins, live-build ISO recipe
packaging/sway/            Glaze-owned Sway config (fallback compositor)
packaging/fedora/          legacy RPM spec (reference only)
scripts/                   build, test, install-session, run-nested, VM harness
tests/                     portable smoke script and desktop fixtures
docs/                      architecture, decisions, overhaul plan, visual spec, man pages, ADRs
```

## Build and test

Portable crates build and test on any host (macOS, Linux, Windows):

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p glaze-a11y --bin glaze-a11y-report
./tests/smoke.sh
```

Full Linux/VM workflow (builds GTK4 apps and runs inside the TaociLinux QEMU VM):

```bash
./scripts/build.sh              # workspace + GTK4 apps (on Linux with GTK4 dev libs)
./scripts/test.sh               # fmt, clippy, tests, a11y audit, cross-target & GTK checks
./scripts/vm/sync-build.sh      # sync and build inside the TaociLinux VM
./scripts/run-nested.sh         # panel + launcher in a nested window
```

## Current desktop

The default desktop uses the full-width Glaze taskbar and two-pane launcher. Default launcher tiles and taskbar pins prefer installed Taoci apps. Custom app pins and tile groups are stored in the user's Glaze configuration and state.

On the Debian ARM64 development VM, `scripts/vm/sync-build.sh` uses `~/glaze`. Run `scripts/vm/m4-build.sh --release` to build and deploy that same checkout for the separate tty2 compositor session. The VM has been used to exercise the shell on Sway and Glaze's DRM compositor. See `PROJECT_STATUS.md` for test details.

## Docs

`GLAZE.md` (specification) · `GOAL.md` · `AGENTS.md` · `docs/decisions.md` · `docs/overhaul-plan.md` · `docs/architecture.md` · `docs/visual-spec.md` · `docs/testing.md` · `docs/adr/`

## License

Glaze and its original artwork are distributed under the [MIT licence](LICENSE-MIT).
