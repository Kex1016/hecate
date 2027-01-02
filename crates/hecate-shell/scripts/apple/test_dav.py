#!/usr/bin/env python3
"""Checks for dav.py against small servers on this machine: python3 scripts/apple/test_dav.py"""

import argparse
import contextlib
import fcntl
import gzip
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


def in_chunks(*parts: bytes, end=b"0\r\n\r\n", extra="") -> bytes:
    return (f"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n{extra}\r\n".encode()
            + b"".join(b"%x\r\n%s\r\n" % (len(part), part) for part in parts) + end)


def multistatus(*props: tuple[str, str]) -> bytes:
    return ('<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/" '
            'xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="urn:ietf:params:xml:ns:carddav">'
            + "".join(f"<d:response><d:href>{href}</d:href><d:propstat><d:prop>{prop}</d:prop>"
                      "<d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>" for href, prop in props)
            + "</d:multistatus>").encode()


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


class BrokenOff(Case):
    """An answer that ends too early is an error, and the last good copy stays, also for the next sync."""

    def cut_answers(self, whole: bytes, status: str):
        """One answer for each way a body can travel, every one cut after its first event."""
        part = whole[:whole.index(b"SUMMARY:second")]
        chunked = lambda raw: raw.replace(b"200 OK", status.encode(), 1)
        zipped = gzip.compress(whole)
        return {
            "declared length": answer(part, status=status, length=len(whole), extra='ETag: "2"\r\n'),
            "nothing of the body": answer(b"", status=status, length=len(whole)),
            "between two chunks": chunked(in_chunks(part, end=b"", extra='ETag: "2"\r\n')),
            "inside a chunk": chunked(in_chunks(part, end=b"400\r\nDESCR")),
            "no length at all": f'HTTP/1.1 {status}\r\nETag: "2"\r\n\r\n'.encode() + part,
            # never asked for, and not read: an error too, whole or not
            "compressed": answer(zipped, status=status, extra="Content-Encoding: gzip\r\n"),
            "compressed and cut": answer(zipped[:-9], status=status, length=len(zipped), extra="Content-Encoding: gzip\r\n"),
        }

    def synced(self, sync) -> tuple[str, list[str]]:
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            sync.sync_calendars()
        return json.loads(out.getvalue())["state"], [e["title"] for e in json.loads((self.dir / "events.json").read_text())]

    def test_a_subscription_keeps_its_events(self):
        whole = calendar("first").replace(b"END:VCALENDAR\r\n", b"") + calendar("second").replace(b"BEGIN:VCALENDAR\r\n", b"")
        now = {}
        server = self.serve(lambda: [now["answer"]])
        for how, cut in self.cut_answers(whole, "200 OK").items():
            for good in (answer(whole, extra='ETag: "1"\r\n'), in_chunks(whole[:50], whole[50:])):
                with self.subTest(how):
                    sync = self.sync(feed=server.url)
                    sync.force = True
                    now["answer"] = good
                    self.assertEqual(self.synced(sync), ("ok", ["first", "second"]))
                    now["answer"] = cut
                    self.assertEqual(self.synced(sync), ("error", ["first", "second"]))
                    kept = dav.read_json(sync.cache_file(f"feed|{server.url}"), {})
                    self.assertNotEqual(kept["etag"], '"2"', "the cut copy must not pass for the newest one")

    def test_a_caldav_calendar_keeps_its_events(self):
        data = lambda title: f"<d:getetag>{title}</d:getetag><c:calendar-data>{calendar(title).decode()}</c:calendar-data>"
        whole = multistatus(("/cal/1.ics", data("first")), ("/cal/2.ics", data("second")))
        now = {}

        def reply():
            if server.asked[-1].startswith("PROPFIND"):
                return [answer(multistatus(("/cal/", f"<cs:getctag>{now['tag']}</cs:getctag>")), status="207 Multi-Status")]
            return [now["answer"]]

        server = self.serve(reply)
        good = answer(whole, status="207 Multi-Status")
        for n, (how, cut) in enumerate(self.cut_answers(whole, "207 Multi-Status").items()):
            with self.subTest(how), mock.patch.object(dav, "secret", lambda _: "pw"):
                sync = self.sync()
                sync.accounts = [{"id": "home", "name": "home", "kind": "caldav", "user": "me", "username": "me", "url": server.url,
                                  "calendars": [{"href": server.url + "/cal/", "name": "home"}]}]
                now.update(tag=f"{n}-old", answer=good)
                self.assertEqual(self.synced(sync), ("ok", ["first", "second"]))
                now.update(tag=f"{n}-new", answer=cut)
                self.assertEqual(self.synced(sync), ("error", ["first", "second"]))
                now.update(answer=good)
                self.assertEqual(self.synced(sync), ("ok", ["first", "second"]), "the cut answer was not kept")

    def test_an_address_book_keeps_its_cards(self):
        whole = multistatus(("/book/1.vcf", "<d:getetag>1</d:getetag>"), ("/book/2.vcf", "<d:getetag>2</d:getetag>"))
        part = whole[:whole.index(b"/book/2.vcf")]
        for cut in (answer(part, status="207 Multi-Status", length=len(whole)),
                    b"HTTP/1.1 207 Multi-Status\r\n\r\n" + part):
            server = self.serve(cut)
            with self.assertRaises(dav.Failure):
                dav.fetch_book(server.url + "/book/", ("me", "pw"), {})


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
