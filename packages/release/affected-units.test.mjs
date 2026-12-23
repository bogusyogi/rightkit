// What is left after the old gate's affected-unit selection was removed (affected-units.mjs, app-closure.mjs, 98ae420ec): the
// publisher's Clippy batching and the planner's opt-in dependency-freshness row.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { batchClippyInvocations } from "./local-publish.mjs";
import { planScans } from "./deterministic-scans.mjs";

test("batchClippyInvocations: compatible crates share one invocation; crate-specific features stay solo", () => {
  const invocations = batchClippyInvocations(["a", "b", "c", "d"], {
    featureSetsOf: (u) => (u === "c" ? [["--features", "x"]] : u === "d" ? [["--all-features"]] : [[]]),
    assetGatedOf: (u) => u === "d",
    crossTargetsOf: () => [],
  });
  assert.equal(invocations.length, 3);
  assert.deepEqual(invocations[0].crates, ["a", "b"]);
  assert.deepEqual(invocations[0].args.slice(0, 5), ["clippy", "-p", "a", "-p", "b"]);
  assert.deepEqual(invocations[1].crates, ["c"]);
  assert.deepEqual(invocations[2].crates, ["d"]);
});

test("planScans: dependency-freshness is off the blocking path unless advice is asked for", (t) => {
  const scratch = ((root) => (fs.existsSync(root) ? root : os.tmpdir()))(process.platform === "win32" ? "D:\\scratch" : "/Volumes/D/scratch");
  const root = fs.mkdtempSync(path.join(scratch, "rk-freshness-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.mkdirSync(path.join(root, ".rightkit"), { recursive: true });
  fs.writeFileSync(path.join(root, ".rightkit", "update.json"), "{}\n");
  const base = { changed: [], contentRoot: root, rustUnits: [], npmUnits: [] };
  assert.equal(planScans(base).scans.some((s) => s.id === "dependency-freshness"), false);
  assert.equal(planScans({ ...base, freshnessAdvice: true }).scans.some((s) => s.id === "dependency-freshness"), true);
});
