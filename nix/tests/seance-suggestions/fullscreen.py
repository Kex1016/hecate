#!/usr/bin/env python3
"""fullscreen.py <file>: a full-screen program that reads one line and writes it to <file>, as it came."""

import sys

sys.stdout.write("\x1b[?1049h\x1b[2J\x1b[H")
sys.stdout.flush()
line = sys.stdin.readline()
with open(sys.argv[1], "w") as file:
    file.write(line.removesuffix("\n"))
sys.stdout.write("\x1b[?1049l")
