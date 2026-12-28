#!/usr/bin/env python3
"""Joins docs/history-light.png and -dark.png into the first picture of the README."""
from pathlib import Path

from PIL import Image, ImageDraw

docs = Path(__file__).resolve().parent.parent / "docs"
light, dark = (Image.open(docs / f"history-{look}.png").convert("RGBA") for look in ("light", "dark"))
width, height = light.size
# Drawn twice as large, so that the border is smooth.
mask = Image.new("L", (width * 2, height * 2), 0)
top, bottom = width * 2 * 58 // 100, width * 2 * 42 // 100
ImageDraw.Draw(mask).polygon([(top, 0), (width * 2, 0), (width * 2, height * 2), (bottom, height * 2)], fill=255)
Image.composite(dark, light, mask.resize(light.size, Image.LANCZOS)).save(docs / "history-both.png", optimize=True)
