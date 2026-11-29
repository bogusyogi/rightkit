import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { guardCommand } from "./app-check.mjs";
import { guardVerdict, packageCodeIdentity } from "./guard-verdict.mjs";

const TREE = "a".repeat(40);
const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), "rk-guard-"));
const split = (commonDir, over = {}) => ({ repo: "D:/app", commit: "c".repeat(40), snapshot: "D:/snap/app", tree: TREE, commonDir, ...over });
const green = { exitCode: 0, lines: [], errLines: [] };
const red = { exitCode: 1, lines: ["FAIL some-rule (gap): a finding"], errLines: [] };

test("a command in the gate's snapshot reads the snapshot in place, and its pass is kept for the commit's tree and tier", () => {
  const commonDir = tmp(); const calls = [];
  const run = (a) => { calls.push(a); return green; };
  assert.equal(guardCommand({ args: ["web-build", "--config", "x"], source: split(commonDir), run }), null);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].snapshot, "D:/snap/app", "no export of the commit: the rules read the snapshot");
  assert.equal(calls[0].commit, "c".repeat(40)); assert.equal(calls[0].mode, "commit"); assert.equal(calls[0].tier, "compile");
  // The second command of the run, and a command of a later run of the same commit: the kept pass, no rule run.
  assert.equal(guardCommand({ args: ["stage-sidecar", "--config", "x"], source: split(commonDir), run }), null);
  assert.equal(guardCommand({ args: ["build", "--config", "x"], source: split(commonDir), run }), null);
  assert.equal(calls.length, 1, "the rules ran once for this tree and tier");
});

test("another commit tree, another tier or other rule code runs the rules again", () => {
  const commonDir = tmp(); let n = 0; const run = () => { n++; return green; };
  guardCommand({ args: ["web-build"], source: split(commonDir), run });
  guardCommand({ args: ["web-build"], source: split(commonDir, { tree: "b".repeat(40) }), run });
  assert.equal(n, 2, "a different tree");
  guardCommand({ args: ["release"], source: split(commonDir), run });
  assert.equal(n, 3, "the release tier is not answered by a compile-tier pass");
  const other = (a) => guardVerdict({ ...a, code: "edited rules" });
  guardCommand({ args: ["web-build"], source: split(commonDir), run, verdict: other });
  assert.equal(n, 4, "a pass kept under other rule code is not this code's pass");
});

test("a failure is never kept: it runs again and refuses again", () => {
  const commonDir = tmp(); let n = 0; const run = () => { n++; return red; };
  const first = guardCommand({ args: ["web-build"], source: split(commonDir), run });
  assert.equal(first.exitCode, 1); assert.match(first.lines.join("\n"), /nothing was started/);
  assert.equal(guardCommand({ args: ["web-build"], source: split(commonDir), run }).exitCode, 1);
  assert.equal(n, 2);
  assert.equal(fs.existsSync(path.join(commonDir, "rightkit-gate-cache", "guard-verdicts")), false, "nothing is written for a failure");
});

test("outside a snapshot nothing is kept and nothing changes: the rules run on every command", () => {
  const commonDir = tmp(); const calls = [];
  const run = (a) => { calls.push(a); return green; };
  // The older shape of `source` (no snapshot named) and a split with no tree: both run the rules, neither reads nor writes a kept pass.
  guardCommand({ args: ["web-build"], source: { repo: "D:/app", commit: "c".repeat(40) }, run });
  guardCommand({ args: ["web-build"], source: { repo: "D:/app", commit: "c".repeat(40) }, run });
  assert.equal(calls.length, 2); assert.equal("snapshot" in calls[0], false);
  guardCommand({ args: ["web-build"], source: split(commonDir, { tree: null }), run });
  guardCommand({ args: ["web-build"], source: split(commonDir, { tree: null }), run });
  assert.equal(calls.length, 4, "no tree id, no key: nothing kept");
  assert.equal(fs.existsSync(path.join(commonDir, "rightkit-gate-cache", "guard-verdicts")), false);
});

test("guardVerdict: the key covers tree, tier, the refusal list, the code, Node and the platform; a damaged file is no pass", () => {
  const commonDir = tmp(); const base = { commonDir, tree: TREE, tier: "compile", refuse: ["b", "a"], code: "x", node: "v1", platform: "win32-x64" };
  const k = guardVerdict(base);
  assert.equal(guardVerdict({ ...base, refuse: ["a", "b"] }).key, k.key, "the order of the refusal list does not matter");
  for (const change of [{ tree: "b".repeat(40) }, { tier: "release" }, { refuse: ["a"] }, { code: "y" }, { node: "v2" }, { platform: "darwin-arm64" }]) assert.notEqual(guardVerdict({ ...base, ...change }).key, k.key, JSON.stringify(change));
  assert.equal(k.passed(), false); k.pass(); assert.equal(k.passed(), true);
  fs.writeFileSync(k.file, "{ not json"); assert.equal(k.passed(), false);
  fs.writeFileSync(k.file, JSON.stringify({ schema: "rightkit.guard-verdict/1", status: "pass", tree: "b".repeat(40), tier: "compile" })); assert.equal(k.passed(), false, "a file that names another tree");
  assert.equal(guardVerdict({ ...base, commonDir: "" }), null); assert.equal(guardVerdict({ ...base, tree: "nope" }), null);
});

test("packageCodeIdentity changes when a file of the package changes", () => {
  const dir = tmp(); fs.writeFileSync(path.join(dir, "a.mjs"), "1"); fs.mkdirSync(path.join(dir, "node_modules")); fs.writeFileSync(path.join(dir, "node_modules", "x.js"), "1");
  const one = packageCodeIdentity(dir);
  const copy = tmp(); fs.writeFileSync(path.join(copy, "a.mjs"), "2");
  assert.notEqual(packageCodeIdentity(copy), one);
  const same = tmp(); fs.writeFileSync(path.join(same, "a.mjs"), "1");
  assert.equal(packageCodeIdentity(same), one, "node_modules is not part of the identity");
});
