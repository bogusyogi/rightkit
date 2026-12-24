import assert from "node:assert/strict";
import test from "node:test";
import type { EventForm } from "../src/client.ts";
import { eventPatch } from "../src/lib/calendarLayout.ts";

const opened: EventForm = {
  id: "e1", calendarId: "team", summary: "Planning", start: "2026-05-25T10:00", end: "2026-05-25T11:00",
  allDay: false, attendees: "me@x.com, Bob@x.com", reminderMinutes: "", addMeet: true,
  recurrence: "", recurEnd: "never", recurUntil: "", recurCount: "", recurByday: [],
};
const edited = (change: Partial<EventForm>, series = false) =>
  eventPatch({ ...opened, ...change, original: { form: opened, series } }, "Asia/Kolkata");
const iso = (local: string) => new Date(local).toISOString();

test("an event saved without a change sends nothing", () => {
  assert.deepEqual(edited({}), {});
  assert.deepEqual(edited({ attendees: "bob@x.com me@x.com" }), {});
});

test("a new title is all that is sent", () => {
  assert.deepEqual(edited({ summary: "Review" }), { summary: "Review" });
});

test("guests are added and removed by name", () => {
  assert.deepEqual(edited({ attendees: "me@x.com, dan@x.com" }), {
    addAttendees: ["dan@x.com"], removeAttendees: ["Bob@x.com"],
  });
});

test("only the moved end of an event is sent, and a series says what was shown", () => {
  const end = "2026-05-25T12:00";
  assert.deepEqual(edited({ end }), { endRfc3339: iso(end), allDay: false, timeZone: "Asia/Kolkata" });
  assert.deepEqual(edited({ end }, true).seriesShown, {
    startRfc3339: iso(opened.start), endRfc3339: iso(opened.end),
  });
});

test("an all-day event sends dates", () => {
  assert.deepEqual(edited({ allDay: true }), {
    startRfc3339: "2026-05-25", endRfc3339: "2026-05-25", allDay: true, timeZone: "Asia/Kolkata",
  });
});

test("Meet, reminder and repeat are sent when they were set", () => {
  assert.deepEqual(edited({ addMeet: false, reminderMinutes: "5", recurrence: "DAILY" }), {
    addMeet: false, reminderMinutes: 5, recurrence: "RRULE:FREQ=DAILY",
  });
});
