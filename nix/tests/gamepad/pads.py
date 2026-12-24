"""Test pads for the gamepad VM test: uinput devices that look like the pads the shell meets.

  360    Microsoft X-Box 360 pad       045e:028e  (what xpad makes for a wired 360 pad)
  steam  Microsoft X-Box 360 pad 0     28de:11ff  (Steam's virtual pad, G0's real ids)

Both have xpad's capabilities: BTN_GAMEPAD and the face buttons, both sticks, both triggers,
the D-pad as a hat, and rumble. uinput devices sit under /devices/virtual/input, so the 360 pad is a real
pad only for a shell that is told so (HECATE_SHELL_GAMEPAD_TEST_PADS, see README.md).

Runs as root (uinput) and reads commands, one per line, from a FIFO:

  press <pad> <button>          down, e.g. `press 360 a`
  release <pad> <button>
  tap <pad> <button> [ms]       down, wait (default 80 ms), up
  chord <pad> <b1+b2+..> [ms]   all down together, wait (default 80 ms), all up
  hold <pad> <b1+b2+..>         all down (release them with `release`)
  stick <pad> left|right <x> <y>    -1.0 .. 1.0 each, 0 0 centres it
  trigger <pad> lt|rt <0..1>
  dpad <pad> up|down|left|right [ms]  a tap on the hat
  wait <ms>                     sleep, so steps sent together keep their timing in the VM
  mark <text>                   a line in the marks file and nothing else

Every SYN_REPORT it writes is logged to the marks file as
`<CLOCK_MONOTONIC ns> <CLOCK_REALTIME ns> <pad> <what>`, the input side of the press-to-frame
budget (WAYLAND_DEBUG stamps its lines with the real-time clock, hence both). A rumble somebody
plays on a pad is a line too: `rumble <strong> <weak> <ms>`.
"""

import os
import select
import sys
import threading
import time

import evdev
from evdev import UInput, ecodes as e

BUTTONS = {
    "a": e.BTN_A,
    "b": e.BTN_B,
    "x": e.BTN_X,
    "y": e.BTN_Y,
    "lb": e.BTN_TL,
    "rb": e.BTN_TR,
    "view": e.BTN_SELECT,
    "back": e.BTN_SELECT,
    "menu": e.BTN_START,
    "start": e.BTN_START,
    "guide": e.BTN_MODE,
    "ls": e.BTN_THUMBL,
    "rs": e.BTN_THUMBR,
}

STICK = (-32768, 32767, 16, 128)
TRIGGER = (0, 255, 0, 0)
HAT = (-1, 1, 0, 0)


def caps():
    absinfo = lambda r: evdev.AbsInfo(value=0, min=r[0], max=r[1], fuzz=r[2], flat=r[3], resolution=0)
    return {
        e.EV_KEY: sorted(set(BUTTONS.values())),
        e.EV_ABS: [
            (e.ABS_X, absinfo(STICK)),
            (e.ABS_Y, absinfo(STICK)),
            (e.ABS_RX, absinfo(STICK)),
            (e.ABS_RY, absinfo(STICK)),
            (e.ABS_Z, absinfo(TRIGGER)),
            (e.ABS_RZ, absinfo(TRIGGER)),
            (e.ABS_HAT0X, absinfo(HAT)),
            (e.ABS_HAT0Y, absinfo(HAT)),
        ],
        e.EV_FF: [e.FF_RUMBLE],
    }


PADS = {
    "360": dict(name="Microsoft X-Box 360 pad", vendor=0x045E, product=0x028E, version=0x0114),
    "steam": dict(name="Microsoft X-Box 360 pad 0", vendor=0x28DE, product=0x11FF, version=0x0001),
}


class Pads:
    def __init__(self, which, marks):
        self.devs = {}
        self.marks = open(marks, "a", buffering=1)
        for key in which:
            spec = PADS[key]
            self.devs[key] = UInput(caps(), bustype=e.BUS_USB, max_effects=16, **spec)
            # Of its own thread: whoever uploads an effect waits for the answer.
            threading.Thread(target=self.rumbles, args=(key,), daemon=True).start()

    def mark(self, pad, what):
        self.marks.write(f"{time.monotonic_ns()} {time.time_ns()} {pad} {what}\n")

    def rumbles(self, pad):
        """Answers rumble uploads as a driver would, and marks each one played."""
        dev, effects = self.devs[pad], {}
        while True:
            select.select([dev.fd], [], [])
            for ev in dev.read():
                if ev.type == e.EV_UINPUT and ev.code == e.UI_FF_UPLOAD:
                    up = dev.begin_upload(ev.value)
                    rumble = up.effect.u.ff_rumble_effect
                    effects[up.effect.id] = (
                        rumble.strong_magnitude,
                        rumble.weak_magnitude,
                        up.effect.ff_replay.length,
                    )
                    up.retval = 0
                    dev.end_upload(up)
                elif ev.type == e.EV_UINPUT and ev.code == e.UI_FF_ERASE:
                    er = dev.begin_erase(ev.value)
                    effects.pop(er.effect_id, None)
                    er.retval = 0
                    dev.end_erase(er)
                elif ev.type == e.EV_FF and ev.code in effects and ev.value:
                    self.mark(pad, "rumble " + " ".join(map(str, effects[ev.code])))

    def emit(self, pad, events, what):
        dev = self.devs[pad]
        for etype, code, value in events:
            dev.write(etype, code, value)
        dev.syn()
        self.mark(pad, what)

    def buttons(self, pad, names, value):
        codes = [BUTTONS[n] for n in names.split("+")]
        self.emit(pad, [(e.EV_KEY, c, value) for c in codes], f"{'down' if value else 'up'} {names}")

    def run(self, line):
        words = line.split()
        if not words:
            return
        cmd, args = words[0], words[1:]
        if cmd == "mark":
            self.mark("-", " ".join(args))
        elif cmd == "wait":
            time.sleep(int(args[0]) / 1000)
        elif cmd in ("press", "hold"):
            self.buttons(args[0], args[1], 1)
        elif cmd == "release":
            self.buttons(args[0], args[1], 0)
        elif cmd in ("tap", "chord"):
            ms = int(args[2]) if len(args) > 2 else 80
            self.buttons(args[0], args[1], 1)
            time.sleep(ms / 1000)
            self.buttons(args[0], args[1], 0)
        elif cmd == "stick":
            pad, side, x, y = args[0], args[1], float(args[2]), float(args[3])
            ax, ay = (e.ABS_X, e.ABS_Y) if side == "left" else (e.ABS_RX, e.ABS_RY)
            scale = lambda v: max(-32768, min(32767, round(v * 32767)))
            self.emit(pad, [(e.EV_ABS, ax, scale(x)), (e.EV_ABS, ay, scale(y))], f"stick {side} {x} {y}")
        elif cmd == "trigger":
            pad, side, v = args[0], args[1], float(args[2])
            code = e.ABS_Z if side == "lt" else e.ABS_RZ
            self.emit(pad, [(e.EV_ABS, code, round(max(0.0, min(1.0, v)) * 255))], f"trigger {side} {v}")
        elif cmd == "dpad":
            pad, d = args[0], args[1]
            ms = int(args[2]) if len(args) > 2 else 80
            code, value = {
                "up": (e.ABS_HAT0Y, -1),
                "down": (e.ABS_HAT0Y, 1),
                "left": (e.ABS_HAT0X, -1),
                "right": (e.ABS_HAT0X, 1),
            }[d]
            self.emit(pad, [(e.EV_ABS, code, value)], f"dpad {d}")
            time.sleep(ms / 1000)
            self.emit(pad, [(e.EV_ABS, code, 0)], f"dpad {d} centre")
        else:
            raise ValueError(f"unknown command: {line!r}")


def main():
    fifo, marks = sys.argv[1], sys.argv[2]
    which = sys.argv[3].split(",") if len(sys.argv) > 3 else list(PADS)
    if not os.path.exists(fifo):
        os.mkfifo(fifo, 0o600)
    pads = Pads(which, marks)
    for key, dev in pads.devs.items():
        print(f"{key}: {dev.device.path}", flush=True)
    # Kept open for writing too, so the read side doesn't see EOF between writers.
    keep = os.open(fifo, os.O_RDWR)
    with os.fdopen(keep, "r") as f:
        for line in f:
            try:
                pads.run(line.strip())
            except Exception as err:  # a bad command must not take the pads away
                print(f"pads: {err}", file=sys.stderr, flush=True)


if __name__ == "__main__":
    main()
