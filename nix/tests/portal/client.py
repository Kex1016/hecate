#!/usr/bin/env python3
"""A host app on the real xdg-desktop-portal frontend, the way any app reaches Crossroads.

    client.py <step> [args]

Each step prints what happens as it goes (`EVENT ...` lines) and ends with one line
`RESULT <json>`. Steps that need a person to answer a dialog wait for the answer; the test
script types it through hecate's seat meanwhile. Steps:

    settings                      Settings.ReadAll of org.freedesktop.appearance
    notify <id>                   Notification.AddNotification, then RemoveNotification on stdin EOF
    inhibit                       Inhibit (idle and suspend), held until stdin closes
    openuri <uri>                 OpenURI with ask=true (the AppChooser dialog)
    screenshot <interactive 0|1>  one Screenshot; prints the file's size
    screenshot-times <n>          n non-interactive screenshots, their times in ms
    screencast <types> <frames>   a ScreenCast session, the stream consumed by pipewiresrc and
                                  its buffers counted; held until stdin closes when frames is 0
    shortcuts                     GlobalShortcuts.BindShortcuts, then Activated signals until EOF
    background                    Background.RequestBackground
    wallpaper <file>              Wallpaper.SetWallpaperURI with a preview
    remote <keys>                 RemoteDesktop (keyboard), then the keys as NotifyKeyboardKeycode
    capture                       InputCapture: a barrier on the left edge of the first zone,
                                  Enable, then Activated / Deactivated until stdin closes
    show-items <file>             org.freedesktop.FileManager1.ShowItems (not a portal)
"""
import asyncio
import json
import os
import random
import subprocess
import sys
import time

from dbus_next import Message, MessageType, Variant
from dbus_next.aio import MessageBus

DEST = "org.freedesktop.portal.Desktop"
PATH = "/org/freedesktop/portal/desktop"
APP = os.environ.get("PORTAL_APP_ID", "org.example.Portal")


def say(*a):
    print(*a, flush=True)


def plain(v):
    if isinstance(v, Variant):
        return plain(v.value)
    if isinstance(v, dict):
        return {k: plain(x) for k, x in v.items()}
    if isinstance(v, (list, tuple)):
        return [plain(x) for x in v]
    if isinstance(v, bytes):
        return v.decode(errors="replace")
    return v


def layers():
    try:
        out = subprocess.run(["hecate", "msg", "--json", "layers"], capture_output=True, text=True, timeout=5).stdout
        return [l.get("namespace", "") for l in json.loads(out)]
    except Exception:
        return []


async def wait_layer(part, t0, timeout=30.0):
    """Seconds from t0 until a layer whose namespace contains `part` is mapped, else None."""
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if any(part in n for n in await asyncio.to_thread(layers)):
            return round(time.monotonic() - t0, 3)
        await asyncio.sleep(0.005)
    return None


class Portal:
    def __init__(self, bus):
        self.bus = bus
        self.sender = bus.unique_name[1:].replace(".", "_")
        self.waiting = {}
        self.signals = asyncio.Queue()
        bus.add_message_handler(self.on_message)

    def on_message(self, m):
        if m.message_type != MessageType.SIGNAL:
            return
        body = plain(m.body)
        if m.member == "Response" and m.path in self.waiting:
            fut = self.waiting.pop(m.path)
            if not fut.done():
                fut.set_result((body[0], body[1]))
            return
        say("EVENT signal", m.interface.rsplit(".", 1)[-1], m.member, json.dumps(body))
        self.signals.put_nowait((m.member, body))

    async def start(self):
        await self.bus.call(Message(destination="org.freedesktop.DBus", path="/org/freedesktop/DBus",
                                    interface="org.freedesktop.DBus", member="AddMatch", signature="s",
                                    body=[f"type='signal',sender='{DEST}'"]))
        # A host app says who it is once (xdp's host Registry); refused when it already knows.
        try:
            await self.call("host.portal.Registry", "Register", "sa{sv}", APP, {})
        except RuntimeError as e:
            say("EVENT register", str(e))

    async def call(self, iface, member, sig, *body, dest=DEST, path=PATH):
        r = await self.bus.call(Message(destination=dest, path=path,
                                        interface=iface if "." in iface and iface.startswith("org.") else "org.freedesktop." + iface,
                                        member=member, signature=sig, body=list(body)))
        if r.message_type == MessageType.ERROR:
            raise RuntimeError(f"{member}: {r.error_name} {r.body}")
        return r

    async def request(self, iface, member, sig, *body, timeout=300, opts_at=-1):
        """A call answered by a Request's Response; its options are argument `opts_at`
        (the last one, except in InputCapture.SetPointerBarriers)."""
        token = "t1_%d" % random.randrange(1 << 30)
        args = list(body)
        options = dict(args[opts_at])
        options["handle_token"] = Variant("s", token)
        args[opts_at] = options
        handle = f"{PATH}/request/{self.sender}/{token}"
        fut = asyncio.get_running_loop().create_future()
        self.waiting[handle] = fut
        await self.call(iface, member, sig, *args)
        code, results = await asyncio.wait_for(fut, timeout)
        say("EVENT response", member, code, json.dumps(results)[:400])
        return code, results

    async def session(self, iface, extra=None, sig="a{sv}", lead=()):
        opts = {"session_handle_token": Variant("s", "s%d" % random.randrange(1 << 30))}
        opts.update(extra or {})
        code, res = await self.request(iface, "CreateSession", sig, *lead, opts)
        assert code == 0, ("CreateSession", code, res)
        return res["session_handle"]

    async def close(self, session):
        await self.bus.call(Message(destination=DEST, path=session, interface="org.freedesktop.portal.Session",
                                    member="Close"))


async def stdin_closed():
    await asyncio.to_thread(sys.stdin.read)


async def main():
    step, *args = sys.argv[1:]
    bus = await MessageBus(negotiate_unix_fd=True).connect()
    p = Portal(bus)
    await p.start()
    out = {"step": step}

    if step == "settings":
        r = await p.call("portal.Settings", "ReadAll", "as", ["org.freedesktop.appearance"])
        out["appearance"] = plain(r.body[0]).get("org.freedesktop.appearance", {})
        r = await p.call("portal.Settings", "ReadOne", "ss", "org.freedesktop.appearance", "color-scheme")
        out["color_scheme"] = plain(r.body[0])

    elif step == "notify":
        nid = args[0]
        await p.call("portal.Notification", "AddNotification", "sa{sv}", nid, {
            "title": Variant("s", "Moth delivery"),
            "body": Variant("s", "a parcel of candles is at the door"),
            "priority": Variant("s", "urgent"),
        })
        say("EVENT added", nid)
        await stdin_closed()
        await p.call("portal.Notification", "RemoveNotification", "s", nid)
        out["removed"] = nid

    elif step == "inhibit":
        # 4 suspend | 8 idle
        code, res = await p.request("portal.Inhibit", "Inhibit", "sua{sv}", "", 12,
                                    {"reason": Variant("s", "the T1 test holds the screen on")})
        out["response"] = code
        say("EVENT holding")
        await stdin_closed()

    elif step == "openuri":
        code, res = await p.request("portal.OpenURI", "OpenURI", "ssa{sv}", "", args[0],
                                    {"ask": Variant("b", True)})
        out.update(response=code, results=res)

    elif step == "screenshot":
        interactive = args[0] == "1"
        t0 = time.monotonic()
        code, res = await p.request("portal.Screenshot", "Screenshot", "sa{sv}", "",
                                    {"interactive": Variant("b", interactive)})
        out.update(response=code, uri=res.get("uri"), s=round(time.monotonic() - t0, 3))
        if res.get("uri"):
            path = res["uri"].removeprefix("file://")
            out["size"] = subprocess.run(["magick", "identify", "-format", "%wx%h", path],
                                         capture_output=True, text=True).stdout

    elif step == "screenshot-times":
        times = []
        for _ in range(int(args[0])):
            t0 = time.monotonic()
            code, res = await p.request("portal.Screenshot", "Screenshot", "sa{sv}", "",
                                        {"interactive": Variant("b", False)})
            assert code == 0, (code, res)
            times.append(round((time.monotonic() - t0) * 1000, 1))
        times.sort()
        out.update(ms=times, p50=times[len(times) // 2], max=times[-1])

    elif step == "screencast":
        types, frames = int(args[0]), int(args[1])
        session = await p.session("portal.ScreenCast")
        code, res = await p.request("portal.ScreenCast", "SelectSources", "oa{sv}", session, {
            "types": Variant("u", types), "multiple": Variant("b", False),
            "cursor_mode": Variant("u", 2), "persist_mode": Variant("u", 0)})
        assert code == 0, ("SelectSources", code, res)
        t0 = time.monotonic()
        start = asyncio.ensure_future(p.request("portal.ScreenCast", "Start", "osa{sv}", session, "", {}))
        out["picker_s"] = await wait_layer("share", t0)
        say("EVENT picker", out["picker_s"])
        code, res = await start
        out.update(response=code, streams=res.get("streams"), start_s=round(time.monotonic() - t0, 3))
        if code == 0:
            reply = await p.call("portal.ScreenCast", "OpenPipeWireRemote", "oa{sv}", session, {})
            fd = reply.unix_fds[reply.body[0]]
            node = res["streams"][0][0]
            if frames:
                g0 = time.monotonic()
                try:
                    cp = await asyncio.to_thread(subprocess.run, [
                        "gst-launch-1.0", "pipewiresrc", f"fd={fd}", f"path={node}", "always-copy=true",
                        f"num-buffers={frames}", "!", "videoconvert", "!", "video/x-raw,format=RGBx", "!",
                        "identity", "silent=false", "!", "fakesink", "-v"],
                        pass_fds=(fd,), capture_output=True, text=True, timeout=90)
                    rc, gout, gerr = cp.returncode, cp.stdout, cp.stderr
                except subprocess.TimeoutExpired as e:
                    def text(b):
                        return b.decode(errors="replace") if isinstance(b, bytes) else (b or "")
                    rc, gout, gerr = "timeout", text(e.stdout), text(e.stderr)
                out["gst_rc"] = rc
                out["gst_err"] = gerr[-400:]
                # every buffer through identity prints one "chain" line
                out["buffers"] = gout.count("chain")
                out["seconds"] = round(time.monotonic() - g0, 2)
            else:
                say("EVENT casting", node)
                await stdin_closed()
            os.close(fd)
        await p.close(session)

    elif step == "shortcuts":
        session = await p.session("portal.GlobalShortcuts")
        code, res = await p.request("portal.GlobalShortcuts", "BindShortcuts", "oa(sa{sv})sa{sv}", session, [
            ["summon", {"description": Variant("s", "Summon the familiar"),
                        "preferred_trigger": Variant("s", "CTRL+SHIFT+m")}]], "", {})
        out.update(response=code, shortcuts=res.get("shortcuts"))
        say("EVENT bound", json.dumps(res.get("shortcuts")))
        if code == 0:
            await stdin_closed()

    elif step == "background":
        code, res = await p.request("portal.Background", "RequestBackground", "sa{sv}", "", {
            "reason": Variant("s", "keeps the moths fed"), "autostart": Variant("b", False)})
        out.update(response=code, results=res)

    elif step == "wallpaper":
        code, res = await p.request("portal.Wallpaper", "SetWallpaperURI", "ssa{sv}", "", "file://" + args[0], {
            "show-preview": Variant("b", True), "set-on": Variant("s", "background")})
        out.update(response=code, results=res)

    elif step == "remote":
        session = await p.session("portal.RemoteDesktop")
        code, res = await p.request("portal.RemoteDesktop", "SelectDevices", "oa{sv}", session, {
            "types": Variant("u", 3), "persist_mode": Variant("u", 0)})
        assert code == 0, ("SelectDevices", code, res)
        code, res = await p.request("portal.RemoteDesktop", "Start", "osa{sv}", session, "", {})
        out.update(response=code, devices=res.get("devices"))
        if code == 0:
            await asyncio.sleep(1)
            for k in [int(x) for x in args[0].split(",")]:
                for state in (1, 0):
                    await p.call("portal.RemoteDesktop", "NotifyKeyboardKeycode", "oa{sv}iu", session, {}, k, state)
                    await asyncio.sleep(0.05)
            await asyncio.sleep(1)
        await p.close(session)

    elif step == "capture":
        session = await p.session("portal.InputCapture", {"capabilities": Variant("u", 3)}, sig="sa{sv}", lead=("",))
        code, zones = await p.request("portal.InputCapture", "GetZones", "oa{sv}", session, {})
        assert code == 0, ("GetZones", code, zones)
        w, h, x, y = zones["zones"][0]
        barriers = [{"barrier_id": Variant("u", 1), "position": Variant("(iiii)", [x, y, x, y + h - 1])}]
        code, res = await p.request("portal.InputCapture", "SetPointerBarriers", "oa{sv}aa{sv}u", session, {},
                                    barriers, zones["zone_set"], opts_at=1)
        out["failed_barriers"] = res.get("failed_barriers")
        r = await p.call("portal.InputCapture", "ConnectToEIS", "oa{sv}", session, {})
        fd = r.unix_fds[0]
        await p.call("portal.InputCapture", "Enable", "oa{sv}", session, {})
        say("EVENT enabled")
        activated = []

        async def watch():
            while True:
                member, body = await p.signals.get()
                if member == "Activated":
                    activated.append(body[1])
                    say("EVENT activated")
                    await asyncio.sleep(0.5)
                    await p.call("portal.InputCapture", "Release", "oa{sv}", session, {
                        "activation_id": Variant("u", body[1].get("activation_id", 0)),
                        "cursor_position": Variant("(dd)", [960.0, 540.0])})
                    say("EVENT released")

        w_task = asyncio.ensure_future(watch())
        await stdin_closed()
        w_task.cancel()
        out["activated"] = len(activated)
        os.close(fd)
        await p.close(session)

    elif step == "show-items":
        uri = "file://" + args[0]
        await p.call("org.freedesktop.FileManager1", "ShowItems", "ass", [uri], "",
                     dest="org.freedesktop.FileManager1", path="/org/freedesktop/FileManager1")
        out["shown"] = uri

    else:
        raise SystemExit(f"client.py: unknown step {step}")

    say("RESULT " + json.dumps(out))


asyncio.run(main())
