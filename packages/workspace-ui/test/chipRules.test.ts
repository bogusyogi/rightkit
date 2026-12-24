import assert from "node:assert/strict";
import test from "node:test";
import type { CalEvent, DriveFile } from "../src/client.ts";
import { chipTime, eventTitle } from "../src/lib/calendarLayout.ts";
import { driveThumbnailLink } from "../src/lib/driveFiles.ts";

const labels = { calendarUntitled: "Untitled", calendarOnlineMarker: "Meet" } as const;
const timed = { id: "e", summary: "", start: "2026-05-25T10:00:00Z", end: "", all_day: false, meet_link: "" } as unknown as CalEvent;

test("an all-day event shows no chip time, a timed one shows its start", () => {
  assert.equal(chipTime({ ...timed, all_day: true } as CalEvent, labels as never), null);
  assert.notEqual(chipTime(timed, labels as never), null);
});

test("the online marker is added only when asked and the event has a Meet link", () => {
  const meet = { ...timed, meet_link: "https://meet.example/abc" } as CalEvent;
  assert.equal(chipTime(meet, labels as never).endsWith(" · Meet"), false);
  assert.equal(chipTime(meet, labels as never, true).endsWith(" · Meet"), true);
  assert.equal(chipTime(timed, labels as never, true).endsWith(" · Meet"), false);
});

test("an untitled event falls back to the untitled label", () => {
  assert.equal(eventTitle(timed, labels as never), "Untitled");
  assert.equal(eventTitle({ ...timed, summary: "Planning" } as CalEvent, labels as never), "Planning");
});

test("a folder never shows a thumbnail; a file shows its own when it has one", () => {
  const file = { id: "f", name: "a", mime_type: "application/pdf", thumbnail_link: "https://t.example/a", is_folder: false } as unknown as DriveFile;
  assert.equal(driveThumbnailLink(file), "https://t.example/a");
  assert.equal(driveThumbnailLink({ ...file, is_folder: true } as DriveFile), null);
  assert.equal(driveThumbnailLink({ ...file, thumbnail_link: "" } as DriveFile), null);
});
