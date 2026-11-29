// Adrian, 30 Nov 2026: "before any compile or runs, i want the time it is expected to take, the minute it exceeds that, i need to know how and why".
// The gate names a silent stretch in its own log, on the line that ends it.
import assert from "node:assert/strict";
import test from "node:test";
import { QUIET_NOTICE_MS, withQuietNotice } from "./bin/rightkit-gate.mjs";

test("a line printed after ten seconds of silence is preceded by how long the gate printed nothing", () => {
  const lines = []; let t = 1000; const clock = { last: 0 };
  const out = withQuietNotice((m) => lines.push(m), { now: () => t, clock });
  out("first"); t += QUIET_NOTICE_MS - 1; out("just under the limit"); t += 57_000; out("after the web build"); t += 100; out("next");
  assert.deepEqual(lines, ["first", "just under the limit", "rightkit-gate: 57 s passed since the gate's own last line", "after the web build", "next"]);
});

test("the first line of a run carries no notice, and out and err share one clock", () => {
  const lines = []; let t = 5_000_000; const clock = { last: 0 };
  const out = withQuietNotice((m) => lines.push(`out ${m}`), { now: () => t, clock }); const err = withQuietNotice((m) => lines.push(`err ${m}`), { now: () => t, clock });
  out("start"); t += 30_000; err("a warning"); t += 2000; out("goes on");
  assert.deepEqual(lines, ["out start", "err rightkit-gate: 30 s passed since the gate's own last line", "err a warning", "out goes on"]);
});
