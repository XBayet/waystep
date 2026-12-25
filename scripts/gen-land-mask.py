#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Builds dockapps/data/land-360x180.bin, the land mask of waystep-globe.

Input: Natural Earth's 1:110m land polygons (public domain),
https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/ne_110m_land.geojson

Output: 180 rows (north to south, one per degree of latitude, sampled at
the middle of the cell) of 360 bits (west to east from 180° W), most
significant bit first: 1 = land. 8100 bytes.

Usage: scripts/gen-land-mask.py ne_110m_land.geojson dockapps/data/land-360x180.bin
"""
import json
import sys


def inside(ring, x, y):
    """Even-odd rule: whether (x, y) is inside the closed ring."""
    hit = False
    n = len(ring)
    for i in range(n):
        x0, y0 = ring[i][:2]
        x1, y1 = ring[(i + 1) % n][:2]
        if (y0 > y) != (y1 > y) and x < x0 + (y - y0) * (x1 - x0) / (y1 - y0):
            hit = not hit
    return hit


def main(src, dst):
    polygons = []
    for f in json.load(open(src))["features"]:
        g = f["geometry"]
        parts = [g["coordinates"]] if g["type"] == "Polygon" else g["coordinates"]
        for rings in parts:
            xs = [p[0] for p in rings[0]]
            ys = [p[1] for p in rings[0]]
            polygons.append((min(xs), max(xs), min(ys), max(ys), rings))
    out = bytearray(180 * 45)
    for row in range(180):
        lat = 89.5 - row
        for col in range(360):
            lon = -179.5 + col
            land = False
            for x0, x1, y0, y1, rings in polygons:
                if x0 <= lon <= x1 and y0 <= lat <= y1 and inside(rings[0], lon, lat):
                    # Holes (lakes) are the other rings.
                    land = not any(inside(h, lon, lat) for h in rings[1:])
                    if land:
                        break
            if land:
                out[row * 45 + col // 8] |= 0x80 >> (col % 8)
    open(dst, "wb").write(out)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
