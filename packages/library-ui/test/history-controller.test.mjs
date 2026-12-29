import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { plainAppName } from "../dist/history/delivery-row.js";
import {
  clipLabel,
  collectSince,
  dateRange,
  dayLabel,
  exportRows,
  groupByDay,
  startOfDay,
  wordCount,
} from "../dist/history/history-controller.js";
import { dateFilterRange, dayLabel as listDayLabel } from "../dist/list/format.js";

const noon = new Date(2026, 4, 10, 12).getTime();

test("date ranges start at midnight and yesterday ends at today", () => {
  const today = new Date(2026, 4, 10, 0, 0, 0, 0).getTime();
  const yesterday = new Date(2026, 4, 9, 0, 0, 0, 0).getTime();
  const weekStart = new Date(2026, 4, 4, 0, 0, 0, 0).getTime();
  const monthStart = new Date(2026, 3, 11, 0, 0, 0, 0).getTime();
  assert.equal(startOfDay(noon), today);
  assert.deepEqual(dateRange("all", noon), { from: null, until: null });
  assert.deepEqual(dateRange("today", noon), { from: today, until: null });
  assert.deepEqual(dateRange("yesterday", noon), { from: yesterday, until: today });
  assert.equal(dateRange("week", noon).from, weekStart);
  assert.equal(dateRange("month", noon).from, monthStart);
});

test("calendar boundaries stay on local midnight across DST spring-forward and fall-back transitions", () => {
  const verifyDst = () => {
    const words = { today: "Today", yesterday: "Yesterday" };

    // Spring-forward: America/New_York 2026-03-08 is a 23-hour day (02:00 jumps to 03:00).
    const mar7Late = new Date(2026, 2, 7, 23, 30, 0, 0).getTime();
    const mar8Start = new Date(2026, 2, 8, 0, 0, 0, 0).getTime();
    const mar8Late = new Date(2026, 2, 8, 23, 59, 59, 999).getTime();
    const mar9Start = new Date(2026, 2, 9, 0, 0, 0, 0).getTime();
    const mar9Noon = new Date(2026, 2, 9, 12, 0, 0, 0).getTime();
    const mar10Start = new Date(2026, 2, 10, 0, 0, 0, 0).getTime();

    assert.deepEqual(dateRange("yesterday", mar9Noon), { from: mar8Start, until: mar9Start });
    assert.deepEqual(dateFilterRange("yesterday", mar9Noon), { fromMs: mar8Start, untilMs: mar9Start });
    assert.deepEqual(dateFilterRange("today", mar8Start + 3600_000), { fromMs: mar8Start, untilMs: mar9Start });
    assert.deepEqual(dateFilterRange("today", mar9Noon), { fromMs: mar9Start, untilMs: mar10Start });
    // Edge rows: 23:30 on Mar 7 must be excluded from yesterday, while 00:00..23:59 on Mar 8 are included.
    const springYesterday = dateRange("yesterday", mar9Noon);
    assert.equal(mar7Late >= springYesterday.from && mar7Late < springYesterday.until, false);
    assert.equal(mar8Start >= springYesterday.from && mar8Start < springYesterday.until, true);
    assert.equal(mar8Late >= springYesterday.from && mar8Late < springYesterday.until, true);
    assert.equal(mar9Start >= springYesterday.from && mar9Start < springYesterday.until, false);
    assert.equal(dayLabel(mar8Start, words, "en-US", mar9Noon), "Yesterday");
    assert.equal(dayLabel(mar7Late, words, "en-US", mar9Noon) !== "Yesterday", true);
    assert.equal(listDayLabel(mar8Start, mar9Noon), "Yesterday");
    assert.equal(listDayLabel(mar7Late, mar9Noon) !== "Yesterday", true);
    // Rolling 7-day filter in list/format stays a rolling 7*24h interval.
    assert.deepEqual(dateFilterRange("week", mar9Noon), { fromMs: mar9Noon - 7 * 24 * 3600_000, untilMs: null });
    // Calendar 7-day window in history-controller stays on local midnight 6 days back.
    assert.equal(dateRange("week", mar9Noon).from, new Date(2026, 2, 3, 0, 0, 0, 0).getTime());

    // Fall-back: America/New_York 2026-11-01 is a 25-hour day (02:00 repeats).
    const oct31Late = new Date(2026, 9, 31, 23, 30, 0, 0).getTime();
    const nov1Start = new Date(2026, 10, 1, 0, 0, 0, 0).getTime();
    const nov1Early = new Date(2026, 10, 1, 0, 30, 0, 0).getTime();
    const nov1Late = new Date(2026, 10, 1, 23, 59, 59, 999).getTime();
    const nov2Start = new Date(2026, 10, 2, 0, 0, 0, 0).getTime();
    const nov2Noon = new Date(2026, 10, 2, 12, 0, 0, 0).getTime();

    assert.deepEqual(dateRange("yesterday", nov2Noon), { from: nov1Start, until: nov2Start });
    assert.deepEqual(dateFilterRange("yesterday", nov2Noon), { fromMs: nov1Start, untilMs: nov2Start });
    assert.deepEqual(dateFilterRange("today", nov1Early), { fromMs: nov1Start, untilMs: nov2Start });
    // Edge rows: 00:30 on Nov 1 must be included in yesterday (not omitted by 24h subtraction).
    const fallYesterday = dateRange("yesterday", nov2Noon);
    assert.equal(oct31Late >= fallYesterday.from && oct31Late < fallYesterday.until, false);
    assert.equal(nov1Start >= fallYesterday.from && nov1Start < fallYesterday.until, true);
    assert.equal(nov1Early >= fallYesterday.from && nov1Early < fallYesterday.until, true);
    assert.equal(nov1Late >= fallYesterday.from && nov1Late < fallYesterday.until, true);
    assert.equal(nov2Start >= fallYesterday.from && nov2Start < fallYesterday.until, false);
    assert.equal(dayLabel(nov1Start, words, "en-US", nov2Noon), "Yesterday");
    assert.equal(dayLabel(oct31Late, words, "en-US", nov2Noon) !== "Yesterday", true);
    assert.equal(listDayLabel(nov1Start, nov2Noon), "Yesterday");
    assert.equal(dateRange("week", nov2Noon).from, new Date(2026, 9, 27, 0, 0, 0, 0).getTime());
  };

  verifyDst();

  // Also execute in a child process pinned to America/New_York so 23h and 25h DST days are always exercised.
  if (process.env.TZ !== "America/New_York") {
    const script = `
      import assert from "node:assert/strict";
      import { dateRange, dayLabel } from ${JSON.stringify(new URL("../dist/history/history-controller.js", import.meta.url).href)};
      import { dateFilterRange, dayLabel as listDayLabel } from ${JSON.stringify(new URL("../dist/list/format.js", import.meta.url).href)};
      const mar8 = new Date(2026, 2, 8, 0, 0, 0, 0).getTime();
      const mar9 = new Date(2026, 2, 9, 0, 0, 0, 0).getTime();
      assert.equal((mar9 - mar8) / 3600000, 23);
      assert.deepEqual(dateRange("yesterday", new Date(2026, 2, 9, 12).getTime()), { from: mar8, until: mar9 });
      assert.deepEqual(dateFilterRange("yesterday", new Date(2026, 2, 9, 12).getTime()), { fromMs: mar8, untilMs: mar9 });
      assert.deepEqual(dateFilterRange("today", new Date(2026, 2, 8, 12).getTime()), { fromMs: mar8, untilMs: mar9 });
      assert.equal(dayLabel(mar8, { today: "Today", yesterday: "Yesterday" }, "en-US", new Date(2026, 2, 9, 12).getTime()), "Yesterday");
      assert.equal(listDayLabel(mar8, new Date(2026, 2, 9, 12).getTime()), "Yesterday");
      const nov1 = new Date(2026, 10, 1, 0, 0, 0, 0).getTime();
      const nov2 = new Date(2026, 10, 2, 0, 0, 0, 0).getTime();
      assert.equal((nov2 - nov1) / 3600000, 25);
      assert.deepEqual(dateRange("yesterday", new Date(2026, 10, 2, 12).getTime()), { from: nov1, until: nov2 });
      assert.deepEqual(dateFilterRange("yesterday", new Date(2026, 10, 2, 12).getTime()), { fromMs: nov1, untilMs: nov2 });
      assert.deepEqual(dateFilterRange("today", new Date(2026, 10, 1, 12).getTime()), { fromMs: nov1, untilMs: nov2 });
      assert.equal(dayLabel(nov1, { today: "Today", yesterday: "Yesterday" }, "en-US", new Date(2026, 10, 2, 12).getTime()), "Yesterday");
      assert.equal(listDayLabel(nov1, new Date(2026, 10, 2, 12).getTime()), "Yesterday");
    `;
    execFileSync(process.execPath, ["--input-type=module", "-e", script], {
      env: { ...process.env, TZ: "America/New_York" },
      stdio: "pipe",
    });
  }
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
  const rows = [{ delivered_at_ms: noon }, { delivered_at_ms: noon - 1 }, { delivered_at_ms: new Date(2026, 4, 9, 12).getTime() }];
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
