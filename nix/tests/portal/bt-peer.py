#!/usr/bin/env python3
"""The far side of the Bluetooth pairing: btvirt's second controller (hci1), powered, visible
and pairable, with a NoInputNoOutput agent that says yes to everything it is asked. Runs as
root on the system bus until killed. The shell's own agent answers for hci0, the shell's
adapter, because the shell starts the pairing (BlueZ asks the agent of the caller of Pair).

    bt-peer.py <adapter path, /org/bluez/hci1> [power others: /org/bluez/hci0 ...]
"""
import asyncio
import sys

from dbus_next import BusType, Variant
from dbus_next.aio import MessageBus
from dbus_next.service import ServiceInterface, method

AGENT = "/t1/peer_agent"


class Agent(ServiceInterface):
    def __init__(self):
        super().__init__("org.bluez.Agent1")

    @method()
    def Release(self):
        print("agent released", flush=True)

    @method()
    def RequestPinCode(self, device: "o") -> "s":
        print(f"pin code for {device}", flush=True)
        return "0000"

    @method()
    def RequestPasskey(self, device: "o") -> "u":
        print(f"passkey for {device}", flush=True)
        return 0

    @method()
    def DisplayPasskey(self, device: "o", passkey: "u", entered: "q"):
        print(f"display passkey {passkey} for {device}", flush=True)

    @method()
    def DisplayPinCode(self, device: "o", pincode: "s"):
        print(f"display pin {pincode} for {device}", flush=True)

    @method()
    def RequestConfirmation(self, device: "o", passkey: "u"):
        print(f"confirmed {passkey} for {device}", flush=True)

    @method()
    def RequestAuthorization(self, device: "o"):
        print(f"authorized {device}", flush=True)

    @method()
    def AuthorizeService(self, device: "o", uuid: "s"):
        print(f"authorized service {uuid} for {device}", flush=True)

    @method()
    def Cancel(self):
        print("cancelled", flush=True)


async def set_props(bus, path, props):
    intro = await bus.introspect("org.bluez", path)
    obj = bus.get_proxy_object("org.bluez", path, intro)
    p = obj.get_interface("org.freedesktop.DBus.Properties")
    for name, (sig, value) in props.items():
        await p.call_set("org.bluez.Adapter1", name, Variant(sig, value))


async def main():
    peer, *others = sys.argv[1:]
    bus = await MessageBus(bus_type=BusType.SYSTEM).connect()
    for path in others:
        await set_props(bus, path, {"Powered": ("b", True)})
    await set_props(bus, peer, {
        "Powered": ("b", True),
        "Alias": ("s", "t1-familiar"),
        "Pairable": ("b", True),
        "PairableTimeout": ("u", 0),
        "DiscoverableTimeout": ("u", 0),
        "Discoverable": ("b", True),
    })
    bus.export(AGENT, Agent())
    intro = await bus.introspect("org.bluez", "/org/bluez")
    mgr = bus.get_proxy_object("org.bluez", "/org/bluez", intro).get_interface("org.bluez.AgentManager1")
    await mgr.call_register_agent(AGENT, "NoInputNoOutput")
    await mgr.call_request_default_agent(AGENT)
    print("peer ready", flush=True)
    await asyncio.Event().wait()


asyncio.run(main())
