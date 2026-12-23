# Glaze assets — license

Except for the files listed under "Third-party exceptions", all artwork in this directory (`assets/`) is **original work created for the Glaze
project**. It is not derived from, traced from, or packaged with any third-party
icon set, and it contains no Microsoft/Windows artwork, fonts, logos or
trademarks.

## License

The assets are licensed under the **same terms as the Glaze source code**:

```
SPDX-License-Identifier: MIT
Copyright (c) Glaze contributors
```

Include the [MIT licence](../LICENSE-MIT) when distributing the artwork.

Same `SPDX-License-Identifier` applies to:

| File | Notes |
|---|---|
| `glaze-mark.svg` | the Glaze mark, drawn from Ma Shan Zheng (SIL OFL 1.1) outlines |
| `glaze-lockup.svg`, `glaze-lockup-on-dark.svg` | the mark with the Glaze name, same source |
| `icons/*.svg` | the shell icon set (application, settings, terminal, files, power, network, volume, battery) |

## Third-party exceptions

| File | Author | Licence | Source |
|---|---|---|---|
| `glaze-mark.svg`, `glaze-lockup*.svg` and the Glaze symbols in the shell and Settings resources (outlines, modified; licence text in `OFL-MaShanZheng.txt`) | The Ma Shan Zheng Project Authors | [SIL OFL 1.1](https://openfontlicense.org) | https://github.com/googlefonts/mashanzheng |
| `wallpapers/core/cave-sun-rays.jpg` | Bruno van der Kraan | [Unsplash License](https://unsplash.com/license) | https://unsplash.com/photos/v2HgNzRDfII |

The Glaze mark is redrawn from outlines of the Ma Shan Zheng typeface. The Glaze Core default wallpaper is a photograph, not original Glaze artwork, so the MIT terms above don't cover it. The Unsplash License allows free use and redistribution but not selling the photo unaltered or as part of a competing photo service. Credit the photographer as shown.

## Provenance

| | |
|---|---|
| Author | Glaze project contributors |
| Origin | authored for Glaze in `assets/` during Phase 0/1 of `GLAZE.md` §8 |
| Method | hand-authored SVG geometry on a 24×24 grid with a 2px optical stroke |
| Prior art used | none. Geometric primitives only (rectangles, circles, arcs, simple paths) |
| Third-party trademarks | none |
| Windows 2000 reference | *structural* inspiration for the desktop layout only — no Windows asset, font, icon or image is used, copied or redrawn |

## Review checklist for new assets

1. Does the artwork contain any element that originates from another project,
   vendor or icon set? If yes, it does not belong here — either recreate it from
   scratch or put it in a clearly labelled third-party directory with its own
   license file, and record it in `docs/architecture.md` / ADR notes.
2. Is the file listed in `assets/README.md` with its purpose?
3. Does it follow the geometry contract (24×24 viewBox, 2px stroke, round caps,
   monochrome-capable)?
4. Use the `MIT` identifier and retain the copyright notice for original Glaze artwork.

## Trademark note

"Glaze" and the Glaze mark identify this project. This license grants copyright
rights to the artwork; it does not grant permission to use the Glaze name or mark
to imply endorsement of a modified distribution. Such use is governed by normal
trademark law, not by the copyright license above.
