# Glaze user guide

Glaze is a native Wayland desktop for Taoci GNU/Linux, also packaged for KediLinux, on `x86_64` and `aarch64`. Its layout starts from the Windows 2000 desktop, a bottom panel, a start button, a launcher with typed search, running-window buttons and a clock, and draws it in a calmer, rounded style. Every part is native Rust, GTK4 and Wayland, it's not a theme on top of another desktop.

Glaze is early. Parts of it work well for daily use and parts are still rough, this guide covers how it's meant to work and says where it doesn't yet.

---

## 1. Starting Glaze

Pick the Glaze session in your login manager (LightDM on Taoci, with a Glaze greeter theme you can set in Settings > Login screen). On KediLinux you can also log in on a TTY and run `glaze-start`, which starts the session D-Bus that OpenRC doesn't provide. The Taoci dev VM autologins on tty1 and starts the session from `~/.bash_profile`.

A session runs Glaze's own compositor (`glaze-compositor`), the shell (panel, start menu, desktop) and `glaze-service`, with Sway as a fallback compositor. Settings live in the Glaze Settings app, or in the config file described in §6.

---

## 2. The panel

The panel sits along the bottom edge by default and is laid out, left to
right, as:

| Region | Contents |
|---|---|
| Glaze button | The start button. Opens the launcher. Clearly shows when the launcher is open. |
| Pinned apps | Applications you have pinned, always visible. |
| Running windows | One task button per live window, with clear active and focused states. |
| Spacer | Flexible space that keeps the right-hand group at the edge. |
| Tray / status | Status indicators and app tray icons. |
| Clock / date | Time and date, with no layout jump as the value changes. |
| Show desktop | Optional, not built yet. |

Pinned versus merely-running applications are meant to look different at a
glance (see the task-button styles in the theme). With no compositor backend
attached, the running-window area stays empty, Glaze never shows a made-up
window list.

---

## 3. The launcher

The launcher is a classic start menu: your applications, with search that
filters as you type. It lists the applications actually installed on the
machine through the `glaze-service` registry (XDG `.desktop` entries), never
sample apps.

### Opening and closing

- Click (or activate) the Glaze button to open the launcher.
- The launcher opens from the button and animates out from it, rather than
  appearing instantly.
- Click anywhere outside the launcher to dismiss it. Keyboard focus returns
  to where it was.
- Press Escape to dismiss it without launching anything.

### Searching

Search is instant and deterministic. Results are ranked by a fixed rule, exact
name match first, then prefix, word-prefix, substring and
subsequence matches, with smaller contributions from keywords, generic name,
comment and the desktop-file id. Matched characters in the name are highlighted.
An empty search box shows the application list (and recently used apps when that
state is available).

### Keyboard reference

These are the launcher keys the shell implements:

| Key | Action |
|---|---|
| Any printable character | Append to the search query; results update immediately |
| <kbd>Backspace</kbd> | Delete the last character of the query |
| <kbd>↓</kbd> / <kbd>↑</kbd> | Move the selection down / up through the results |
| <kbd>Enter</kbd> | Launch the selected application |
| <kbd>Escape</kbd> | Close the launcher without launching |
| <kbd>Tab</kbd> | Move focus between the launcher's controls (query box, results) |

### Launching behaviour

Pressing <kbd>Enter</kbd> asks `glaze-service` to launch the selected application
by its desktop id. The service expands the entry's `Exec` field codes, builds an
argv vector and spawns the process detached. It never passes `.desktop` data
to a shell, so a malicious `Exec=` line cannot execute shell commands.
Applications declaring `Terminal=true` are wrapped in an available terminal
emulator.

---

## 4. Themes: Glaze Celadon, Glaze Clay and Glaze Classic

Glaze ships one shell and several themes, each a full token set, and the dark
schemes are their own palettes instead of inverted light ones. Glaze Celadon is
the default, and Taoci defaults to Glaze Clay. Clay and Classic differ like this:

| | Glaze Clay | Glaze Classic (heritage) |
|---|---|---|
| Character | Soft, modern, rounded, claymorphic | Tighter, squarer, 2000-era structure |
| Panel height | ~52 logical px | ~36 logical px |
| Control corner radius | ~10 px | ~3 px |
| Menu / overlay radius | ~16 / ~20 px | ~4 / ~5 px |
| Motion (micro / menu) | 130 ms / 190 ms | 60 ms / 90 ms |
| Shadow | Soft and diffused | Minimal and crisp |

Both themes provide the same named colour roles (canvas, surface, raised and
sunken surfaces, border, primary/secondary text, accent and accent text, focus,
danger, success, warning, shadow, highlight) plus success and warning colours.
The colour system is checked so that shell text and accent text meet WCAG 2.2
AA contrast in all four theme/scheme combinations.

### Light and dark

Each theme has a light and a dark scheme, picked separately from the theme.
Glaze also honours a reduced-motion setting: when enabled, UI
transitions are emitted with `0ms` durations.

Pick the theme in Settings > Appearance or in the config file (§6).

---

## 5. Clock and pinned applications

- Clock: the panel clock shows the time, and the date, and can show seconds.
  It uses tabular figures so digits do not shift the layout, and it updates
  without causing a layout jump. The 12-/24-hour format and the date are
  configurable, with an optional custom date format string.
- Pinned applications: applications can be pinned so they stay on the panel.
  Pinned entries are identified by their desktop-file id (for example
  `org.mozilla.firefox` or `glaze-settings`), which you can list with the
  registry or read from the application's `.desktop` file name. Pinned items
  remain visually distinct from running windows. Right-click an app for
  Pin to taskbar or Pin to Start, or edit the `pinned` list in
  `~/.config/glaze/config.toml`.

---

## 6. Configuration

Glaze stores user configuration as TOML at:

```text
$XDG_CONFIG_HOME/glaze/config.toml      # default: ~/.config/glaze/config.toml
```

Every key has a safe default, so a partial or hand-edited file still loads. The
file is versioned and older files are migrated forward automatically without
discarding settings.

The keys below match the implemented configuration schema
(`glaze-common::config`). Change them in Glaze Settings, with the client
(`glaze config set <key> <value>`, validated and written safely) or by editing
the file, and `glaze config get` prints the effective configuration.

### Appearance (`[appearance]`)

| Key | Values | Default | Meaning |
|---|---|---|---|
| `theme` | `clay`, `classic` | `clay` | Glaze Clay or Glaze Classic. |
| `scheme` | `light`, `dark` | `light` | Colour scheme. |
| `reduced_motion` | `true`, `false` | `false` | Emit zero-duration transitions. |
| `scale` | number | `1.0` | UI scale multiplier; `1.0` follows the system. |
| `font_scale` | number | `1.0` | Extra font scaling on top of the theme base size. |

### Panel (`[panel]`)

| Key | Values | Default | Meaning |
|---|---|---|---|
| `position` | `top`, `bottom`, `left`, `right` | `bottom` | Docked edge. |
| `height` | integer (logical px) or omitted | theme default | Override panel thickness. |
| `autohide` | `never`, `smart`, `always` | `never` | Auto-hide behaviour. |
| `show_labels` | `true`, `false` | `true` | Window titles next to task icons. |
| `clock_24h` | `true`, `false` | `true` | 24-hour clock. |
| `show_seconds` | `true`, `false` | `false` | Show seconds in the clock. |
| `show_date` | `true`, `false` | `true` | Show the date. |
| `date_format` | string or omitted | none | Custom date format fallback. |

### Launcher (`[launcher]`)

| Key | Values | Default | Meaning |
|---|---|---|---|
| `search_limit` | integer | `8` | Maximum results shown. |
| `show_recent` | `true`, `false` | `true` | Show recently used apps on an empty query. |
| `pinned` | list of desktop ids | `[]` | Applications pinned to the panel / favourites. |

### Desktop (`[desktop]`)

| Key | Values | Default | Meaning |
|---|---|---|---|
| `wallpaper` | path or omitted | none | Wallpaper image; omitted uses the theme canvas colour. |
| `show_icons` | `true`, `false` | `false` | Show desktop icons. |

### Session (`[session]`)

| Key | Values | Default | Meaning |
|---|---|---|---|
| `compositor` | `auto`, `sway`, `layer-shell`, `glaze`, `none` | `auto` | Which compositor backend the shell binds to. |
| `restore_apps` | `true`, `false` | `false` | Restore applications on session start. |
| `debug` | `true`, `false` | `false` | Verbose shell logging. |

### Power (`[power]`)

| Key | Values | Default | Meaning |
|---|---|---|---|
| `lid_action` | `sleep`, `hibernate`, `shutdown`, `nothing` | `sleep` | What closing the laptop lid does (Settings > Power). |

The Glaze compositor handles the lid itself, so logind's `HandleLidSwitch`
settings do not apply while Glaze runs. With an external monitor connected,
closing the lid only turns the laptop screen off and moves its windows to the
monitor. The screen is always locked before the machine sleeps, however the
sleep started.

### Example

```toml
# ~/.config/glaze/config.toml
version = 2

[appearance]
theme = "clay"
scheme = "dark"
reduced_motion = false

[panel]
position = "bottom"
clock_24h = true
show_date = true

[launcher]
pinned = ["org.mozilla.firefox", "glaze-settings"]
```

---

## 7. Running Glaze from the command line

Two commands are useful from a terminal, the `glaze` client and
`glaze-session`. Their full interfaces are in
[`docs/man/glaze.1`](man/glaze.1) and
[`docs/man/glaze-session.1`](man/glaze-session.1).

### `glaze`: inspect and drive the service

```sh
glaze apps                              # list discovered applications
glaze search firefox --limit 5          # ranked search of the real registry
glaze exec-line org.mozilla.firefox     # print the exact launch argv (JSON)
glaze launch org.mozilla.firefox        # launch it (never via a shell)
glaze status                            # version, registry size, paths
glaze config get                        # print the whole config as TOML
glaze config get panel.position         # print one value
glaze config set appearance.scheme dark # persist a value
glaze ipc '{"kind":"ping"}'             # raw IPC request (Unix only)
```

`glaze` exits `0` on success, `1` for a user error (bad input, unknown app or
value, failed request) and `2` for an internal error (config I/O, IPC transport).

### `glaze-session`: session launcher

From an existing Wayland session or a TTY:

```sh
# Print the environment a Glaze session would export
glaze-session env --backend auto

# Check that the components a session needs are present
glaze-session check --backend sway

# Start the session, nested inside a window (host session untouched)
glaze-session run --backend sway --nested

# Show the planned session id and environment as JSON
glaze-session status
```

`glaze-session` accepts `env`, `check`, `run` and `status`, plus `--backend`
(`auto`, `sway`, `glaze`, `none`) and `--nested`, and `-h`/`--help`.

---

## 8. Known limitations

- Glaze is mostly tested in QEMU VMs and real hardware testing is still thin, so expect UI bugs and rough animations.
- The taskbar only shows real windows and the launcher only shows apps that are actually installed, nothing in the shell is a placeholder or sample data.
- Glaze never edits other desktops, your display manager or boot settings on its own.

---

## 9. Where to go next

- [`ROADMAP.md`](../ROADMAP.md): what's planned.
- [`docs/architecture.md`](architecture.md): how the components fit together.
- [`docs/adr/`](adr/): architecture decisions.
- [`docs/contributing.md`](contributing.md): build, test and contribution rules.
- [`docs/man/`](man/): manual pages.

## Native desktop shortcuts

- **Super+T** toggles tiling. Normal windows join the layout as they open. Use **Super+Shift+Space** to float a tile before dragging or resizing it, then press it again to rejoin the layout.

- Press **Ctrl+Super+Space** or swipe up with three fingers for Task View. Drag a window onto a desktop thumbnail to move it. Drag the thumbnails to reorder desktops. Glaze starts with four desktops and adds a spare when you use the last one, up to nine.
- Click **+** to create and select a desktop. Click **×** on a desktop thumbnail to remove it. Open windows move to the desktop on its left, or to the next one if you remove the first desktop. After a manual change, you control the desktop count for the rest of the session. At least one desktop stays open.
- Press **Super+Tab** or **Super+Shift+Tab** to switch desktops, or swipe horizontally with three fingers.
- Press **Super+Z** or right-click a Glaze maximise button to pick a half or quarter. When you choose a half or drag to a side edge, select a companion window to fill the other half. Escape dismisses the picker.
- Open the network, volume or battery icon for **Quick Settings**. Toggle Wi-Fi and Bluetooth or use the links below the sliders to open Settings. Wi-Fi supports NetworkManager and standalone iwd. Audio uses `wpctl`, brightness uses `brightnessctl`, and power modes appear when `powerprofilesctl` offers multiple profiles.
- Open the **bell** to review notifications, use app actions, mark everything read or dismiss messages. **Do Not Disturb** keeps new messages in history without showing banners. Click a banner to run the app’s default action if it offers one. Otherwise the click just hides the banner.
- In the two-pane launcher, type a Settings topic, an app name, or a simple calculation such as `24 * 6`. Activate the calculation to copy its result. With three or more characters, available result slots also show matching names from the top level of Documents, Downloads and Desktop. Search skips hidden entries and checks up to 2,048 entries per folder.
- Open **Glaze Files** to browse folders, filter names, show hidden files, create folders or rename items. Double-click a file to open it in the associated app.
