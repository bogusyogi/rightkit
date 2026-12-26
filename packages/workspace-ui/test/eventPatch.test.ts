import assert from "node:assert/strict";
import test from "node:test";
import type { EventForm } from "../src/client.ts";
import { eventPatch, repeatCount, repeatRule } from "../src/lib/calendarLayout.ts";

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

test("only the moved end of an event is sent, and never this computer's time zone", () => {
  const end = "2026-05-25T12:00";
  assert.deepEqual(edited({ end }), { endRfc3339: iso(end), allDay: false });
});

test("a whole series says how far it moved on the clock", () => {
  assert.deepEqual(edited({ start: "2026-05-25T11:00", end: "2026-05-25T12:00" }, true), {
    allDay: false, series: { startShift: 3600, endShift: 3600 },
  });
  // Over a change to or from summer time, in whatever zone this test runs.
  assert.equal(edited({ start: "2026-12-25T10:00" }, true).series?.startShift, 214 * 86_400);
  assert.deepEqual(edited({ summary: "Review" }, true), { summary: "Review", series: { startShift: 0, endShift: 0 } });
  assert.deepEqual(edited({}, true), {});
  assert.throws(() => edited({ allDay: true }, true), /all day/);
});

test("an all-day event ends on the day after its last one", () => {
  assert.deepEqual(edited({ allDay: true }), {
    startRfc3339: "2026-05-25", endRfc3339: "2026-05-26", allDay: true,
  });
  const days: EventForm = { ...opened, allDay: true, start: "2026-05-25T09:00", end: "2026-05-27T10:00" };
  const patch = (change: Partial<EventForm>) =>
    eventPatch({ ...days, ...change, original: { form: days, series: false } }, "Asia/Kolkata");
  assert.deepEqual(patch({ summary: "Trip" }), { summary: "Trip" });
  assert.deepEqual(patch({ end: "2026-05-28T10:00" }), { endRfc3339: "2026-05-29", allDay: true });
  assert.equal(patch({ allDay: false }).timeZone, "Asia/Kolkata");
});

test("Meet, reminder and repeat are sent when they were set", () => {
  assert.deepEqual(edited({ addMeet: false, reminderMinutes: "5", recurrence: "DAILY" }), {
    addMeet: false, reminderMinutes: 5, recurrence: "RRULE:FREQ=DAILY",
  });
});

test("an end after N takes 1 to 730 repeats, and nothing else makes a rule", () => {
  assert.deepEqual(["1", " 12 ", "730"].map(repeatCount), [1, 12, 730]);
  assert.deepEqual(["", " ", "0", "731", "-2", "1.5", "3x"].map(repeatCount), [null, null, null, null, null, null, null]);
  assert.equal(repeatRule({ ...opened, recurrence: "DAILY", recurEnd: "count", recurCount: "3" }), "RRULE:FREQ=DAILY;COUNT=3");
  assert.throws(() => repeatRule({ ...opened, recurrence: "DAILY", recurEnd: "count", recurCount: "" }), /COUNT/);
  // An edit sends the rule too.
  assert.throws(() => edited({ recurrence: "DAILY", recurEnd: "count", recurCount: "731" }), /COUNT/);
});
