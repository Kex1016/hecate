#!/usr/bin/env python3
"""Type through hecate's seat (the local patch's HECATE_E2E_KEYS FIFO), not a virtual
keyboard, so an input method's keyboard grab sees the keys.

    keys.py <fifo> <text> [--delay ms]       lowercase letters, digits, space
    keys.py <fifo> --key <name>              one named key: space, enter, backspace, escape
"""
import sys, time

EVDEV = {
    **{c: k for c, k in zip("qwertyuiop", range(16, 26))},
    **{c: k for c, k in zip("asdfghjkl", range(30, 39))},
    **{c: k for c, k in zip("zxcvbnm", range(44, 51))},
    **{c: k for c, k in zip("1234567890", range(2, 12))},
    " ": 57, "space": 57, "enter": 28, "backspace": 14, "escape": 1,
}


def tap(f, code, delay):
    xkb = code + 8
    f.write(f"{xkb} 1\n"); f.flush()
    time.sleep(0.02)
    f.write(f"{xkb} 0\n"); f.flush()
    time.sleep(delay)


def main():
    a = sys.argv[1:]
    delay = 0.12
    if "--delay" in a:
        i = a.index("--delay"); delay = int(a[i + 1]) / 1000; del a[i:i + 2]
    with open(a[0], "w") as f:
        if a[1] == "--key":
            tap(f, EVDEV[a[2]], delay)
        else:
            for ch in a[1]:
                tap(f, EVDEV[ch], delay)


if __name__ == "__main__":
    main()
