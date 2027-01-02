#!/usr/bin/env python3
"""Checks for ical.py: python3 scripts/apple/test_ical.py"""

import datetime as dt
import sys
import time
import unittest
from pathlib import Path

sys.dont_write_bytecode = True  # the shell may run from a read-only store
sys.path.insert(0, str(Path(__file__).resolve().parent))
import ical  # noqa: E402

Z = dt.timezone.utc
WIN = (dt.datetime(2026, 10, 1, tzinfo=Z), dt.datetime(2027, 2, 1, tzinfo=Z))


def starts(body: str) -> list[str]:
    text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n" + body.strip().replace("\n", "\r\n") + "\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    return sorted(e["start"] for e in ical.events_from_ics(text, *WIN))


class Recurrence(unittest.TestCase):
    def test_weekly_keeps_wall_time_across_dst(self):
        self.assertEqual(starts("UID:a\nDTSTART;TZID=Europe/Budapest:20261020T090000\nRRULE:FREQ=WEEKLY;UNTIL=20261105T000000Z"),
                         ["2026-10-20T09:00:00+02:00", "2026-10-27T09:00:00+01:00", "2026-11-03T09:00:00+01:00"])

    def test_last_friday(self):
        self.assertEqual(starts("UID:a\nDTSTART:20260925T170000Z\nRRULE:FREQ=MONTHLY;BYDAY=-1FR;COUNT=4"),
                         ["2026-10-30T17:00:00+00:00", "2026-11-27T17:00:00+00:00", "2026-12-25T17:00:00+00:00"])

    def test_last_weekday_bysetpos(self):
        self.assertEqual(starts("UID:a\nDTSTART:20261030T080000Z\nRRULE:FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1;COUNT=3"),
                         ["2026-10-30T08:00:00+00:00", "2026-11-30T08:00:00+00:00", "2026-12-31T08:00:00+00:00"])

    def test_monthly_31st_skips_short_months(self):
        self.assertEqual(starts("UID:a\nDTSTART:20260831T100000Z\nRRULE:FREQ=MONTHLY;COUNT=5"),
                         ["2026-10-31T10:00:00+00:00", "2026-12-31T10:00:00+00:00", "2027-01-31T10:00:00+00:00"])

    def test_exdate_and_moved_instance(self):
        self.assertEqual(starts("UID:a\nDTSTART:20261101T100000Z\nRRULE:FREQ=DAILY;COUNT=4\nEXDATE:20261102T100000Z\nEND:VEVENT\n"
                                "BEGIN:VEVENT\nUID:a\nRECURRENCE-ID:20261103T100000Z\nDTSTART:20261103T150000Z"),
                         ["2026-11-01T10:00:00+00:00", "2026-11-03T15:00:00+00:00", "2026-11-04T10:00:00+00:00"])

    def test_all_day_biweekly(self):
        self.assertEqual(starts("UID:a\nDTSTART;VALUE=DATE:20261102\nRRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,FR;UNTIL=20261130"),
                         ["2026-11-02T00:00:00", "2026-11-06T00:00:00", "2026-11-16T00:00:00", "2026-11-20T00:00:00", "2026-11-30T00:00:00"])

    def test_a_counted_series_by_the_minute_is_not_walked_from_its_start(self):
        rule = "UID:a\nDTSTART:00020101T000000Z\nRRULE:FREQ=MINUTELY;COUNT=%d"
        began = time.monotonic()
        self.assertEqual(starts(rule % 2000), [])
        self.assertEqual(len(starts(rule % 2_000_000_000)), ical.MAX_INSTANCES)
        self.assertEqual(starts("UID:a\nDTSTART:19900101T000000Z\nRRULE:FREQ=MINUTELY;COUNT=0")[0], "2026-10-01T00:00:00+00:00")
        self.assertLess(time.monotonic() - began, 3)

    def test_a_count_ends_inside_the_window(self):
        self.assertEqual(starts("UID:a\nDTSTART:20260930T220000Z\nRRULE:FREQ=HOURLY;COUNT=5"),
                         ["2026-10-01T00:00:00+00:00", "2026-10-01T01:00:00+00:00", "2026-10-01T02:00:00+00:00"])

    def test_an_absurd_event_costs_only_itself(self):
        good = "UID:good\nDTSTART:20261101T100000Z\nEND:VEVENT\nBEGIN:VEVENT\nUID:bad\n"
        for bad in ("DTSTART:20261101T110000Z\nDURATION:P999999999W", "DTSTART:20261101T110000Z\nRRULE:FREQ=YEARLY;INTERVAL=99999",
                    "DTSTART:20261101T110000Z\nRRULE:FREQ=DAILY;INTERVAL=999999999", "DTSTART;VALUE=DATE:00010101",
                    "DTSTART:20261101T110000Z\nDTEND:99991231T235959Z\nRRULE:FREQ=DAILY"):
            self.assertIn("2026-11-01T10:00:00+00:00", starts(good + bad), bad)

    def test_old_unbounded_series_reaches_the_window(self):
        self.assertEqual(len(starts("UID:a\nDTSTART:20100101T080000Z\nRRULE:FREQ=DAILY")), 123)

    def test_yearly_nth_weekday(self):
        self.assertEqual(starts("UID:a\nDTSTART;VALUE=DATE:20201126\nRRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=4TH"), ["2026-11-26T00:00:00"])


class Alarms(unittest.TestCase):
    def alarms(self, event: str, *valarms: str) -> list:
        body = event + "".join(f"\nBEGIN:VALARM\n{a}\nEND:VALARM" for a in valarms)
        text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n" + body.replace("\n", "\r\n") + "\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        return [e["alarms"] for e in ical.events_from_ics(text, *WIN)]

    TIMED = "UID:a\nDTSTART:20261124T100000Z\nDTEND:20261124T110000Z"

    def test_relative_to_start_and_end(self):
        self.assertEqual(self.alarms(self.TIMED, "ACTION:DISPLAY\nTRIGGER:-PT15M", "ACTION:AUDIO\nTRIGGER:-P1D",
                                     "ACTION:DISPLAY\nTRIGGER;RELATED=END:-PT5M", "ACTION:DISPLAY\nTRIGGER:PT0S"),
                         [[-55, 0, 15, 1440]])

    def test_a_fixed_time_counts_once(self):
        fixed = "ACTION:DISPLAY\nTRIGGER;VALUE=DATE-TIME:20261124T093000Z"
        self.assertEqual(self.alarms(self.TIMED, fixed), [[30]])
        self.assertEqual(self.alarms(self.TIMED + "\nRRULE:FREQ=DAILY;COUNT=2", fixed), [[], []])

    def test_apples_none_and_email_alarms_are_left_out(self):
        self.assertEqual(self.alarms(self.TIMED, "ACTION:NONE\nTRIGGER;VALUE=DATE-TIME:19760401T005545Z",
                                     "ACTION:EMAIL\nTRIGGER:-PT10M", "ACTION:DISPLAY\nTRIGGER:garbage"), [[]])

    def test_every_instance_of_a_series_has_them(self):
        self.assertEqual(self.alarms(self.TIMED + "\nRRULE:FREQ=WEEKLY;COUNT=3", "ACTION:DISPLAY\nTRIGGER:-PT10M"),
                         [[10], [10], [10]])

    def test_all_day_alarm_is_counted_from_midnight(self):
        self.assertEqual(self.alarms("UID:a\nDTSTART;VALUE=DATE:20261124", "ACTION:DISPLAY\nTRIGGER:-PT15H"), [[900]])

    def test_an_alarm_that_cannot_be_read_fails_alone(self):
        absurd = ["TRIGGER:-P9999999999999D", "TRIGGER:-P999999999D", f"TRIGGER:-PT{'9' * 5000}M",
                  "TRIGGER;VALUE=DATE-TIME:99999999T999999Z"]
        for trigger in absurd:
            with self.subTest(trigger=trigger[:40]):
                self.assertEqual(self.alarms(self.TIMED, f"ACTION:DISPLAY\n{trigger}", "ACTION:DISPLAY\nTRIGGER:-PT5M"),
                                 [[5]])

    def test_no_more_than_a_handful(self):
        many = [f"ACTION:DISPLAY\nTRIGGER:-PT{n}M" for n in range(1, 20)]
        self.assertEqual(len(self.alarms(self.TIMED, *many)[0]), ical.MAX_ALARMS)


class Text(unittest.TestCase):
    def test_a_title_stays_one_line(self):
        _, text = ical.new_event("Lunch\rRRULE:FREQ=DAILY\x00\r\nATTENDEE:x", *WIN, False, "a\rb", "c\rd")
        event = ical.parse(text)[0].children[0]
        self.assertEqual((event.get("RRULE"), event.get("ATTENDEE")), (None, None))
        self.assertEqual(ical.text_value(event.value("SUMMARY")), "Lunch\nRRULE:FREQ=DAILY\nATTENDEE:x")

    def test_new_event_round_trip(self):
        uid, text = ical.new_event("lunch, with Anna; " + "x" * 80, dt.datetime(2026, 11, 24, 11, tzinfo=Z),
                                   dt.datetime(2026, 11, 24, 12, tzinfo=Z), False, "Bartók", "a\nb")
        ev = ical.events_from_ics(text, *WIN)[0]
        self.assertEqual((ev["uid"], ev["title"], ev["notes"]), (uid, "lunch, with Anna; " + "x" * 80, "a\nb"))
        self.assertTrue(all(len(line.encode()) <= 75 for line in text.split("\r\n")))

    def test_icloud_vcard(self):
        c = ical.contacts_from_vcf("BEGIN:VCARD\nVERSION:3.0\nFN:Kovács Anna\nN:Kovács;Anna;;;\n"
                                   "item1.EMAIL;type=INTERNET;type=pref:anna@example.hu\nitem1.X-ABLabel:_$!<Other>!$_\n"
                                   "TEL;type=CELL;type=VOICE:+36 30 123 4567\nBDAY;VALUE=date:1604-03-14\nEND:VCARD\n"
                                   "BEGIN:VCARD\nVERSION:3.0\nFN:family\nX-ADDRESSBOOKSERVER-KIND:group\nEND:VCARD\n")
        self.assertEqual(len(c), 1)
        self.assertEqual((c[0]["first"], c[0]["emails"][0]["type"], c[0]["phones"][0]["type"], c[0]["birthday"]),
                         ("Anna", "other", "mobile", "--03-14"))


if __name__ == "__main__":
    unittest.main()
