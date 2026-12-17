#!/usr/bin/env python3
"""Input through hecate's seat (the e2e FIFO, see ../e2e-hecate.nix), so the shell sees keys the
way it sees a real keyboard: lock screen and exclusive-keyboard panels included.

    keys.py <fifo> type <text> [ms]    lowercase letters, digits, space, - . / (US layout)
    keys.py <fifo> key <name>...       tap named keys: enter escape tab backspace up down ...
    keys.py <fifo> down|up <name>      press or release one key (hold Alt for Alt+Tab)
    keys.py <fifo> move <x> <y>        put the pointer there (global coordinates)
    keys.py <fifo> click <x> <y> [right]
"""
import sys
import time

EVDEV = {
    **{c: k for c, k in zip("1234567890", range(2, 12))},
    **{c: k for c, k in zip("qwertyuiop", range(16, 26))},
    **{c: k for c, k in zip("asdfghjkl", range(30, 39))},
    **{c: k for c, k in zip("zxcvbnm", range(44, 51))},
    " ": 57, "-": 12, ".": 52, "/": 53,
    "space": 57, "enter": 28, "escape": 1, "tab": 15, "backspace": 14,
    "up": 103, "down": 108, "left": 105, "right": 106,
    "alt": 56, "shift": 42, "ctrl": 29, "super": 125,
}
BUTTONS = {"left": 0x110, "right": 0x111, "middle": 0x112}


def write(f, line):
    f.write(line + "\n")
    f.flush()


def key(f, name, pressed):
    write(f, f"{EVDEV[name] + 8} {1 if pressed else 0}")


def tap(f, name, delay):
    key(f, name, True)
    time.sleep(0.03)
    key(f, name, False)
    time.sleep(delay)


def main():
    fifo, cmd, *args = sys.argv[1:]
    with open(fifo, "w") as f:
        if cmd == "type":
            delay = int(args[1]) / 1000 if len(args) > 1 else 0.12
            for ch in args[0]:
                tap(f, ch, delay)
        elif cmd == "key":
            for name in args:
                tap(f, name, 0.15)
        elif cmd in ("down", "up"):
            key(f, args[0], cmd == "down")
        elif cmd == "move":
            write(f, f"M {args[0]} {args[1]}")
        elif cmd == "click":
            button = BUTTONS[args[2] if len(args) > 2 else "left"]
            write(f, f"M {args[0]} {args[1]}")
            time.sleep(0.1)
            write(f, f"B {button} 1")
            time.sleep(0.05)
            write(f, f"B {button} 0")
        else:
            sys.exit(f"unknown command {cmd}")


if __name__ == "__main__":
    main()
