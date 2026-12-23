import { test } from "node:test";
import assert from "node:assert/strict";
import { fmtDate, fmtDuration, parseTimestamp } from "../dist/queue/lib/format.js";

test("fmtDuration renders minutes and zero-padded seconds", () => {
  assert.equal(fmtDuration(0), "0:00");
  assert.equal(fmtDuration(9.9), "0:09");
  assert.equal(fmtDuration(65), "1:05");
  assert.equal(fmtDuration(3599.5), "59:59");
});

test("parseTimestamp reads epoch seconds, epoch milliseconds and ISO text", () => {
  assert.equal(parseTimestamp("1700000000")?.getTime(), 1700000000 * 1000);
  assert.equal(parseTimestamp("1700000000000")?.getTime(), 1700000000000);
  assert.equal(parseTimestamp("  1700000000  ")?.getTime(), 1700000000 * 1000);
  assert.equal(parseTimestamp("2024-01-02T03:04:05Z")?.toISOString(), "2024-01-02T03:04:05.000Z");
});

test("parseTimestamp returns null for unparseable input", () => {
  assert.equal(parseTimestamp("not a date"), null);
  assert.equal(parseTimestamp(""), null);
});

test("fmtDate passes unparseable values through unchanged", () => {
  assert.equal(fmtDate("not a date"), "not a date");
});

test("fmtDate formats a parseable value into a non-raw date string", () => {
  const out = fmtDate("2024-01-02T03:04:05Z");
  assert.notEqual(out, "2024-01-02T03:04:05Z");
  assert.match(out, /2024/);
});
