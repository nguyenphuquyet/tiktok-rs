#!/usr/bin/env python3
"""Rebuild `crates/tiktok-ui/assets/fonts/lucide.ttf` from the upstream Lucide face.

Two things happen here, both of them necessary for the icons to sit centred:

1. **Subset.** Upstream `lucide.ttf` carries ~1,700 glyphs (1 MB). The interface
   uses 31 of them, so the shipped face is a subset with no hinting and no
   layout tables.

2. **Left side bearings.** The upstream face is generated from SVG paths and
   ships `hmtx.lsb = 0` for every glyph while the outlines themselves start at
   `xMin > 0` (e.g. the bookmark starts at 166/1000 em). Renderers that honour
   the bearing — skrifa, and therefore epaint/egui — then draw the bitmap at the
   pen, so every icon lands left of centre by its `xMin`. Setting
   `lsb = glyf.xMin` makes the metrics agree with the outlines; `paint_icon`
   additionally centres the glyph's ink, so the rail stays centred even if the
   face is swapped for another one.

Usage:
    pip install fonttools
    python scripts/subset-lucide.py path/to/upstream-lucide.ttf

The codepoint list is the source of truth for `Icon::glyph()` in
`crates/tiktok-ui/src/widgets.rs`; update both together.
"""

from __future__ import annotations

import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

CODEPOINTS = [
    0xE0F5,  # home
    0xE09B,  # compass
    0xE1A4,  # users
    0xE1C1,  # layout-dashboard
    0xE151,  # search
    0xE19F,  # user
    0xE154,  # settings
    0xE0F2,  # heart
    0xE116,  # message-circle
    0xE156,  # share-2
    0xE060,  # bookmark
    0xE34A,  # music-2
    0xE06E,  # chevron-left
    0xE06F,  # chevron-right
    0xE11C,  # minus
    0xE167,  # square
    0xE1B2,  # x
    0xE06C,  # check
    0xE2B2,  # sun-moon
    0xE10B,  # lock
    0xE082,  # circle-help
    0xE076,  # circle
    0xE13C,  # play
    0xE12E,  # pause
    0xE411,  # repeat-2
    0xE0B6,  # ellipsis
    0xE2D2,  # diamond
    0xE3B1,  # grip
    0xE0F6,  # image
    0xE059,  # bell
    0xE173,  # square-plus
    0xE09E,  # copy (window restore)
]

DEST = Path(__file__).resolve().parent.parent / "crates/tiktok-ui/assets/fonts/lucide.ttf"


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    source = Path(sys.argv[1])

    font = TTFont(source, lazy=True)
    # Upstream ships a malformed `post` table (two stray bytes) and layout
    # tables no rasteriser reads. Drop them before subsetting so the parser does
    # not choke on the bad `post` ligature array.
    for name in ("post", "GSUB", "GPOS", "GDEF", "DSIG", "MATH", "kern"):
        font.reader.tables.pop(name, None)
        font.tables.pop(name, None)

    options = subset.Options()
    options.layout_features = []
    options.hinting = False
    options.drop_tables.extend(["DSIG", "GSUB", "GPOS", "GDEF", "MATH", "kern", "post"])
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=CODEPOINTS)
    subsetter.subset(font)

    # Make the horizontal metrics match the outlines. A lazy `glyf` table hands
    # back glyphs whose bounding box is still the stale value from the source
    # header, so expand the outline and recompute the bounds before reading
    # `xMin`; otherwise every bearing stays 0 and the icons drift left again.
    glyf = font["glyf"]
    hmtx = font["hmtx"]
    for name in font.getGlyphOrder():
        advance, _ = hmtx[name]
        glyph = glyf[name]
        glyph.expand(glyf)
        glyph.recalcBounds(glyf)
        lsb = glyph.xMin if glyph.numberOfContours else 0
        hmtx[name] = (advance, lsb)

    font.save(DEST)
    print(f"wrote {DEST} ({DEST.stat().st_size} bytes, {len(CODEPOINTS)} glyphs)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
