# Glaze Core research

What GlazeDE costs today on a small machine, and what a lighter "Glaze Core" can cut. Measured on 2026-12-17 against the Taoci amd64 slim live ISO (built 2026-12-03, Glaze from `/usr/local`), booted in QEMU/KVM with 2 GB RAM, 2 vCPUs, `virtio-vga` and no GPU acceleration, so Mesa falls back to llvmpipe. That is the worst case Glaze Core is for, and also roughly what a 2010-era laptop with a broken or unsupported GPU looks like.

Sources are marked as `[code]` (file in this repo), `[taoci]` (file in taocilinux/taoci-gnu-linux), `[run]` (measured in the VM above) or a URL. PSS is proportional set size from `/proc/<pid>/smaps_rollup`, which splits shared library pages fairly between processes, so the numbers add up.

## What the session runs

`glaze-session` starts a compositor, `glaze-service --serve`, a polkit agent and `glaze-shell`, in that order, and respawns the shell on failure [code: `crates/glaze-session/src/lib.rs:154-193`, `crates/glaze-session/src/main.rs:280-287`]. The compositor is sway unless `~/.config/glaze/session-backend` says `glaze`, and the live ISO ships without that file, so the ISO runs sway [taoci: `glaze/packaging/taocilinux/image/config/includes.chroot/etc/skel/.bash_profile:11-16`; run: `glaze-session run --backend sway`].

On top of that, systemd's user manager starts PipeWire, WirePlumber, pipewire-pulse, mpris-proxy, gvfsd and three xdg-desktop-portal processes (portal, portal-gtk, portal-wlr) plus the document and permission stores [run].

## Idle RAM, default session (sway backend, llvmpipe)

Taken about 3 minutes after autologin, nothing open [run]:

| Process | PSS (MB) | Notes |
|---|---|---|
| glaze-shell | 218 | 165 MB of it anonymous; 136 MB on a fresh restart, so about 80 MB is growth after startup |
| sway | 84 | `kms_swrast` EGL, llvmpipe |
| xdg-desktop-portal-wlr | 25 | only screen sharing and screenshots use it |
| xdg-desktop-portal-gtk + portal | 16 | file chooser and settings |
| polkit-mate-authentication-agent-1 | 9 | |
| PipeWire, WirePlumber, pipewire-pulse | 15 | |
| glaze-service | 1.2 | |
| glaze-session | 0.7 | |
| Everything else in the user session | about 10 | systemd --user, dbus, gvfsd, stores |

System view: 619 MB used of 1973 MB, 1354 MB available [run: `free -m`]. Root services worth naming: unattended-upgrades 34 MB RSS, NetworkManager 20 MB, cups-browsed 16 MB, udisksd 14 MB, cupsd 9 MB [run: `ps -eo rss`].

Boot to `graphical.target` took 6.5 s (2.6 s kernel, 3.9 s userspace), and every session process had started within one second of autologin [run: `systemd-analyze`, `ps -o lstart`]. Startup time is not the problem on this class of machine, memory is.

### Why the shell is so big

The shell's largest mappings are `[heap]` 143 MB, `libLLVM.so.19.1` 58 MB and `libgallium` 12 MB [run: smaps]. That is GTK's GPU renderer running on llvmpipe: LLVM is loaded to JIT shaders and the heap holds llvmpipe's render targets and glyph caches. GTK 4.18.6 is in the image [run: `libgtk-4.so.1.1800.6`]. GTK documents `GSK_RENDERER=cairo` as the fallback renderer and lists `gl`, `ngl` and `vulkan` as the GPU ones (https://docs.gtk.org/gtk4/running.html). The GTK blog says the older `gl` renderer suits very old hardware better because it makes fewer demands on the GPU (https://blog.gtk.org/2024/01/28/new-renderers-for-gtk/).

glaze-shell PSS after 25 s, restarted with each renderer in the same session [run]:

| `GSK_RENDERER` | PSS (MB) | Anonymous (MB) |
|---|---|---|
| unset (GTK default) | 136 | 84 |
| `ngl` | 166 | 117 |
| `gl` | 152 | 100 |
| `vulkan` | 138 | 79 |
| `cairo` | 31 | 9 |

With cairo the panel, desktop icons, Start menu tiles and the paper grain texture all drew correctly [run: screenshot of the open Start menu]. Animation smoothness on cairo was not measured.

## Native compositor instead of sway

Switching the same VM to `glaze-compositor --backend udev` [run]:

| Process | PSS (MB) |
|---|---|
| glaze-compositor | 86 (llvmpipe, `low_power=true` picked automatically) |
| Xwayland | 31, started with the compositor even with no X clients |
| glaze-shell | 135 |

The compositor already detects a software GL renderer and turns off shadow strips and scaled open/close animations [code: `crates/glaze-compositor/src/render.rs:172-175, 395, 804-820`; `crates/glaze-compositor/src/anim.rs:119-131, 342`]. `GLAZE_LOW_POWER=1` forces that path, `GLAZE_XWAYLAND=0` turns Xwayland off [code: `render.rs:813`, `xwayland.rs:38`]. sway starts Xwayland only when an X client connects, so it had no Xwayland process [run].

The compositor's render path is written against `GlesRenderer` and `GlesTexture` (33 references across `render.rs`, `state.rs`, `backend/udev.rs`, `backend/winit.rs`) and the Smithay features list has `renderer_gl` but not `renderer_pixman` [code: `crates/glaze-compositor/Cargo.toml`]. Smithay ships a pixman CPU renderer as a default feature and Anvil builds it (https://docs.rs/crate/smithay/latest/features, https://raw.githubusercontent.com/Smithay/smithay/master/anvil/Cargo.toml). niri shows what happens when a compositor hardcodes GL textures: no software rendering until the render path is made generic (https://github.com/YaLTeR/niri/issues/218).

## The light end of what already works

sway on wlroots' pixman renderer (`WLR_RENDERER=pixman`) with the shell on cairo, fresh login, nothing open [run]:

| Process | PSS (MB) |
|---|---|
| sway (pixman) | 15 |
| glaze-shell (cairo) | 34 |
| portals (3) + stores | 21 |
| polkit agent | 9 |
| everything in the user session | 104 total |

System used memory fell from 619 MB to 404 MB, available rose from 1354 MB to 1569 MB [run]. The desktop drew correctly. This needs no code change, only two environment variables, which makes it the floor for Glaze Core on hardware without usable GL.

## Disk and packages

The slim image has 1040 packages and 2987 MB installed [run: `dpkg-query`]. Glaze itself is small: 26 MB of binaries in `/usr/local/bin` (compositor 12 MB, shell 5.6 MB, settings 3.6 MB, CLI 2 MB, service 1 MB, session 0.7 MB, toplevel-ctl 0.8 MB) plus 23 MB of data in `/usr/local/share/glaze`, of which 22 MB is wallpapers [run; code: `du assets/`].

Glaze is not a Debian package on Taoci yet. `stage.sh` copies the binaries into `includes.chroot/usr/local` and the runtime libraries are listed by hand in `taoci.list.chroot` [taoci: `glaze/packaging/taocilinux/image/stage.sh`, `config/package-lists/taoci.list.chroot`]. The only Glaze package with real dependency metadata is the Kedi one [code: `packaging/kedilinux/glazede/pspec.xml`]. `taoci-base` Depends only on base files and Recommends flatpak, fwupd, plocate, rsyslog, earlyoom, unattended-upgrades and similar [taoci: `deb/taoci-base/DEBIAN/control`].

Large installed packages in the slim image, KB [run]:

| Package | Size | Glaze needs it? |
|---|---|---|
| firefox (Mozilla repo) | 336883 | no, it's an app |
| mesa-vulkan-drivers | 81104 | no, Glaze uses GL or nothing |
| fonts-noto-core | 42551 | partly, for non-Latin scripts |
| adwaita-icon-theme | 13448 | yes, fallback icons |
| fwupd | 11580 | no |
| libgtk-4-1 | 11261 | yes |
| calamares | 11072 | live ISO only |
| fonts-noto-color-emoji | 11013 | no |
| flatpak | 8431 | no |
| file-roller | 4910 | no |
| blueman | 4167 | no, if Bluetooth stays in Settings |
| xwayland | 2472 | only for X apps |
| cliphist | 2065 | no |

`--slim` already drops the 12 heavy apps (LibreOffice, GIMP, Inkscape, VLC, Thunderbird and so on), which the builder says saves about 1.5 GB of ISO [taoci: `image/build.sh`, `config/package-lists/taoci-extra.list.chroot`].

## How other desktops split light and full

Debian's `xfce4` Depends only on the core desktop (xfwm4, panel, session, settings, xfdesktop, Thunar, appfinder) and puts the apps in `task-xfce-desktop` Recommends and `xfce4-goodies` (https://packages.debian.org/trixie/xfce4, https://packages.debian.org/trixie/task-xfce-desktop, https://packages.debian.org/trixie/xfce4-goodies). KDE does the same with cumulative tiers: `kde-plasma-desktop`, then `kde-standard`, then `kde-full` (https://packages.debian.org/trixie/kde-plasma-desktop, https://packages.debian.org/trixie/kde-standard, https://packages.debian.org/trixie/kde-full). Neither ships a second desktop binary for the light variant, it's the same desktop with fewer packages.

Raspberry Pi OS moved from Wayfire to labwc because labwc fits weak graphics hardware better and runs as fast as X on old Pis (https://www.raspberrypi.com/news/a-new-release-of-raspberry-pi-os/). labwc gets there by skipping animations and visual extras (https://raw.githubusercontent.com/labwc/labwc/master/README.md). Fedora's Sway spin is sway plus small standalone tools (https://fedoraproject.org/spins/sway/). No primary source publishes idle RAM for labwc, sway, Xfce or LXQt, so Glaze Core has to set and check its own numbers.

## What can be cut

Biggest win first, measured where possible:

1. Shell on `GSK_RENDERER=cairo` when GL is software: 105 to 185 MB [run]. Works today with an environment variable, needs a check of animation frame times.
2. Compositor on a CPU renderer when GL is software: 70 MB for sway on pixman [run]. glaze-compositor needs a pixman render path first.
3. Lazy Xwayland in glaze-compositor: 31 MB [run]. sway already does this.
4. Drop xdg-desktop-portal-wlr from the default session: 25 MB [run]. Screen sharing and portal screenshots stop working, `grim` still works.
5. Root services that are off-topic on a 2 GB machine: unattended-upgrades as a resident daemon, cups-browsed and cupsd, udisksd until something mounts. About 60 to 70 MB RSS combined [run], less in PSS.
6. Packages: mesa-vulkan-drivers, fonts-noto-color-emoji, fwupd, flatpak, blueman, cliphist, file-roller. About 120 MB installed [run], more with Firefox swapped for a lighter default browser.
7. Wallpapers: 22 MB on disk, ship one [code: `assets/wallpapers`].

Things not worth cutting: glaze-service (1 MB), glaze-session (under 1 MB), the polkit agent (9 MB, needed for the installer and Store). The settings app only costs memory while open.

## Not measured

- Animation frame times on the cairo shell and on sway pixman.
- A real old laptop (Intel GMA or similar) with working but weak GL, where `ngl` may be fine and cairo slower.
- RAM with apps open, Firefox in particular, which will dwarf the desktop.
- glaze-shell memory growth over hours (136 to 218 MB in 3 minutes suggests growth worth chasing).
- aarch64. The VM was x86_64 only.
- In this run Ctrl+Alt+F9 sent from QMP did not switch VT under glaze-compositor, although `change_vt` exists [code: `crates/glaze-compositor/src/backend/udev.rs:937`]. Not followed up.

## Shell drawn by the compositor, and what animations cost on the CPU

The question here: could the shell (panel, Start menu, taskbar, tray, desktop icons) be drawn by glaze-compositor itself in Rust, with no GTK client, and still animate?

The compositor already does part of this. It rasterizes window title text on the CPU with `ab_glyph` and draws the frames, title bars and hairlines itself [code: `crates/glaze-compositor/src/frame.rs:21, 755, 816`]. It already has a time-based, retargetable tween engine with easings and per-intensity durations (open 180 ms, close 230 ms, popup 140 ms, workspace 260 ms), and a slow frame skips ahead instead of slowing the motion down [code: `crates/glaze-compositor/src/anim.rs:1-30`; `docs/design/animations.md`]. The motion rules already limit animation to opacity and translate on large surfaces [code: `docs/design/animations.md` section 1].

Pixman is the CPU compositing library under wlroots' pixman renderer and Smithay's `renderer_pixman` (https://docs.rs/crate/smithay/latest/features). I measured it directly with a small C program against Debian forky's libpixman, composing cached ARGB layers onto a 1280x800 output, 300 frames each, pinned to one core of an i7-13620H [run: `bench/pb.c` on the build host]:

| Frame | ms per frame (SSE2/SSSE3) | ms per frame (SIMD off) |
|---|---|---|
| Full redraw, wallpaper + window + panel | 0.29 | 0.30 |
| Start menu slide + fade, 660x720 | 0.45 | 2.23 |
| Window open rise + fade, 900x600 | 0.51 | 2.56 |
| Window open with 0.94 scale, bilinear | 1.17 | 3.78 |
| Workspace slide, two full-screen layers | 0.20 | 0.20 |
| Tile hover fade, 200x100 | 0.015 | 0.09 |

Every x86_64 CPU has SSE2, and pixman has NEON paths for aarch64. Even if an old Core 2 or Atom is ten times slower than this core, the menu and window animations stay around 5 ms a frame and the scaled open around 12 ms, inside the 16.7 ms budget for 60 Hz. What made the default session heavy was emulating a GPU through llvmpipe (libLLVM loaded into every GL process, 100 MB+ of heap per GTK client, see above), not the animations themselves.

The conditions for this to hold:
- Each shell element is rendered once into a cached layer and only re-rasterized when its content changes. Animation frames only blend and move cached layers.
- Damage tracking limits each frame to the union of the old and new rectangles.
- Opacity and translate everywhere, scale only on small elements or as an optional extra on window open. No blur, no animated shadows. Static shadows can be pre-rendered nine-patch images.
- Text shaping. `ab_glyph` doesn't shape, so Arabic, Indic scripts and ligatures need a shaper such as `rustybuzz`/`swash` (or `cosmic-text`, which bundles both) before the Start menu can list arbitrary app names.

What a compositor-drawn shell gives up compared to GTK: AT-SPI accessibility (screen readers read GTK widgets today, a custom shell has to implement it, for example through AccessKit), input methods in the search field, and the 12,474 lines of `apps/glaze-shell` would have to be rewritten. The GTK-free logic in `glaze-shell-core` (5,633 lines: taskbar model, launcher model, status feed) can be reused as it is [code: line counts via `wc -l`].
