#!/usr/bin/env python3
"""Draw the celadon wallpaper set: near-black pooling into green glaze.

A plain vertical gradient, dithered so the dark steps do not band.
Usage: gen-celadon.py (needs numpy and Pillow); writes ../celadon/*.png
"""
from pathlib import Path

import numpy as np
from PIL import Image

STOPS = [(0.0, 0x040706), (0.40, 0x040706), (0.78, 0x06120F), (1.0, 0x0C2A23)]
OUT = Path(__file__).resolve().parent.parent / "celadon"


def draw(width, height):
    y = np.linspace(0, 1, height)
    at = [s for s, _ in STOPS]
    ramp = np.stack(
        [np.interp(y, at, [(c >> shift) & 255 for _, c in STOPS]) for shift in (16, 8, 0)], axis=1
    )
    # One noise value per pixel for all channels keeps the grain neutral.
    noise = np.random.default_rng(1).random((height, width, 1))
    return Image.fromarray(np.floor(ramp[:, None, :] + noise).clip(0, 255).astype(np.uint8))


OUT.mkdir(exist_ok=True)
for name, size in (("landscape", (1920, 1080)), ("portrait", (1080, 2340))):
    draw(*size).save(OUT / f"celadon-dark-{name}-{size[0]}x{size[1]}.png", optimize=True)
