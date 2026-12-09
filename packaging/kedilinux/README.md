# Glaze on KediLinux

[KediLinux](https://kedilinux.org/) is an x86_64 fork of Pisi GNU/Linux. It uses
OpenRC with elogind instead of systemd, and PISI packages (`pspec.xml` plus
`actions.py`). This directory holds the PISI recipe for Glaze.

Kedi installs the desktop as the `glazede` package. Kedi’s `glaze` package is a JSON library.

Installing Glaze adds a "Glaze" entry to the login screen
(`/usr/share/wayland-sessions/glaze.desktop`). It never replaces the default
LXQt session, edits the display manager configuration or touches the bootloader.

## Files

| File | Purpose |
|---|---|
| `glazede/pspec.xml` | Package metadata, build and runtime dependencies (all from the Kedi repo). |
| `glazede/actions.py` | Builds the Rust workspace and the two GTK4 apps with cargo, installs binaries, session entry, themes, man pages and completions. |
| `glazede/files/glaze-session.desktop` | Session entry. Runs `glaze-start`, which prepares the Glaze session and starts the native compositor. |
| `glazede/files/dconf/` | Glaze session defaults for GTK client-side title bars. |
| `glazede/files/glaze-settings.desktop` | Glaze Settings app entry. |

## Build on KediLinux

```sh
sudo pisi it -c system.devel                             # once
cd packaging/kedilinux/glazede && sudo pisi build pspec.xml
sudo pisi it glazede-0.1.0-1-*.pisi
```

The recipe builds the `v0.1.0` tag of `taocilinux/GlazeDE`. For a new release,
push a tag `vX.Y.Z`, then in `pspec.xml` point the source `<Archive>` at
`https://github.com/taocilinux/GlazeDE/archive/refs/tags/vX.Y.Z.tar.gz`, set its
`sha1sum` (`curl -fsSL <url> | sha1sum`) and add a `<History>` entry with
version `X.Y.Z`. `WorkDir` follows the version by itself.

`pspec.xml` and `actions.py` are the whole recipe: the files under
`glazede/files/` are installed from the release tarball. The copy in the Kedi
recipe repository (`main/glazede/` in `kedilinux/kedilinux`) is those two files.

If you installed the earlier desktop test package, check `pisi info glaze`.
Remove that test package before installing `glazede` if its installed summary
identifies it as the desktop environment.

Cargo downloads crates during the build, so the build host needs network.

## What differs from Debian/Fedora

- **No systemd.** Glaze runs machine power actions through `loginctl` (elogind)
  when `systemctl` is missing, and updates only the D-Bus activation
  environment when no `systemd --user` manager runs.
- **Seat access** goes through libseat (`libseatd`), which talks to elogind.
- **No Sway.** The session uses the Glaze compositor directly.
- **Keyboard and X11 apps.** The package uses Kedi's `xkeyboard-config`
  layouts and `xorg-xwayland` for X11 applications.

- **GTK title bars.** The Glaze session gives GTK minimise, maximise and close
  controls wherever the application supports them. The dconf default applies
  only in Glaze and preserves explicit user preferences and administrator profiles.

The About logo comes from the Kedi GNU/Linux project. The recipe fetches both
colour variants and their upstream repository licence from the same revision.
The package includes that licence as `/usr/share/doc/glazede/Kedi-LICENSE`.
