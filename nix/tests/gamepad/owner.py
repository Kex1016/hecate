"""The plan's owner check (part 2, as G0 corrected it), written plainly in Python: the test's
oracle for G1's answer and a baseline for the "owner scan <= 5 ms" budget.

  python3 owner.py [--focused-pid N] [--repeat N]

Prints JSON: the pad nodes, every holder (pid, comm, node, app id), whether the focused window
owns the pad ("game") or not ("free"), and the scan time in ms (min / median / max over
--repeat runs). Rules:

- a pad node is an event or js node whose input device has BTN_GAMEPAD (0x130) in `key` and
  ABS_X/ABS_Y in `abs`; under /devices/virtual/ only Steam's (vendor 28de), unless
  HECATE_TEST_PADS=1 (G1's switch for uinput test pads, honoured the same way here);
- a holder is any of the user's processes with such a node open, except this one, the shell,
  the Steam client (comm `steam`) and anything in the ignore list (browsers by default);
- the focused window owns the pad when a holder descends from its pid (walking ppid) or carries
  the same SteamAppId as a process of the window.
"""

import json
import os
import statistics
import sys
import time

IGNORE = {"firefox", "zen", "zen-bin", "chromium", "chrome", "brave", "antimicrox"}
BTN_GAMEPAD = 0x130


def bits(text):
    """A sysfs capability bitmap (space separated hex words, most significant first) as an int."""
    value = 0
    for word in text.split():
        value = (value << 64) | int(word, 16)
    return value


def pad_nodes(test_pads):
    """`test_pads`: count every virtual pad, not just Steam's."""
    nodes = {}
    base = "/sys/class/input"
    for name in os.listdir(base):
        if not (name.startswith("event") or name.startswith("js")):
            continue
        dev = os.path.realpath(os.path.join(base, name, "device"))
        try:
            caps = os.path.join(dev, "capabilities")
            key = bits(open(os.path.join(caps, "key")).read())
            absb = bits(open(os.path.join(caps, "abs")).read())
            vid = open(os.path.join(dev, "id", "vendor")).read().strip()
            pid = open(os.path.join(dev, "id", "product")).read().strip()
        except OSError:
            continue
        if not (key >> BTN_GAMEPAD) & 1 or (absb & 0b11) != 0b11:
            continue
        if "/devices/virtual/" in dev and vid != "28de" and not test_pads:
            continue
        nodes[f"/dev/input/{name}"] = f"{vid}:{pid}"
    return nodes


def proc(pid, name):
    try:
        with open(f"/proc/{pid}/{name}", "rb") as f:
            return f.read()
    except OSError:
        return b""


def appid(pid):
    for kv in proc(pid, "environ").split(b"\0"):
        if kv.startswith(b"SteamAppId=") or kv.startswith(b"STEAM_COMPAT_APP_ID="):
            value = kv.split(b"=", 1)[1].decode()
            if value not in ("", "0"):
                return value
    return None


def ppid(pid):
    stat = proc(pid, "stat").decode(errors="replace")
    # The comm field can hold spaces and parentheses: ppid is the second field after the last ')'.
    try:
        return int(stat.rsplit(")", 1)[1].split()[1])
    except (IndexError, ValueError):
        return 0


def scan(focused, test_pads):
    nodes = pad_nodes(test_pads)
    me, uid = os.getpid(), os.getuid()
    holders = []
    for entry in os.listdir("/proc"):
        if not entry.isdigit() or int(entry) == me:
            continue
        pid = int(entry)
        try:
            if os.stat(f"/proc/{pid}").st_uid != uid:
                continue
            fds = os.listdir(f"/proc/{pid}/fd")
        except OSError:
            continue
        held = []
        for fd in fds:
            try:
                target = os.readlink(f"/proc/{pid}/fd/{fd}")
            except OSError:
                continue
            if target in nodes:
                held.append(target)
        if not held:
            continue
        comm = proc(pid, "comm").decode().strip()
        # The Steam client never counts, nor the shell itself (its shell menu reads the pads).
        if comm in ("steam", "hecate-shell") or comm in IGNORE:
            continue
        holders.append({"pid": pid, "comm": comm, "nodes": sorted(set(held)), "appid": appid(pid)})

    owner, game = "free", None
    if focused:
        window_ids = {appid(focused)} - {None}
        for h in holders:
            p, seen = h["pid"], set()
            while p > 1 and p not in seen:
                if p == focused:
                    break
                seen.add(p)
                p = ppid(p)
            if p == focused or (h["appid"] and h["appid"] in window_ids):
                owner, game = "game", h["pid"]
                break
    return {"pads": nodes, "holders": holders, "owner": owner, "game": game}


def main():
    focused = int(sys.argv[sys.argv.index("--focused-pid") + 1]) if "--focused-pid" in sys.argv else None
    repeat = int(sys.argv[sys.argv.index("--repeat") + 1]) if "--repeat" in sys.argv else 1
    test_pads = os.environ.get("HECATE_TEST_PADS") == "1"
    times = []
    for _ in range(repeat):
        t = time.perf_counter()
        result = scan(focused, test_pads)
        times.append((time.perf_counter() - t) * 1000)
    result["scan_ms"] = {"min": min(times), "median": statistics.median(times), "max": max(times), "runs": repeat}
    result["processes"] = sum(1 for p in os.listdir("/proc") if p.isdigit())
    print(json.dumps(result))


if __name__ == "__main__":
    main()
