#!/usr/bin/env python3
"""Input through hecate's seat (the e2e FIFO, see ../e2e-hecate.nix), so every program sees keys
and the pointer the way it sees a real keyboard and mouse.

    keys.py <fifo> type <text> [ms]   US layout: letters (shifted for capitals), digits, symbols
    keys.py <fifo> key <name>...      tap named keys: enter escape tab backspace delete up down ...
    keys.py <fifo> chord <a+b+c>...   hold the first ones, tap the last (ctrl+s, super+escape)
    keys.py <fifo> down|up <name>     press or release one key
    keys.py <fifo> move <x> <y>       put the pointer there (global logical coordinates)
    keys.py <fifo> rel <dx> <dy>      move the pointer by that much (InputCapture's barriers see it)
    keys.py <fifo> click <x> <y> [right]
    keys.py <fifo> drag <x0> <y0> <x1> <y1> [steps]   left button down at one point, up at the other

As a mouse and a touchpad do it, so that hecate's own binds, corners, menus and grabs see it too:

    keys.py <fifo> push <dx> <dy>             move the pointer by that much
    keys.py <fifo> press <x> <y> [right]      a click there
    keys.py <fifo> pull <x> <y> <dx> <dy>     hold the left button there and move
    keys.py <fifo> swipe <fingers> <dx> <dy>  a touchpad swipe
"""
import sys
import time

NAMED = {
    "escape": 1, "esc": 1, "backspace": 14, "tab": 15, "enter": 28, "ctrl": 29, "shift": 42,
    "alt": 56, "space": 57, "f1": 59, "f2": 60, "f5": 63, "home": 102, "up": 103, "pageup": 104,
    "left": 105, "right": 106, "end": 107, "down": 108, "pagedown": 109, "delete": 111,
    "super": 125, "mute": 113, "volumedown": 114, "volumeup": 115, "power": 116,
}
PLAIN = {
    **{c: k for c, k in zip("1234567890", range(2, 12))},
    **{c: k for c, k in zip("qwertyuiop", range(16, 26))},
    **{c: k for c, k in zip("asdfghjkl", range(30, 39))},
    **{c: k for c, k in zip("zxcvbnm", range(44, 51))},
    " ": 57, "-": 12, "=": 13, "[": 26, "]": 27, ";": 39, "'": 40, "`": 41, "\\": 43,
    ",": 51, ".": 52, "/": 53, "\n": 28, "\t": 15,
}
SHIFTED = {
    **{c.upper(): k for c, k in PLAIN.items() if c.isalpha()},
    "!": 2, "@": 3, "#": 4, "$": 5, "%": 6, "^": 7, "&": 8, "*": 9, "(": 10, ")": 11,
    "_": 12, "+": 13, "{": 26, "}": 27, ":": 39, '"': 40, "~": 41, "|": 43, "<": 51, ">": 52,
    "?": 53,
}
BUTTONS = {"left": 0x110, "right": 0x111, "middle": 0x112}


def code(name):
    if name in NAMED:
        return NAMED[name]
    if name in PLAIN:
        return PLAIN[name]
    raise SystemExit(f"keys.py: no key named {name!r}")


class Fifo:
    def __init__(self, path):
        self.f = open(path, "w")

    def line(self, text):
        self.f.write(text + "\n")
        self.f.flush()

    def key(self, evdev, pressed):
        self.line(f"{evdev + 8} {1 if pressed else 0}")

    def tap(self, evdev, delay=0.1, shift=False):
        if shift:
            self.key(NAMED["shift"], True)
            time.sleep(0.02)
        self.key(evdev, True)
        time.sleep(0.03)
        self.key(evdev, False)
        if shift:
            time.sleep(0.02)
            self.key(NAMED["shift"], False)
        time.sleep(delay)

    def button(self, name, pressed):
        self.line(f"B {BUTTONS[name]} {1 if pressed else 0}")

    def push(self, dx, dy, steps=10):
        for _ in range(steps):
            self.line(f"P {dx / steps} {dy / steps}")
            time.sleep(0.03)

    def real_button(self, name, pressed):
        self.line(f"C {BUTTONS[name]} {1 if pressed else 0}")


def main():
    fifo, cmd, *args = sys.argv[1:]
    f = Fifo(fifo)
    if cmd == "type":
        delay = int(args[1]) / 1000 if len(args) > 1 else 0.08
        for ch in args[0]:
            if ch in SHIFTED:
                f.tap(SHIFTED[ch], delay, shift=True)
            elif ch in PLAIN:
                f.tap(PLAIN[ch], delay)
            else:
                raise SystemExit(f"keys.py: can't type {ch!r}")
    elif cmd == "key":
        for name in args:
            f.tap(code(name), 0.15)
    elif cmd == "chord":
        for c in args:
            parts = c.split("+")
            for p in parts:
                f.key(code(p), True)
                time.sleep(0.04)
            for p in reversed(parts):
                f.key(code(p), False)
                time.sleep(0.04)
            time.sleep(0.2)
    elif cmd in ("down", "up"):
        f.key(code(args[0]), cmd == "down")
    elif cmd == "move":
        f.line(f"M {args[0]} {args[1]}")
    elif cmd == "rel":
        f.line(f"R {args[0]} {args[1]}")
    elif cmd == "click":
        button = args[2] if len(args) > 2 else "left"
        f.line(f"M {args[0]} {args[1]}")
        time.sleep(0.1)
        f.button(button, True)
        time.sleep(0.05)
        f.button(button, False)
    elif cmd == "drag":
        x0, y0, x1, y1 = map(float, args[:4])
        steps = int(args[4]) if len(args) > 4 else 24
        f.line(f"M {x0} {y0}")
        time.sleep(0.2)
        f.button("left", True)
        time.sleep(0.2)
        # a few small moves first: toolkits start a drag only past a threshold
        for i in range(1, steps + 1):
            t = i / steps
            f.line(f"M {x0 + (x1 - x0) * t} {y0 + (y1 - y0) * t}")
            time.sleep(0.05)
        time.sleep(0.4)
        f.line(f"M {x1 + 1} {y1 + 1}")
        time.sleep(0.4)
        f.button("left", False)
    elif cmd == "push":
        f.push(float(args[0]), float(args[1]))
    elif cmd == "press":
        button = args[2] if len(args) > 2 else "left"
        f.line(f"M {args[0]} {args[1]}")
        time.sleep(0.1)
        f.real_button(button, True)
        time.sleep(0.05)
        f.real_button(button, False)
    elif cmd == "pull":
        x, y, dx, dy = map(float, args)
        f.line(f"M {x} {y}")
        time.sleep(0.1)
        f.real_button("left", True)
        time.sleep(0.1)
        f.push(dx, dy)
        time.sleep(0.2)
        f.real_button("left", False)
    elif cmd == "swipe":
        f.line(f"G {args[0]} {args[1]} {args[2]}")
    else:
        raise SystemExit(f"keys.py: unknown command {cmd}")
    time.sleep(0.05)


if __name__ == "__main__":
    main()
