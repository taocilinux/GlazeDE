# Branding

Glaze is distro-neutral. Taoci artwork shows only on Taoci.

## Detection

`glaze_common::brand` parses `/etc/os-release` (fallback `/usr/lib/os-release`): `ID`, `ID_LIKE`, `NAME`, `PRETTY_NAME`, `VERSION_ID`, `LOGO`.
`ID=taoci` or `taoci` in `ID_LIKE` means Taoci. Anything else (Void, Debian, Fedora, Arch, missing file) gets the neutral Glaze mark and the distro name as text (`PRETTY_NAME`, else `NAME`, else "Linux").

## Config

```toml
[branding]
logo = "auto"   # auto | taoci | glaze | /path/to/image.svg
name = "auto"   # auto | literal text
```

- `auto` logo: Taoci symbol on Taoci, Glaze mark elsewhere.
- On the Launcher button, when `logo = auto` on a non-Taoci distro, the os-release `LOGO=` icon is used if the icon theme has it; otherwise the Glaze mark. On Taoci the Launcher button keeps the ink "start" glyph.
- A file path is used on the Launcher button, start menu header and About page; an unreadable file falls back to the Glaze mark.
- Settings > About > Branding edits both keys.

## Artwork

Glaze mark: rounded tile with one drip, 24 px grid, 1.5 px stroke. Mono `currentColor` source `apps/glaze-shell/resources/glaze-mark.svg`; full colour `glaze-symbol.svg` / `glaze-symbol-on-dark.svg` (shell resources and `apps/glaze-settings/resources/brand/`).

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
