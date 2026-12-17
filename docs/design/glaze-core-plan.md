# Glaze Core plan

Glaze Core is GlazeDE for old and low-RAM machines: same shell, same look, fewer moving parts. The measurements behind this plan are in `glaze-core-research.md`. Nothing here is built yet, and the open questions at the end need answers before anything is.

## The short version

The desktop's own code is small (26 MB of binaries, glaze-service and glaze-session under 2 MB of RAM together). Almost all of the cost on a weak machine is GPU rendering done on the CPU: with llvmpipe, glaze-shell sits at 136 to 218 MB and sway at 84 MB. Switching the shell to GTK's cairo renderer and sway to wlroots' pixman renderer takes the whole user session down to 104 MB and system memory in use from 619 MB to 404 MB on a 2 GB VM, with no code changes. So Glaze Core is mostly a profile and a package set, not a second desktop.

## How Glaze Core relates to GlazeDE

Option A, a runtime profile in the same binaries. `config.toml` gets `profile = "auto" | "full" | "core"`. With `core`, glaze-session sets `GSK_RENDERER=cairo` for GTK clients it starts, picks a CPU renderer for the compositor, keeps motion on, skips optional components and leaves Xwayland lazy. `auto` picks `core` when the machine has software GL or under about 3 GB of RAM. One codebase, one set of binaries, one thing to test. The catch is that every feature has to keep working in both modes.

Option B, a separate session entry. A second `wayland-sessions/glaze-core.desktop` ("Glaze Core") that runs `glaze-session run --profile core`. Users can pick it at login or from the boot menu, like the existing `taoci.session=sway` safe-graphics entry. Cheap on top of A, and it makes Core visible.

Option C, a separate build. Cargo features that compile out Settings pages, the compositor's animation code and so on. The binaries are only 26 MB, so this saves a few MB of disk and close to nothing in RAM, and it doubles the build and test matrix. Not worth it.

Option D, package tiers. Split the Debian packaging the way Xfce and KDE do it: `glaze-core` Depends on the session, shell, service, settings and the minimum plumbing, `glazede` Depends on `glaze-core` plus the heavier extras, and the Taoci task or ISO list adds the apps. Needs Glaze to become a real `.deb` on Taoci first, which it isn't today (`stage.sh` copies it into `/usr/local`).

Recommendation: A plus B plus D. One codebase with a runtime profile, a "Glaze Core" session entry, and a `glaze-core` metapackage that `glazede` builds on. Skip C.

## What the Core shell is written in

Rust, drawn inside glaze-compositor. The panel, Start menu, taskbar, tray, clock, switcher and desktop icons become compositor-owned layers instead of a GTK4 client. That removes the second process, the Wayland round trips between shell and compositor, and GTK's renderer, which is where the 136 to 218 MB went. Rust is already as fast as C here, and the hot path is pixman's SIMD code either way, so another language buys nothing.

Rendering: Smithay's pixman renderer on machines without usable GL, `GlesRenderer` where GL is real, the same scene for both. Text through `cosmic-text` (shaping plus glyph cache), shapes through `tiny-skia`, both pure Rust. Each element is rasterized once into a cached layer and redrawn only when its content changes.

Animations stay. The compositor's tween engine already drives open, close, minimise, workspace, popup and hover motion, and the pixman benchmark in the research doc puts a Start menu slide-and-fade at 0.45 ms a frame and a window open at 0.51 ms on one core. The rules: opacity and translate on big surfaces, scale only on small ones, no blur, pre-rendered shadows. "Motion off" becomes a preference instead of the price of Core.

Core gets its own lightweight `glazecore-settings` (see below). The GTK4 Glaze Settings stays for full GlazeDE.

Long term this shell can replace the GTK one in GlazeDE too, since it's faster on real GPUs as well. Building it as Core first keeps the GTK shell as the fallback while it catches up.

## Shell layout and look (decided 2026-12-17)

- Layout follows the Windows 10 desktop: Start button at the far left, search, Task View, pinned and running apps, empty space, tray, two-line clock, notifications button, a thin show-desktop strip at the right edge. The Start button shows the distribution logo from `os-release` `LOGO=` (`taoci-logo` on Taoci), drawn white.
- Dark mode close to AMOLED black, with Windows 10 dark UI colours: taskbar `#060606` at 94 % opacity, menus `#0c0c0c` to `#111111`, borders `#262626` to `#2e2e2e`, text `#f2f2f2`, secondary text `#a6a6a6`, accent `#0078d7`. No paper texture.
- Minimal white line icons (1.4 to 1.5 px strokes) for the taskbar and tray.
- Defaults: the search box is shown, app buttons are icons only. Both can be changed from the taskbar's right-click menu and from Settings: Search is Hidden, Icon or Search box; Taskbar buttons are Always icons only, Labels when there is room, or Always show labels. The running app gets an accent underline, other running apps a grey one.
- Start menu: one alphabetical app list with letter headings, and a narrow rail with account, Settings and power at the bottom. No tiles.
- Default wallpaper: "sun rays inside cave" by Bruno van der Kraan (Unsplash `v2HgNzRDfII`, Unsplash License), in `assets/wallpapers/core/cave-sun-rays.jpg` at 4906x3258, 1 MB, credited in `assets/LICENSE.md`. Ship a 2560 px copy too, decoding 16 megapixels at login costs RAM and time on a 2 GB machine.
- Settings: a separate, lightweight `glazecore-settings` app instead of the GTK4 Glaze Settings, so Core has no GTK at all in its default session. Layout copies the Windows 10 Settings app in dark: grey nav pane with Home, search, a category heading and icon rows, black content pane with label-over-switch rows and On/Off text, help links on the right. First pages: Start and Taskbar. How it is drawn (compositor-side like the shell, or a small client on the same Rust UI code) is still open.

## Targets

Measured on the 2 GB, 2 vCPU, no-GPU VM, idle three minutes after login, nothing open:

| Metric | GlazeDE today | Glaze Core target |
|---|---|---|
| User session PSS | about 380 MB | 120 MB or less (104 MB measured with env vars only) |
| System memory in use | 619 MB | 400 MB or less |
| glaze-shell PSS | 136 to 218 MB | 40 MB or less |
| Compositor PSS | 84 MB (sway) / 86 MB (glaze) + 31 MB Xwayland | 20 MB or less, no Xwayland until needed |
| Installed size, ISO without apps | 2987 MB | 2.3 GB or less |
| Boot to desktop | 6.5 s | no worse |

Minimum hardware to state publicly once verified: 2 GB RAM, any x86_64 or aarch64 CPU from the last 15 years, no GPU acceleration needed. Recommended: 4 GB.

## What Core users lose

- Nothing on animation. Opacity and translate motion stays on, including on software rendering. Blur never existed, and scaled window opens are optional on very slow CPUs.
- Window shadows on software rendering, as today.
- Screen sharing and portal screenshots (no xdg-desktop-portal-wlr by default). `grim` and the shell's own screenshot path still work.
- X11 apps start a second or so slower the first time, while Xwayland starts.
- Network printer auto-discovery (no cups-browsed by default), Flatpak, firmware updates through fwupd, the Bluetooth tray applet (Bluetooth stays in Settings if Settings covers it), color emoji, and all but one wallpaper. Each comes back with one package install.

Core users keep the full shell layout, Start menu, taskbar, tray, Settings, themes, light and dark mode, snapping and the Taoci apps.

## Work, in order

0. Compositor-drawn shell: scene of cached layers in glaze-compositor, pixman and GL backends, panel and taskbar first, then the Start menu, tray, switcher and desktop icons, reusing `glaze-shell-core` for the models. Screen reader support through AccessKit and input method support in search before it ships. This is the big job, the steps below can land in parallel.
1. Profile plumbing. `profile` in `glaze-common` config, `--profile` on `glaze-session`, environment for GTK and wlroots, Settings page to switch it. Decide `auto` from the DRM driver and `/proc/meminfo` before the compositor starts. Small, and it gets Core running on the sway backend right away.
2. Shell checks on cairo. Frame times for the Start menu, taskbar hover and the switcher with `motion.log_frame_times`, plus a look for anything that renders wrong without GL. Fix the glaze-shell growth from 136 to 218 MB in the first minutes, which hits both variants.
3. Lazy Xwayland in glaze-compositor, start it on the first X client like sway does. Saves 31 MB in both variants.
4. CPU renderer in glaze-compositor. Make the render path generic over Smithay's `Renderer` instead of `GlesRenderer`, enable `renderer_pixman`, pick pixman on software GL. The biggest code job here, about 33 GL-specific call sites. Until it lands, Core uses the sway backend.
5. Debian packaging for Glaze on Taoci: `glaze-core`, `glazede`, and moving the runtime libraries out of `taoci.list.chroot` into real Depends.
6. Core package list and ISO. A `taoci-core.list.chroot` without the extras in the research doc, a `build.sh --core` variant (or `--slim` becomes Core, see questions), a "Glaze Core" boot menu entry.
7. A repeatable measurement script under `scripts/vm/` that boots an ISO with 2 GB and prints the table above, so the targets stay checked.

Milestone 1 of step 0 (profile, compositor-drawn taskbar and Start, right-click options, lazy Xwayland) is in, with screenshots from the 2 GB VM in `glaze-core-m1/`: [desktop](glaze-core-m1/desktop.png), [Start](glaze-core-m1/start.png), [right-click menu](glaze-core-m1/menu.png), [search as an icon](glaze-core-m1/search-icon.png).

Steps 1 and 2 alone get most of the win. Steps 3 and 4 also make GlazeDE lighter on real hardware.

## Open questions

- Should `--slim` become the Core ISO, or should there be three ISOs (full, slim, core)? Three ISOs triple the build and test time on the build host.
- Is `auto` the default (Core switches on by itself on weak machines), or does Core only run when picked at login or install?
- Which browser does a Core ISO ship? Firefox is 337 MB installed and will use more RAM than the whole desktop.
- Do Core users keep Flatpak and the Taoci Store? The Store needs Flatpak.
- Should step 4 (pixman in glaze-compositor) block the first Core release, or is Core on the sway backend fine to ship first?
- How does this sit with the privacy tiers (`taoci-privacy`, `-plus`, `-full`)? Core is about weight, the tiers about policy, so they should be independent package choices, but the ISO matrix could get large.
