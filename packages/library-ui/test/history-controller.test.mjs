import { test } from "node:test";
import assert from "node:assert/strict";
import { plainAppName } from "../dist/history/delivery-row.js";
import { clipLabel, collectSince, dateRange, exportRows, groupByDay, startOfDay, wordCount } from "../dist/history/history-controller.js";

const noon = new Date(2026, 4, 10, 12).getTime();

test("date ranges start at midnight and yesterday ends at today", () => {
  const today = startOfDay(noon);
  assert.deepEqual(dateRange("all", noon), { from: null, until: null });
  assert.deepEqual(dateRange("today", noon), { from: today, until: null });
  assert.deepEqual(dateRange("yesterday", noon), { from: today - 86_400_000, until: today });
  assert.equal(dateRange("week", noon).from, today - 6 * 86_400_000);
});

test("clip lengths and word counts", () => {
  assert.equal(clipLabel(999), "");
  assert.equal(clipLabel(4000), "4s");
  assert.equal(clipLabel(65_000), "1:05");
  assert.equal(wordCount("  two  words "), 2);
});

test("csv export quotes every cell", () => {
  const rows = [{ time: "t", app: 'a"b', status: "s", text: "x", original: "" }];
  assert.equal(exportRows(rows, "csv"), 'time,app,status,text,original\r\n"t","a""b","s","x",""');
  assert.equal(exportRows(rows, "txt"), '[t] a"b\nx\n');
});

test("rows of one day share a group", () => {
  const rows = [{ delivered_at_ms: noon }, { delivered_at_ms: noon - 1 }, { delivered_at_ms: noon - 86_400_000 }];
  assert.deepEqual(groupByDay(rows).map((g) => g.rows.length), [2, 1]);
});

test("paging stops at the last page or an empty one", async () => {
  const offsets = [];
  const all = await collectSince(async (q) => {
    offsets.push(q.offset);
    return { items: [q.offset], total: 3, has_more: q.offset < 2 };
  }, 0);
  assert.deepEqual(all, [0, 1, 2]);
  assert.deepEqual(offsets, [0, 1, 2]);
});

test("the app name drops .exe and is capitalised", () => {
  const config = { fileSourceKind: "f", syncedSourceKind: "s", labels: { unknownApp: "?" } };
  assert.equal(plainAppName({ target: { process_name: "code.EXE" } }, config), "Code");
  assert.equal(plainAppName({ target: { window_title: " Notes " } }, config), "Notes");
  assert.equal(plainAppName({}, config), "?");
});
