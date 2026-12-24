#!/usr/bin/env python3
"""An app that sends one notification and waits for its answer, as only its sender hears it.

    notify.py <app> <summary> [<action> <label>]...

Prints `SENT <id>`, then `ACTION <id> <action>`, `REPLY <id> <text>` and `CLOSED <id> <reason>` as
they come. Stop it when done.
"""
import asyncio
import sys

from dbus_next import Variant
from dbus_next.aio import MessageBus

NAME = "org.freedesktop.Notifications"
PATH = "/org/freedesktop/Notifications"


async def main():
    app, summary, *actions = sys.argv[1:]
    bus = await MessageBus().connect()
    proxy = bus.get_proxy_object(NAME, PATH, await bus.introspect(NAME, PATH))
    server = proxy.get_interface(NAME)

    def say(*words):
        print(*words, flush=True)

    server.on_action_invoked(lambda i, action: say("ACTION", i, action))
    server.on_notification_closed(lambda i, reason: say("CLOSED", i, reason))
    server.on_notification_replied(lambda i, text: say("REPLY", i, text))
    hints = {"urgency": Variant("y", 1)}
    say("SENT", await server.call_notify(app, 0, "", summary, "are you there?", actions, hints, -1))
    await asyncio.Event().wait()


asyncio.run(main())
