#!/usr/bin/env python3
"""Draw the classic-sky wallpaper set: clouds on a blue sky, as desktops had them
around 2000. All of it is generated noise, no photo and no other artwork.

Reduced to 256 colours with dithering, which suits the period and keeps the files small.
Usage: gen-classic-sky.py (needs numpy and Pillow); writes ../classic-sky/*.png
"""
from pathlib import Path

import numpy as np
from PIL import Image

# Sky at the top and bottom, cloud in shade and in light.
COLOURS = {
    "light": (0x2F66A8, 0x8DB9E2, 0xA9BFD8, 0xFFFFFF),
    "dark": (0x071226, 0x1B3A66, 0x1C3050, 0x6F8DB5),
}
OUT = Path(__file__).resolve().parent.parent / "classic-sky"


def rgb(c):
    return np.array([(c >> s) & 255 for s in (16, 8, 0)], dtype=float)


def smooth(lo, hi, x):
    t = np.clip((x - lo) / (hi - lo), 0, 1)
    return t * t * (3 - 2 * t)


def value_noise(rng, x, y):
    grid = rng.random((257, 257))
    xi, yi = np.floor(x).astype(int), np.floor(y).astype(int)
    fx, fy = x - xi, y - yi
    fx, fy = fx**3 * (fx * (6 * fx - 15) + 10), fy**3 * (fy * (6 * fy - 15) + 10)
    at = lambda a, b: grid[b % 257, a % 257]
    top = at(xi, yi) * (1 - fx) + at(xi + 1, yi) * fx
    low = at(xi, yi + 1) * (1 - fx) + at(xi + 1, yi + 1) * fx
    return top * (1 - fy) + low * fy


def fbm(seed, x, y, octaves):
    rng = np.random.default_rng(seed)
    total, weight, size = 0.0, 0.0, 1.0
    for _ in range(octaves):
        total = total + size * value_noise(rng, x, y)
        weight += size
        size *= 0.5
        x, y = x * 2.03 + 11.3, y * 2.03 + 7.7
    return total / weight


def draw(colours, width, height):
    high, low, shade, lit = map(rgb, colours)
    unit = max(width, height * 0.9)
    v, u = np.mgrid[0:height, 0:width]
    h = v / height
    # Clouds get flatter and closer together towards the horizon.
    x = u / unit * (2.6 + 1.6 * h)
    y = v / unit * (4.4 + 5.0 * h)

    def density(dx=0.0, dy=0.0):
        a, b = x + dx, y + dy
        wx, wy = fbm(5, a * 1.6, b * 1.6, 4) - 0.5, fbm(6, a * 1.6, b * 1.6, 4) - 0.5
        return fbm(SEED, a + 0.55 * wx, b + 0.55 * wy, 7)

    d = density()
    cover = smooth(0.50, 0.68, d)
    # Light from the upper left: thinner towards the light means brighter.
    light = smooth(-0.07, 0.09, d - density(-0.10, -0.16)) * 0.75 + 0.25 * (1 - smooth(0.55, 0.8, d))
    sky = high + (low - high) * (h[..., None] ** 1.15)
    cloud = shade + (lit - shade) * light[..., None]
    img = sky + (cloud - sky) * (cover * 0.94)[..., None]
    img = Image.fromarray(np.clip(img + 0.5, 0, 255).astype(np.uint8))
    return img.quantize(256, Image.Quantize.MEDIANCUT, dither=Image.Dither.FLOYDSTEINBERG)


SEED = 3
if __name__ == "__main__":
    OUT.mkdir(exist_ok=True)
    for scheme, colours in COLOURS.items():
        for name, w, h in [("landscape", 1920, 1080), ("portrait", 1080, 2340)]:
            draw(colours, w, h).save(OUT / f"classic-sky-{scheme}-{name}-{w}x{h}.png", optimize=True)
