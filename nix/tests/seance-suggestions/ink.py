#!/usr/bin/env python3
"""ink.py <x> <y> <width> <height>: what is drawn in that part of the screen, as JSON: how many pixels
differ from its most common colour, and the box around them on the screen (left, top, right, bottom)."""

import collections
import json
import subprocess
import sys

x, y, width, height = map(int, sys.argv[1:5])
ppm = subprocess.run(
    ["grim", "-g", f"{x},{y} {width}x{height}", "-t", "ppm", "-"], check=True, capture_output=True
).stdout
# "P6", "<width> <height>", "255", then three bytes a pixel
_, size, _, pixels = ppm.split(b"\n", 3)
width, height = map(int, size.split())
stride = width * 3
background = collections.Counter(pixels[i : i + 3] for i in range(0, len(pixels), 3 * 97)).most_common(1)[0][0]
blank = background * width

count, lefts, rights, rows = 0, [], [], []
for row in range(height):
    line = pixels[row * stride : (row + 1) * stride]
    if line == blank:
        continue
    drawn = [column for column in range(width) if line[column * 3 : column * 3 + 3] != background]
    if drawn:
        count += len(drawn)
        lefts.append(drawn[0])
        rights.append(drawn[-1])
        rows.append(row)
box = [x + min(lefts), y + rows[0], x + max(rights), y + rows[-1]] if rows else None
print(json.dumps({"count": count, "box": box}))
