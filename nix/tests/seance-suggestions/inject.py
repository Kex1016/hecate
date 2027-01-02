#!/usr/bin/env python3
"""inject.py <pty> <seconds between> <text>: types into a terminal from beside it (TIOCSTI, as root),
for a shell whose terminal program is stopped and passes no keys on. \\r is Enter."""

import fcntl
import sys
import termios
import time

path, between, text = sys.argv[1], float(sys.argv[2]), sys.argv[3]
with open(path, "rb+", buffering=0) as pty:
    for byte in text.replace("\\r", "\r").encode():
        fcntl.ioctl(pty, termios.TIOCSTI, bytes([byte]))
        time.sleep(between)
