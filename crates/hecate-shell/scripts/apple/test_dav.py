#!/usr/bin/env python3
"""Checks for dav.py against small servers on this machine: python3 scripts/apple/test_dav.py"""

import argparse
import contextlib
import fcntl
import io
import json
import socket
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True  # the shell may run from a read-only store
sys.path.insert(0, str(Path(__file__).resolve().parent))
import dav  # noqa: E402

DAY = (dav.now() + dav.dt.timedelta(days=2)).strftime("%Y%m%d")


def calendar(title: str) -> bytes:
    return (f"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:{title}\r\nDTSTART:{DAY}T100000Z\r\n"
            f"SUMMARY:{title}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n").encode()


def answer(body: bytes, status="200 OK", length=None, extra="") -> bytes:
    size = len(body) if length is None else length
    return f"HTTP/1.1 {status}\r\nContent-Length: {size}\r\n{extra}\r\n".encode() + body


class Server:
    """Answers every request with the bytes that `reply` yields, and keeps what was asked."""

    def __init__(self, reply):
        self.reply, self.asked, self.stop = reply, [], False
        self.sock = socket.create_server(("127.0.0.1", 0))
        self.url = "http://127.0.0.1:%d" % self.sock.getsockname()[1]
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            try:
                peer, _ = self.sock.accept()
            except OSError:
                return
            threading.Thread(target=self.one, args=(peer,), daemon=True).start()

    def one(self, peer):
        with peer, contextlib.suppress(OSError):
            self.asked.append(peer.recv(65536).decode("latin-1"))
            for part in self.reply():
                if self.stop:
                    return
                peer.sendall(part)

    def close(self):
        self.stop = True
        self.sock.close()


class Case(unittest.TestCase):
    def serve(self, *parts) -> Server:
        server = Server(parts[0] if callable(parts[0]) else lambda: parts)
        self.addCleanup(server.close)
        return server

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.dir = Path(folder.name)
        dav.start_clock()

    def sync(self, **subscriptions) -> dav.Sync:
        accounts = "".join(
            f'[[account]]\nid = "{name}"\nkind = "ics"\n[[account.calendar]]\nhref = "{url}"\nname = "{name}"\n'
            for name, url in subscriptions.items())
        (self.dir / "calendars.toml").write_text(accounts)
        return dav.Sync(argparse.Namespace(
            config=str(self.dir / "calendars.toml"), state=str(self.dir), local=str(self.dir / "local.ics"),
            contacts=str(self.dir / "contacts.json")))

    def run_sync(self, **subscriptions):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.sync(**subscriptions).sync_calendars()
        states = {line["account"]: line["state"] for line in map(json.loads, out.getvalue().splitlines())}
        return states, [e["title"] for e in json.loads((self.dir / "events.json").read_text())]


class Servers(Case):
    def test_a_cut_off_answer_costs_only_its_own_calendar(self):
        short = self.serve(answer(b"BEGIN:VCAL", length=1000))
        garbage = self.serve(b"not http at all\r\n\r\n")
        failing = self.serve(answer(b"oops", status="500 No", length=1000))
        good = self.serve(answer(calendar("fine")))
        states, titles = self.run_sync(short=short.url, garbage=garbage.url, failing=failing.url, good=good.url)
        self.assertEqual(states, {"short": "error", "garbage": "error", "failing": "error", "good": "ok"})
        self.assertEqual(titles, ["fine"])

    def test_anything_unexpected_in_one_calendar_leaves_the_others(self):
        good = self.serve(answer(calendar("fine")))
        real = dav.Sync.ics_objects

        def objects(sync, account, cal):
            if account["id"] == "odd":
                raise KeyError("surprise")
            return real(sync, account, cal)

        with mock.patch.object(dav.Sync, "ics_objects", objects), contextlib.redirect_stderr(io.StringIO()):
            states, titles = self.run_sync(odd="http://127.0.0.1:9", good=good.url)
        self.assertEqual((states, titles), ({"odd": "error", "good": "ok"}, ["fine"]))

    def test_an_answer_without_an_end_is_refused(self):
        def endless():
            yield b"HTTP/1.1 200 OK\r\n\r\n"
            while True:
                yield b"x" * 65536

        server = self.serve(endless)
        with mock.patch.object(dav, "MAX_BODY", 1 << 20), self.assertRaisesRegex(dav.Failure, "too large"):
            dav.request("GET", server.url)

    def test_a_server_that_drips_is_given_up(self):
        def drip(head):
            def reply():
                yield head
                while True:
                    time.sleep(0.05)
                    yield b"x"
            return reply

        for head in (b"HTTP/1.1 200 OK\r\n\r\n", b"HTTP/1.1 200 OK\r\nX-Slow: "):
            server = self.serve(drip(head))
            began = time.monotonic()
            with mock.patch.object(dav, "REQUEST_LIMIT", 0.4), self.assertRaises(dav.Failure):
                dav.request("GET", server.url)
            self.assertLess(time.monotonic() - began, 5)

    def test_a_run_that_took_too_long_asks_no_more_servers(self):
        good = self.serve(answer(calendar("fine")))
        with mock.patch.object(dav, "RUN_LIMIT", 0):
            dav.start_clock()
            states, _ = self.run_sync(good=good.url)
        self.assertEqual((states, good.asked), ({"good": "error"}, []))


class Redirects(Case):
    def test_the_password_stays_with_its_site(self):
        for a, b, same in [
            ("caldav.icloud.com", "p42-caldav.icloud.com", True),
            ("dav.example.org", "cloud.example.org", True),
            ("dav.example.co.uk", "cloud.example.co.uk", True),
            ("dav.example.co.uk", "evil.co.uk", False),
            ("me.duckdns.org", "evil.duckdns.org", False),
            ("10.0.1.10", "192.168.1.10", False),
            ("10.0.1.10", "10.0.1.10", True),
            ("example.org", "example.com", False),
        ]:
            self.assertEqual(dav.same_site(f"https://{a}/x", f"https://{b}/y"), same, (a, b))

    def test_only_web_addresses_are_opened(self):
        secret = self.dir / "secret"
        secret.write_text("BEGIN:VCALENDAR")
        for address in (secret.as_uri(), "ftp://127.0.0.1/x"):
            with self.assertRaisesRegex(dav.Failure, "https"):
                dav.request("GET", address)
            server = self.serve(answer(b"", status="302 Found", extra=f"Location: {address}\r\n"))
            with self.assertRaisesRegex(dav.Failure, "https"):
                dav.request("GET", server.url)


class Create(Case):
    def test_an_event_that_was_saved_is_reported_as_saved(self):
        for start in ("1850-01-01T10:00:00+00:00", "9500-01-01T10:00:00+00:00"):
            event = self.sync().create({"title": "far", "start": start})
            self.assertEqual((event["title"], event["calendar"], event["writable"]), ("far", "local", True))

    def test_it_says_so_when_another_run_keeps_the_lock(self):
        with open(self.dir / ".lock", "w") as held, mock.patch.object(dav, "LOCK_WAIT", 0.2):
            fcntl.flock(held, fcntl.LOCK_EX)
            with open(self.dir / ".lock", "w") as lock, self.assertRaisesRegex(dav.Failure, "syncing"):
                dav.take_lock(lock)


if __name__ == "__main__":
    unittest.main()
