import assert from "node:assert/strict";
import test from "node:test";
import { renderLanes } from "../ci/sync.mjs";
import { isGateHomePruneJob } from "./hosted-workflow-policy.mjs";

test("the cache cleanup job that @rightkit/ci renders may delete caches; a job of that name with anything else may not", () => {
  const manifest = {
    schemaVersion: 1, compile: "github-actions-only", lanes: ["ci"], matrix: { os: ["macos-15", "windows-2025"], node: ["24"] },
    packageManager: "pnpm@12.29.0", templateVersion: "1.0.0", profile: "rust-hybrid", gate: { path: "tools/gate" },
  };
  const { content } = renderLanes(manifest, process.cwd()).find((lane) => lane.content.includes("\n  gate-home-prune:\n"));
  const start = content.indexOf("\n  gate-home-prune:\n");
  const next = /\n  [A-Za-z0-9_-]+:\n/.exec(content.slice(start + 5));
  const job = content.slice(start, next ? start + 5 + next.index : undefined);
  assert.equal(isGateHomePruneJob(job), true);
  assert.equal(isGateHomePruneJob(job.replace("actions: write", "actions: write\n      contents: write")), false);
  assert.equal(isGateHomePruneJob(job.replace(" && inputs.expected_sha == github.sha", "")), false);
  assert.equal(isGateHomePruneJob(`${job}\n      - uses: someone/action@v1\n`), false);
});
