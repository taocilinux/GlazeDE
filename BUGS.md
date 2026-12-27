# Glaze desktop bugs

Last reviewed 27 December 2026. Done means verified locally. Release status is tracked separately.

## In progress

| Issue | Fix and verification plan |
| --- | --- |
| Pink flash on tile click | Replaced index-based accent fills with neutral tiles and a pressed outline. Holding Foot stayed neutral in the nested dark session. Check for a transient flash on release with a physical pointer. |
| Search coverage | Repeat file, calculator and keyboard checks in light mode and verify contrast after changing themes with Search open. |
| Show Desktop toggle and Sway scratchpad restore | Unit tests cover per-workspace restore, including remembered Sway scratchpad windows without a workspace. Verify the panel toggle in Sway and Core across multiple workspaces. |
| Core window snapshots | Focus and tiling unit tests verify that the comparison detects changes. Check taskbar updates during focus and layout changes in nested Core. |
| Core frame pacing | The debug build showed slow frames in nested Core. |

## Not done

| Issue | Plan |
| --- | --- |
| Live greeter testing | Verify the installed helper, administrator prompt, login appearance and reset in separate VMs for each supported greeter. |
| Physical iwd testing | Repeat the mock connection and disconnect tests on an iwd-managed adapter. |
| Native Kedi package verification | The 0.2.1 recipe builds in a Kedi x86_64 image, and the packaged desktop starts and locks in a nested session. Check login, lock, sleep and unlock on an installed Kedi. |

## Done

| Issue | Fix and checks |
| --- | --- |
| Any app could unlock the screen | The Glaze compositor accepted a second lock client while locked, and that client could unlock without a password. It refuses a second one now, and Smithay no longer unlocks on an invalid request. Reproduced with a raw Wayland client, then checked that it is refused. |
| The lock screen was a blank colour | `swaylock` shows nothing until you type. Glaze has its own lock screen now, `glaze-lock-ui`, with the clock, the user and a password field in the login theme's look. It works in both profiles, and `swaylock` stays as the fallback. Tested in nested Glaze Core on Kedi with a wrong and a right password. |
| Lock did nothing on KediLinux | The package didn't depend on `swaylock`. Added it, with `xdg-user-dirs` for the user folders and `python3` for the menu's Lock and Log out. |
| Blank session without Sway | When the compositor failed, the session went on without a display. It ends now, and a crash in the last 10 minutes no longer stops the next login. Tested with stand-in components. |
| `loginctl lock-session` did nothing in the Glaze compositor | It listens to the `Lock` signal of its logind session now. Tested on a private D-Bus, not yet on a real login. |
| `glaze-session run` started no compositor | Without `--backend` it only started the shell on machines with the full profile. It starts the Glaze compositor now, unless a Wayland display is already there. |
| User install had no lock helper | `install-session.sh` installs the four helper scripts, and keeps an edited `sway.conf` as `sway.conf.bak`. |
| Core gray blocks | Corrected logical sizes. Automated tests verified the menu and Start at 1.75× in a private nested Core session. Unit tests passed for reversal, reduced motion, input and search. |
| X11 Start and terminal shortcuts | Passed 14 X11 unit tests and 11 Xvfb tests. Shortcut tests used mock command launchers. In a full X11 session, Ctrl+Alt+T launched XFCE Terminal and Super opened and closed Start. |
| Dragging a tile left new apps without a neighbour | Block pointer moves and free resizes of tiles. Tested Settings with title and Super drags, then opened Chromium and Foot and toggled floating in nested Glaze. |
| Side snap rebounded when Settings could not fit | Respect client minimum sizes in snap targets and previews. Settings collapses its sidebar on narrow surfaces. Sampled both edges through the transition at 2160 × 1360 and verified that they settled at the midpoint without reversing. Also checked drag snap and a delayed client. |
| Restore and edge snap briefly enlarged the window | Keep the previous texture during shrink and hold the destination until the client responds. Reproduced and checked both transitions with Settings paused in nested Glaze. |
| Quick Settings obscured the clock | Shared taskbar popup placement with the calendar and notifications. Checked in nested Glaze. |
| Power mode moved the sliders while loading | Reserved the picker’s height. Verified with a three-second mock delay. |
| Notification banners covered actions and duplicated updates | Hide banners while history is open and update existing banners by ID. Verified on a private D-Bus session. |
| Start disappears on short outputs | Recompute bounds when opening and resizing, scroll the rail and collapse the tiles. Opened Start and Search at 423 × 400 logical pixels after live resize. |
| Dark Search had white rows | Applied explicit row colours, added category tabs and a result preview that hides on small outputs. Verified dark rows and Down selection with the query `fo` using automated input. |
| Chromium showed only Close in the demo | Loaded the packaged button layout into the isolated session. Verified all three controls with a fresh Chromium profile. The host profile was unchanged. |
| Settings retained inactive pages | Release inactive views, break wallpaper callback cycles and queue thumbnail loads. After visiting all 15 pages in nested debug builds, PSS fell from 78 to 63 MiB. A second pass reached 66 MiB. Verified wallpaper previews after returning. |
| Maximize and Restore icons looked reversed | Glaze's GTK 4 styling shows one square when windowed and overlapping squares when maximized. Verified both clicks and the restored state in GNOME System Monitor. Settings also tracks GTK state changes. |
| Settings appearance | Implemented the reviewed Clay sidebar and Appearance groups. Verified light and dark schemes, left-side controls, maximize, restore and disabling corners with automated input in nested Glaze. |
| Login screen showed an unavailable page | Restored navigation and search. Verified the GDM account link is visible in nested Glaze. Tested LightDM GTK, Slick, SDDM and ReGreet apply/reset in a temporary filesystem. |
| Displays unavailable in nested Glaze | Report the live nested window mode and session scale through Glaze IPC. Verified 120 Hz on the Sway host. Automated input verified resize, Keep and the 15-second scale rollback in isolated Glaze. |
