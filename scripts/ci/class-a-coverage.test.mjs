import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { classACoverageProblems, frozenList } from "./class-a-coverage.mjs";

const SCANS = `export const CLASS_A_SCAN_PREFIXES = Object.freeze([
  "rustfmt", "cargo-deny",
]);
export const CLASS_B_SCAN_PREFIXES = Object.freeze(["clippy", "check"]);
export const TEST_SCAN_CLASS = Object.freeze({ "test:rust": "B" });`;
const entry = (over = {}) => ({ source: "s", classA: ["rustfmt"], residual: "r", ...over });
const full = () => ({ checks: { clippy: entry(), check: entry(), "test:rust": entry() } });
const run = (coverage, ruleIds = ["build-script-scope"]) => classACoverageProblems({ scansText: SCANS, coverage, ruleIds });

test("lists are read from the scans source", () => {
  assert.deepEqual(frozenList(SCANS, "CLASS_A_SCAN_PREFIXES"), ["rustfmt", "cargo-deny"]);
  assert.deepEqual(frozenList(SCANS, "TEST_SCAN_CLASS"), ["test:rust"]);
});

test("a complete map passes; a later check with no entry fails", () => {
  assert.deepEqual(run(full()), []);
  const c = full(); delete c.checks.check;
  assert.match(run(c)[0].problem, /check runs after Class A .* no entry/);
});

test("classA ids must exist; residual is required; the map lists only real checks", () => {
  const c = full(); c.checks.clippy = entry({ classA: ["no-such-rule"] });
  assert.match(run(c)[0].problem, /no-such-rule/);
  const r = full(); r.checks.clippy = entry({ residual: "" });
  assert.match(run(r)[0].problem, /residual/);
  const x = full(); x.checks.gone = entry();
  assert.match(run(x)[0].problem, /neither a Class B scan/);
  const ok = full(); ok.checks.clippy = entry({ classA: ["build-script-scope"] });
  assert.deepEqual(run(ok), []);
});

test("an expensive check needs the probe to run before it", () => {
  const c = full(); c.checks["proof:leaf-only"] = entry();
  assert.match(run(c)[0].problem, /no cheap probe/);
  c.checks["proof:leaf-only"] = entry({ beforeExpensiveRun: "build twice, empty commit between" });
  assert.deepEqual(run(c), []);
});

test("the committed map covers this checkout's later checks", () => {
  const root = new URL("../../", import.meta.url);
  const scansText = fs.readFileSync(new URL("packages/release/deterministic-scans.mjs", root), "utf8");
  const coverage = JSON.parse(fs.readFileSync(new URL("ci/class-a-coverage.json", root), "utf8"));
  const problems = classACoverageProblems({ scansText, coverage, ruleIds: ["build-script-scope", "consumer-locks", "tmpdir-realpath", "release-switch-reads", "eol-pinned", "version-pins", "published-contents-frozen", "published-manifest-frozen", "consumer-recipe", "npm-surface"] });
  assert.deepEqual(problems, []);
});
