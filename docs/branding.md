# Branding

Glaze is distro-neutral. Taoci artwork shows only on Taoci.

## Detection

`glaze_common::brand` parses `/etc/os-release` (fallback `/usr/lib/os-release`): `ID`, `ID_LIKE`, `NAME`, `PRETTY_NAME`, `VERSION_ID`, `LOGO`.
`ID=taoci` or `taoci` in `ID_LIKE` means Taoci. Anything else (Void, Debian, Fedora, Arch) gets its own installed logo, or the Glaze mark when none can be found, with the distro name as text (`PRETTY_NAME`, else `NAME`, else "Linux").

## Config

```toml
[branding]
logo = "auto"   # auto | taoci | glaze | /path/to/image.svg
name = "auto"   # auto | literal text
```

- `auto` logo: the system's own logo, looked up as os-release `LOGO`, then `<ID>-menu-icon`, `<ID>-logo`, `<ID>-logo-icon`, `<ID>linux-logo` and `distributor-logo` in hicolor and `/usr/share/pixmaps`. The Glaze mark is only the fallback.
- The Launcher button, start menu header, classic bar, About page and Glaze Core all follow the same rule.
- A file path is used on the Launcher button, start menu header and About page; an unreadable file falls back to the Glaze mark.
- Settings > About > Branding edits both keys.

## Artwork

Glaze mark: 釉, the Chinese word for glaze, brushed like the 陶瓷 in the Taoci logo. The outlines start from Ma Shan Zheng (SIL OFL 1.1), with the left leg redrawn as a run of glaze and the panes of 由 opened up. `glaze-symbol.svg` / `glaze-symbol-on-dark.svg` are the jade tile (shell resources and `apps/glaze-settings/resources/brand/`), `apps/glaze-shell/resources/glaze-mark.svg` is the plain character in `currentColor`, and `assets/glaze-lockup.svg` / `glaze-lockup-on-dark.svg` add the name. Jade is `#2F7F6B` on light and `#83C5AE` on dark.

## Taoci-only by design (not distro-aware)

- `packaging/taocilinux/**` (image build, Plymouth, fastfetch, profile scripts): Taoci images only.
- `assets/wallpapers` set `taoci` and `scripts/gen-wallpapers.py`: an optional selectable set; the default is `paper-hills`.
- `apps/glaze-shell/src/start_pane.rs`: `taoci-*` app ids are only first-match candidates beside generic ones (`foot`, `thunar`, ...).
- `apps/glaze-settings/src/colourscheme.rs`: `/etc/profile.d/taoci-theme.sh` probe, shown as "not installed" elsewhere.
- Wallpaper keyword and "Taoci strip" wording in `catalog.rs` / `startmenu.rs` / Appearance accent preset "Taoci red": preset names, not branding.
- Test fixtures and `crates/glaze-shell-core/src/view.rs` demo hostname.
- Docs and ADRs describing the Taoci target.

## Made distro-aware

Launcher button, start menu header, classic menu strip and About box title, Settings header subtitle, About page hero, Licences base-system row, `glaze-settings` usage text.
