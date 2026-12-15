// The tracker page is generated. Hold it to the ledger and to measured results: every failure appears once,
// a page that is out of step fails, and no pass is shown that nobody measured.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import { linuxJourneys, rightkitCases, root } from "./gate-regressions.mjs";
import { build, readLedger } from "./gate-tracker.mjs";

const read = file => readFileSync(resolve(root, "docs/gate-acceptance", file), "utf8");
const ledger = read("README.md");
const data = JSON.parse(read("tracker-data.json"));
const state = (html, id) => html.match(new RegExp('<article id="' + id + '" class="card s-(\\w+)"'))?.[1];

test("the committed tracker page is exactly what the ledger and its data produce", () => {
  assert.equal(read("tracker.html"), build(ledger, data), "stale page: run node scripts/ci/gate-tracker.mjs");
});

test("every numbered failure and every annex record has exactly one card on the tracker", () => {
  const ids = [...read("tracker.html").matchAll(/<article id="([^"]+)"/g)].map(m => m[1]);
  assert.equal(new Set(ids).size, ids.length, "a failure appears twice");
  for (let n = 0; n <= 214; n++) assert.ok(ids.includes("L" + n), "missing L" + n);
  assert.equal(data.annex.length, 77);
  for (const { id } of data.annex) assert.ok(ids.includes(id), "missing " + id);
  assert.equal(ids.length, 215 + 77);
});

test("the tracker shows a pass only where one was measured and names a failure that has no test", () => {
  const bare = { ssot: {}, rows: {}, results: [], annex: [{ id: "X1", section: "s", text: "an unclassified record" }] };
  const empty = build(ledger, bare);
  assert.ok(!empty.includes('class="cell pass"'), "a pass without a result");
  assert.equal(state(empty, "X1"), "none", "an unclassified record must read as a failure without a test");
  const row = readLedger(ledger).find(r => r.level !== "Excluded" && r.tests.some(t => t.kind === "engine"));
  const test = row.tests.find(t => t.kind === "engine");
  const one = host => ({ host, where: "control", tests: { [test.key]: host === "windows" ? "fail" : "pass" } });
  assert.equal(state(build(ledger, { ...bare, results: [one("linux")] }), row.id) === "pass", false, "one host is not every host");
  assert.equal(state(build(ledger, { ...bare, results: [one("linux"), one("windows")] }), row.id), "fail");
  const outside = readLedger(ledger).find(r => r.level === "Excluded");
  assert.equal(state(empty, outside.id), "na");
  assert.equal(state(build(ledger, { ...bare, rows: { [outside.id]: { kind: "program" } } }), outside.id), "none",
    "a set-aside row found to be a program fault must read as a failure without a test");
});

test("a failure that still happens reads as failing even when every test it has passes", () => {
  const row = readLedger(ledger).find(r => r.level !== "Excluded" && r.tests.length === 1 && r.tests[0].kind === "rightkit");
  const passes = { host: "linux", where: "control", tests: { [row.tests[0].key]: "pass" } };
  const bare = { ssot: {}, rows: { [row.id]: { remaining: "" } }, results: [passes], annex: [] };
  assert.equal(state(build(ledger, bare), row.id), "pass");
  assert.equal(state(build(ledger, { ...bare, rows: { [row.id]: { remaining: "", finding: "It still happens." } } }), row.id), "fail");
  // A set-aside row does not hide a failure that still happens (the first tracker hid it, 15 December 2026).
  const outside = readLedger(ledger).find(r => r.level === "Excluded");
  assert.equal(state(build(ledger, { ...bare, rows: { [outside.id]: { finding: "It still happens." } } }), outside.id), "fail");
});

test("every test the data names exists, and a RightKit end-to-end test it names is one the candidate job runs", () => {
  const runs = new Set([...rightkitCases(), ...linuxJourneys()]);
  const named = [...Object.entries(data.rows).flatMap(([id, row]) => (row.tests ?? []).map(t => [id, t])),
    ...data.annex.flatMap(a => (a.tests ?? []).map(t => [a.id, t]))];
  assert.ok(named.length, "the data names no test");
  for (const [id, t] of named) {
    if (t.repo === "rustright") {
      // The engine is another repository. Its tests are held to the pinned commit by the ledger test's offline check.
      assert.match(t.file, /^(qualification-gate\/src|testkit)\/(?:[\w-]+\/)*[\w-]+_test\.go$/, id);
      assert.match(t.test, /^Test\w+$/, id);
      continue;
    }
    assert.equal(t.repo, "rightkit", id);
    const lines = readFileSync(resolve(root, t.file), "utf8").split(/\r?\n/);
    const found = t.test === "nativeJourney" ? lines.some(line => /^export async function nativeJourney\(/.test(line))
      : t.file.endsWith(".rs") ? lines.some(line => new RegExp("\\bfn " + t.test + "\\(").test(line))
      : lines.some(line => /^\s*(?:test|it)\(["'`]/.test(line) && line.trim().replace(/^(?:test|it)\(["'`]/, "").startsWith(t.test));
    assert.ok(found, id + " names a test that does not exist: " + t.test);
    if (/\/hosted\/gate-ssot-[\w-]+-e2e\.test\.mjs$/.test(t.file)) assert.ok(runs.has(t.file + ":" + t.test), id + " names a test no job runs: " + t.test);
  }
});
