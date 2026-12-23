import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import {
  REQUIRED_KNIP_CATEGORIES, jscpdRegressions, jscpdTotals, knipRegressions, knipTotals, parseJsonFromStdout,
  runDeadcode, validateJscpdBaseline, validateKnipBaseline,
} from "../lib/deadcode.mjs";

const zero = () => Object.fromEntries(REQUIRED_KNIP_CATEGORIES.map((kind) => [kind, 0]));

function fixture(knip = zero(), jscpd = { clones: 0, percentage: 0 }) {
  const root = mkdtempSync(path.join(os.tmpdir(), "rightkit-lint-deadcode-"));
  writeFileSync(path.join(root, "baseline.json"), JSON.stringify({ knip, jscpd }));
  return root;
}

const tools = (knipReport, total) => (args) => {
  if (args[1] === "knip") return { stdout: `notice\n${JSON.stringify(knipReport)}` };
  writeFileSync(path.join(args[args.indexOf("--output") + 1], "jscpd-report.json"), JSON.stringify({ statistics: { total } }));
  return { stdout: "" };
};

test("baselines need every category as a non-negative number", () => {
  assert.throws(() => validateKnipBaseline({ ...zero(), files: undefined }), /baseline\.knip\.files/);
  assert.throws(() => validateKnipBaseline({ ...zero(), extra: -1 }), /baseline\.knip\.extra/);
  assert.throws(() => validateJscpdBaseline({ clones: 0 }), /percentage/);
});

test("totals and regressions", () => {
  const totals = knipTotals({ issues: [{ file: "a", exports: [1, 2], types: {} }, { exports: [3] }], files: ["x"] });
  assert.deepEqual(totals, { exports: 3, types: 0, files: 1 });
  assert.deepEqual(knipRegressions(totals, { exports: 3 }), [{ kind: "files", actual: 1, allowed: 0 }]);
  assert.throws(() => jscpdTotals({}), /statistics/);
  assert.deepEqual(jscpdRegressions({ clones: 1, percentage: 1.005 }, { clones: 1, percentage: 1 }), []);
  assert.equal(jscpdRegressions({ clones: 2, percentage: 2 }, { clones: 1, percentage: 1 }).length, 2);
  assert.deepEqual(parseJsonFromStdout('log\n{"a":1}'), { a: 1 });
  assert.throws(() => parseJsonFromStdout(""), /empty stdout/);
});

test("check passes within the baseline and fails above it", () => {
  const root = fixture();
  const options = { root, baseline: "baseline.json", paths: [] };
  assert.equal(runDeadcode("check", options, { run: tools({ issues: [] }, { clones: 0, percentage: 0 }) }).code, 0);
  const failed = runDeadcode("check", options, { run: tools({ issues: [{ exports: [1] }] }, { clones: 1, percentage: 3 }) });
  assert.equal(failed.code, 1);
  assert.match(failed.err.join("\n"), /knip "exports" regressed: 1 > baseline 0/);
});

test("a missing baseline, unreadable tool output and unknown commands are refused", () => {
  const root = fixture();
  assert.throws(() => runDeadcode("check", { root, paths: [] }), /invalid baseline/);
  assert.throws(() => runDeadcode("check", { root, baseline: "baseline.json", paths: [] }, { run: () => ({ stdout: "" }) }), /could not parse knip/);
  assert.throws(() => runDeadcode("update", { root, paths: [] }), /usage/);
});
