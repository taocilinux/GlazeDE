#!/usr/bin/env python3
"""Draw the celadon wallpaper set: cream or near-black pooling into green glaze.

A plain vertical gradient, dithered so the steps do not band.
Usage: gen-celadon.py (needs numpy and Pillow); writes ../celadon/*.png
"""
from pathlib import Path

import numpy as np
from PIL import Image

STOPS = {
    "dark": [(0.0, 0x040706), (0.40, 0x040706), (0.78, 0x06120F), (1.0, 0x0C2A23)],
    "light": [(0.0, 0xEFEBDD), (0.40, 0xEFEBDD), (0.78, 0xDDE6D8), (1.0, 0xBFD8CB)],
}
OUT = Path(__file__).resolve().parent.parent / "celadon"


def draw(stops, width, height):
    y = np.linspace(0, 1, height)
    at = [s for s, _ in stops]
    ramp = np.stack(
        [np.interp(y, at, [(c >> shift) & 255 for _, c in stops]) for shift in (16, 8, 0)], axis=1
    )
    # One noise value per pixel for all channels keeps the grain neutral.
    noise = np.random.default_rng(1).random((height, width, 1))
    return Image.fromarray(np.floor(ramp[:, None, :] + noise).clip(0, 255).astype(np.uint8))


OUT.mkdir(exist_ok=True)
for scheme, stops in STOPS.items():
    for name, size in (("landscape", (1920, 1080)), ("portrait", (1080, 2340))):
        path = OUT / f"celadon-{scheme}-{name}-{size[0]}x{size[1]}.png"
        draw(stops, *size).save(path, optimize=True)
