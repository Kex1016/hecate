#!/usr/bin/env python3
"""Turns bench.sh's logs into N1's numbers.

    parse.py <out dir> [label]             a Markdown table for one toolkit
    parse.py --json <out dir>              the same numbers as JSON
    parse.py --count <role> <log>          buffer commits so far on surfaces of a role

A frame counts when the client commits a buffer to a surface (WAYLAND_DEBUG=1 prints every
request with a wall-clock timestamp; the Rust wayland-backend uses the same format in both
toolkits). Surfaces get a role from the request that made them: a layer surface by its
namespace (spike-bar -> bar, spike-launcher -> launcher), an xdg_popup -> popup, an
ext_session_lock surface -> lock. Timestamps are time of day in UTC, microseconds.
"""
import json, os, re, statistics, sys

DAY = 86_400_000_000
WL = re.compile(
    r"^\[(\d\d):(\d\d):(\d\d)\.(\d{6})\]\s+(?:\{[^}]*\}\s+)?(->)?\s*(\w+)#(\d+)\.(\w+)\((.*)\)\s*$"
)
ROLE_NS = {"spike-bar": "bar", "spike-launcher": "launcher"}


def tod(epoch_us):
    return int(epoch_us) % DAY


def delta_ms(later, earlier):
    return ((later - earlier) % DAY) / 1000


def parse(path):
    role = {}  # wl_surface id -> role
    xdg = {}  # xdg_surface id -> wl_surface id
    attached = set()
    frames = []  # (t, role, surface)
    keys = []  # t of key presses received by a keyboard focused on a surface of ours
    kb_focus = {}  # wl_keyboard id -> entered wl_surface id
    marks = {}  # SPIKE phase/t0 markers
    commit_strings = []
    mem = {}
    misc = {}
    unlock_sent = None
    lock_events = []
    lock_created = []
    for line in open(path, errors="replace"):
        line = line.rstrip("\n")
        m = WL.match(line)
        if m:
            h, mi, se, us, send, iface, oid, req, args = m.groups()
            t = ((int(h) * 60 + int(mi)) * 60 + int(se)) * 1_000_000 + int(us)
            if send:
                if iface == "zwlr_layer_shell_v1" and req == "get_layer_surface":
                    s = re.search(r"wl_surface#(\d+)", args).group(1)
                    ns = re.search(r'"([^"]*)"\s*$', args).group(1)
                    role[s] = ROLE_NS.get(ns, ns)
                elif iface == "xdg_wm_base" and req == "get_xdg_surface":
                    x = re.search(r"xdg_surface#(\d+)", args).group(1)
                    xdg[x] = re.search(r"wl_surface#(\d+)", args).group(1)
                elif iface == "xdg_surface" and req == "get_popup":
                    if oid in xdg:
                        role[xdg[oid]] = "popup"
                elif iface == "ext_session_lock_v1" and req == "get_lock_surface":
                    s = re.search(r"wl_surface#(\d+)", args).group(1)
                    role[s] = "lock"
                    lock_created.append(t)
                elif iface == "ext_session_lock_v1" and req == "unlock_and_destroy":
                    unlock_sent = t
                elif iface == "wl_surface" and req == "attach":
                    if "nil" not in args:
                        attached.add(oid)
                elif iface == "wl_surface" and req == "commit" and oid in attached:
                    attached.discard(oid)
                    frames.append((t, role.get(oid, "?"), oid))
            else:
                if iface == "wl_keyboard" and req == "enter":
                    sm = re.search(r"wl_surface#(\d+)", args)
                    kb_focus[oid] = sm.group(1) if sm else None
                elif iface == "wl_keyboard" and req == "key":
                    # A second connection (iced's clipboard thread) binds its own keyboard,
                    # which never enters a surface: count only the focused one.
                    # iced binds the seat twice on its connection, so every key arrives on
                    # two keyboards: keep one keyboard's (the first bound).
                    parts = [p.strip() for p in args.split(",")]
                    if parts and parts[-1] == "1" and kb_focus.get(oid):
                        keys.append((t, int(oid)))
                elif iface == "zwp_text_input_v3" and req == "commit_string":
                    commit_strings.append(args)
                elif iface == "ext_session_lock_v1":
                    lock_events.append(req)
            continue
        if line.startswith("SPIKE "):
            parts = line.split()
            if parts[1] == "phase":
                marks[parts[2]] = tod(parts[3])
            elif parts[1] == "t0":
                marks["t0"] = tod(parts[2])
            elif parts[1] == "mem":
                k = parts[2].rstrip(":")
                mem[k] = int(parts[3]) / 1024  # kB -> MB
            else:
                misc[parts[1]] = " ".join(parts[2:])
    if keys:
        first_kb = min(k for _, k in keys)
        keys = [t for t, k in keys if k == first_kb]
    return dict(
        role=role, frames=frames, keys=keys, marks=marks, commit_strings=commit_strings,
        mem=mem, misc=misc, unlock_sent=unlock_sent, lock_events=lock_events,
        lock_created=lock_created,
    )


def in_phase(t, marks, start, end):
    a, b = marks.get(start), marks.get(end)
    if a is None:
        return False
    after = (t - a) % DAY < DAY // 2
    before = b is None or (b - t) % DAY < DAY // 2
    return after and before


def start_numbers(p):
    t0 = p["marks"].get("t0")
    firsts = {}
    for t, r, s in p["frames"]:
        if r == "bar" and s not in firsts:
            firsts[s] = t
    out = {"bars_drawn": len(firsts)}
    if t0 is not None and firsts:
        out["start_ms"] = max(delta_ms(t, t0) for t in firsts.values())
        out["first_bar_ms"] = min(delta_ms(t, t0) for t in firsts.values())
    return out


def idle_numbers(p, path):
    n = sum(1 for t, _, _ in p["frames"] if in_phase(t, p["marks"], "idle", "end"))
    out = {"idle_frames": n}
    ps = path[:-4] + ".pidstat"
    if os.path.exists(ps):
        lines = open(ps).read().splitlines()
        head = next((l.split() for l in lines if "%CPU" in l), None)
        cpu = []
        if head:
            # "# Time" is two tokens in some sysstat versions, a plain time in others
            col = head.index("%CPU") - (1 if head[0] == "#" else 0)
            for l in lines:
                f = l.split()
                if f and re.match(r"^\d\d:\d\d:\d\d$", f[0]) and "%CPU" not in l and len(f) > col:
                    cpu.append(float(f[col]))
        if cpu:
            out["idle_cpu"] = statistics.mean(cpu)
    return out


def typing_numbers(p):
    lat = []
    missed = 0
    launcher_frames = [t for t, r, _ in p["frames"] if r == "launcher"]
    for k in p["keys"]:
        if not in_phase(k, p["marks"], "typing", "settled"):
            continue
        nxt = next((f for f in launcher_frames if (f - k) % DAY < DAY // 2), None)
        if nxt is not None and delta_ms(nxt, k) < 100:
            lat.append(delta_ms(nxt, k))
        else:
            missed += 1
    frames = sum(1 for t in launcher_frames if in_phase(t, p["marks"], "typing", "settled"))
    return {"key_latency": lat, "typing_frames": frames, "keys": len(lat), "keys_without_frame": missed}


def pct(v, q):
    s = sorted(v)
    return s[min(len(s) - 1, int(round(q * (len(s) - 1))))] if s else None


def med(v):
    v = [x for x in v if x is not None]
    return statistics.median(v) if v else None


def collect(root):
    res = {"start": [], "type": []}
    for kind in ("start", "type"):
        i = 1
        while os.path.exists(f"{root}/{kind}-{i}.log"):
            path = f"{root}/{kind}-{i}.log"
            p = parse(path)
            r = {}
            r.update(start_numbers(p))
            r.update(idle_numbers(p, path))
            if kind == "type":
                r.update(typing_numbers(p))
            r["mem"] = p["mem"]
            res[kind].append(r)
            i += 1
    if os.path.exists(f"{root}/popup.log"):
        p = parse(f"{root}/popup.log")
        res["popup_frames"] = sum(1 for _, r, _ in p["frames"] if r == "popup")
    if os.path.exists(f"{root}/ime.log"):
        p = parse(f"{root}/ime.log")
        out = open(f"{root}/ime.out").read() if os.path.exists(f"{root}/ime.out") else ""
        queries = re.findall(r"^SPIKE query (.*)$", out, re.M)
        res["ime"] = {
            "commit_strings": p["commit_strings"],
            "final_query": queries[-1] if queries else None,
            "state": p["misc"].get("ime-state"),
        }
    if os.path.exists(f"{root}/lock.log"):
        p = parse(f"{root}/lock.log")
        lock_surfaces = [s for s, r in p["role"].items() if r == "lock"]
        drawn = {s for _, r, s in p["frames"] if r == "lock"}
        created_after_replug = [t for t in p["lock_created"] if in_phase(t, p["marks"], "replug", "unlock")]
        res["lock"] = {
            "lock_surfaces": len(lock_surfaces),
            "drawn": len(drawn),
            "locked_event": "locked" in p["lock_events"],
            "alive_after_unplug": p["misc"].get("alive-after-unplug"),
            "alive_after_replug": p["misc"].get("alive-after-replug"),
            "surfaces_created_after_replug": len(created_after_replug),
            "unlock_sent": p["unlock_sent"] is not None,
            "exited_after_unlock": p["misc"].get("exited-after-unlock"),
        }
    return res


def fmt(v):
    if v is None:
        return "–"
    if isinstance(v, float):
        return f"{v:.0f}" if abs(v) >= 10 else f"{v:.1f}"
    return str(v)


def table(root, label):
    res = collect(root)
    S, T = res["start"], res["type"]
    all_keys = [x for r in T for x in r.get("key_latency", [])]
    rows = [
        ("Start to bar drawn on both outputs (ms)", [r.get("start_ms") for r in S]),
        ("Start to first bar (ms)", [r.get("first_bar_ms") for r in S]),
        ("Launcher key to frame, median (ms)", [med(r.get("key_latency", [])) for r in T]),
        ("Launcher key to frame, p95 (ms)", [pct(r.get("key_latency", []), 0.95) for r in T]),
        ("Launcher key to frame, worst (ms)", [max(r["key_latency"]) if r.get("key_latency") else None for r in T]),
        ("Keys measured", [r.get("keys") for r in T]),
        ("Keys with no frame within 100 ms", [r.get("keys_without_frame") for r in T]),
        ("Idle 20 s, bars: frames", [r.get("idle_frames") for r in S]),
        ("Idle 20 s, bars: CPU %", [r.get("idle_cpu") for r in S]),
        ("Idle 20 s, bars + launcher: frames", [r.get("idle_frames") for r in T]),
        ("Idle 20 s, bars + launcher: CPU %", [r.get("idle_cpu") for r in T]),
        ("RSS, bars only (MB)", [r["mem"].get("VmRSS") for r in S]),
        ("RSS, bars + launcher (MB)", [r["mem"].get("VmRSS") for r in T]),
        ("PSS, bars + launcher (MB)", [r["mem"].get("Pss") for r in T]),
        ("Peak RSS, bars + launcher (MB)", [r["mem"].get("VmHWM") for r in T]),
    ]
    lines = [f"## {label}", "", "| Measure | runs | median |", "| --- | --- | --- |"]
    for title, vals in rows:
        lines.append(f"| {title} | {' / '.join(fmt(v) for v in vals)} | **{fmt(med(vals))}** |")
    lines.append(f"| Launcher key to frame, all keys pooled: median / p95 (ms) | {len(all_keys)} keys | **{fmt(med(all_keys))} / {fmt(pct(all_keys, 0.95))}** |")
    lines.append("")
    lines.append(f"- popup frames drawn: {res.get('popup_frames')}")
    lines.append(f"- IME: {json.dumps(res.get('ime'), ensure_ascii=False)}")
    lines.append(f"- lock: {json.dumps(res.get('lock'))}")
    return "\n".join(lines)


def main():
    a = sys.argv[1:]
    if a and a[0] == "--count":
        p = parse(a[2])
        print(sum(1 for _, r, _ in p["frames"] if r == a[1]))
    elif a and a[0] == "--json":
        print(json.dumps(collect(a[1]), indent=1, ensure_ascii=False))
    else:
        print(table(a[0], a[1] if len(a) > 1 else a[0]))


if __name__ == "__main__":
    main()
