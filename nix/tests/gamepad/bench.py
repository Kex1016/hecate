"""bench.py <out dir>: joins bench.sh's marks with the shell's WAYLAND_DEBUG commits.

A mark's latency is the time to the first commit with a buffer attached (a frame, not the
layer surface's initial empty commit) on a hecate-shell:padHome surface after it (open: the
home's first frame; right: the frame that moves the focus). The first open is
cold (art read and dithered); the rest open with the art cached.
"""

import json
import re
import statistics
import sys

WL = re.compile(r"^\[(\d\d):(\d\d):(\d\d)\.(\d{6})\]\s+(?:\{[^}]*\}\s+)?(->)?\s*(\w+)#(\d+)\.(\w+)\((.*)\)")


def tod_us(h, m, s, us):
    return ((int(h) * 60 + int(m)) * 60 + int(s)) * 1_000_000 + int(us)


def main():
    out = sys.argv[1]
    surfaces, commits, attached = {}, [], set()
    for line in open(f"{out}/shell.log", errors="replace"):
        m = WL.match(line)
        if not m:
            continue
        t = tod_us(*m.group(1, 2, 3, 4))
        iface, oid, method, args = m.group(6, 7, 8, 9)
        if method == "get_layer_surface":
            ns = re.search(r'"hecate-shell:([^"]+)"', args)
            sid = re.search(r"wl_surface#(\d+)", args)
            if ns and sid:
                surfaces[sid.group(1)] = ns.group(1)
        elif iface == "wl_surface" and method == "attach":
            if not args.startswith("nil"):
                attached.add(oid)
        elif iface == "wl_surface" and method == "commit" and oid in attached:
            attached.discard(oid)
            if surfaces.get(oid) == "padHome":
                commits.append(t)
        elif iface == "wl_surface" and method == "destroy":
            surfaces.pop(oid, None)
    marks, msg_cost = [], []
    for line in open(f"{out}/marks"):
        kind, us = line.split()
        if kind == "msg-cost":
            msg_cost.append(int(us) / 1000)
            continue
        us = int(us) % 86_400_000_000  # the log's time of day, UTC
        marks.append((kind, us))
    lat = {"open": [], "right": []}
    for kind, t in marks:
        if kind in lat:
            nxt = next((c for c in commits if c >= t), None)
            if nxt is not None and nxt - t < 5_000_000:
                lat[kind].append((nxt - t) / 1000)
    res = {
        "home open, first (cold art), ms": lat["open"][0] if lat["open"] else None,
        "home open, art cached, ms (median, max, n)": (
            [statistics.median(lat["open"][1:]), max(lat["open"][1:]), len(lat["open"]) - 1] if len(lat["open"]) > 1 else None
        ),
        "move to frame, ms (median, max, n)": (
            [statistics.median(lat["right"]), max(lat["right"]), len(lat["right"])] if lat["right"] else None
        ),
        "one `hecate-shell msg` round trip, ms (median, max, n)": (
            [statistics.median(msg_cost), max(msg_cost), len(msg_cost)] if msg_cost else None
        ),
        "padHome frames": len(commits),
    }
    json.dump(res, open(f"{out}/results.json", "w"), indent=1)
    print(json.dumps(res, indent=1))


if __name__ == "__main__":
    main()
