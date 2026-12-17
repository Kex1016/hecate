#!/usr/bin/env python3
"""A fake MPRIS player (Cider) and two tray items on the session bus, for the media panel, the bar and the now-playing widget."""
import asyncio

from dbus_next import Variant
from dbus_next.aio import MessageBus
from dbus_next.service import PropertyAccess, ServiceInterface, dbus_property, method, signal


class Root(ServiceInterface):
    def __init__(self):
        super().__init__("org.mpris.MediaPlayer2")

    @dbus_property(access=PropertyAccess.READ)
    def Identity(self) -> "s":
        return "Cider"

    @dbus_property(access=PropertyAccess.READ)
    def DesktopEntry(self) -> "s":
        return "cider"

    @dbus_property(access=PropertyAccess.READ)
    def CanRaise(self) -> "b":
        return False

    @dbus_property(access=PropertyAccess.READ)
    def CanQuit(self) -> "b":
        return False

    @dbus_property(access=PropertyAccess.READ)
    def HasTrackList(self) -> "b":
        return False


class Player(ServiceInterface):
    def __init__(self):
        super().__init__("org.mpris.MediaPlayer2.Player")

    @method()
    def PlayPause(self):
        pass

    @dbus_property(access=PropertyAccess.READ)
    def PlaybackStatus(self) -> "s":
        return "Playing"

    @dbus_property(access=PropertyAccess.READ)
    def Metadata(self) -> "a{sv}":
        return {
            "mpris:trackid": Variant("o", "/track/1"),
            "xesam:title": Variant("s", "Windowlicker"),
            "xesam:artist": Variant("as", ["Aphex Twin"]),
            "xesam:album": Variant("s", "Windowlicker EP"),
            "mpris:length": Variant("x", 367_000_000),
        }

    @dbus_property(access=PropertyAccess.READ)
    def Position(self) -> "x":
        return 92_000_000

    @dbus_property(access=PropertyAccess.READ)
    def Rate(self) -> "d":
        return 1.0

    @dbus_property(access=PropertyAccess.READ)
    def Volume(self) -> "d":
        return 1.0

    @dbus_property(access=PropertyAccess.READ)
    def CanControl(self) -> "b":
        return True

    @dbus_property(access=PropertyAccess.READ)
    def CanPlay(self) -> "b":
        return True

    @dbus_property(access=PropertyAccess.READ)
    def CanPause(self) -> "b":
        return True

    @dbus_property(access=PropertyAccess.READ)
    def CanGoNext(self) -> "b":
        return True

    @dbus_property(access=PropertyAccess.READ)
    def CanGoPrevious(self) -> "b":
        return True

    @dbus_property(access=PropertyAccess.READ)
    def CanSeek(self) -> "b":
        return True


def icon(size):
    # a filled circle, light on dark, ARGB32 big-endian
    data = bytearray()
    c = (size - 1) / 2
    for y in range(size):
        for x in range(size):
            d = ((x - c) ** 2 + (y - c) ** 2) ** 0.5
            if d < size * 0.45:
                a, v = 255, (230 if d < size * 0.25 else 90)
                data += bytes([a, v, v, v])
            else:
                data += bytes([0, 0, 0, 0])
    return [size, size, bytes(data)]


class Item(ServiceInterface):
    def __init__(self, ident, title):
        super().__init__("org.kde.StatusNotifierItem")
        self.ident, self.title = ident, title

    @dbus_property(access=PropertyAccess.READ)
    def Category(self) -> "s":
        return "ApplicationStatus"

    @dbus_property(access=PropertyAccess.READ)
    def Id(self) -> "s":
        return self.ident

    @dbus_property(access=PropertyAccess.READ)
    def Title(self) -> "s":
        return self.title

    @dbus_property(access=PropertyAccess.READ)
    def Status(self) -> "s":
        return "Active"

    @dbus_property(access=PropertyAccess.READ)
    def IconName(self) -> "s":
        return ""

    @dbus_property(access=PropertyAccess.READ)
    def IconPixmap(self) -> "a(iiay)":
        return [icon(22)]

    @dbus_property(access=PropertyAccess.READ)
    def ItemIsMenu(self) -> "b":
        return False

    @dbus_property(access=PropertyAccess.READ)
    def ToolTip(self) -> "(sa(iiay)ss)":
        return ["", [], self.title, "synced 2 minutes ago"]

    @method()
    def Activate(self, x: "i", y: "i"):
        pass


async def main():
    bus = await MessageBus().connect()
    bus.export("/org/mpris/MediaPlayer2", Root())
    bus.export("/org/mpris/MediaPlayer2", Player())
    await bus.request_name("org.mpris.MediaPlayer2.cider")
    for n, (ident, title) in enumerate([("syncthing", "Syncthing"), ("nextcloud", "Nextcloud")]):
        b = await MessageBus().connect()
        b.export("/StatusNotifierItem", Item(ident, title))
        name = f"org.kde.StatusNotifierItem-{1000 + n}-1"
        await b.request_name(name)
        for _ in range(100):
            try:
                intro = await b.introspect("org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher")
                w = b.get_proxy_object("org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher", intro)
                await w.get_interface("org.kde.StatusNotifierWatcher").call_register_status_notifier_item(name)
                break
            except Exception:
                await asyncio.sleep(0.2)
    await asyncio.Future()


asyncio.run(main())
