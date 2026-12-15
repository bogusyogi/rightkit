// A release-candidate dispatch checks out only the source revision; the check job's merge-base rules (G30) need the
// default branch as a remote ref (orthic#36, Legion run 48414260076: "Not a valid object name origin/main").
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { checkJob, validateManifest } from "./manifest.mjs";
import { renderLanes } from "./sync.mjs";

const FETCH = "      - name: Fetch the default branch for the gate's merge-base rules";

const manifest = (defaultBranch) => ({
  schemaVersion: 1,
  compile: "github-actions-only",
  profile: "rust-hybrid",
  lanes: ["ci", "release-candidate"],
  matrix: { os: ["macos-15", "windows-2025"], node: ["26.15.0"] },
  packageManager: "pnpm@12.29.0",
  templateVersion: "1.0.0",
  gate: { path: "tools/gate" },
  candidate: {
    os: ["macos-15", "windows-2025"],
    buildScript: "build",
    checkScript: "check",
    artifactRoot: "target/release",
    admissionScript: "admission",
    stageSummaryScript: "stage-summary",
  },
  ...(defaultBranch ? { defaultBranch } : {}),
});

function checkSection(content) {
  const start = content.indexOf("\n  check:\n");
  assert.ok(start >= 0, "rendered workflow has a check job");
  const rest = content.slice(start + 1);
  const next = rest.slice(1).search(/\n  [a-z][a-z0-9-]*:\n/);
  return next < 0 ? rest : rest.slice(0, next + 1);
}

test("the release-candidate check job fetches the default branch before the gate", () => {
  for (const branch of [undefined, "trunk"]) {
    const m = manifest(branch);
    assert.deepEqual(validateManifest(m).errors, []);
    const dir = mkdtempSync(path.join(os.tmpdir(), "rk-ci-rc-fetch-"));
    try {
      writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "fixture", devDependencies: { "@rightkit/release": "0.6.52" } }));
      const rendered = Object.fromEntries(renderLanes(m, dir).map((file) => [file.lane, file.content]));
      const check = checkSection(rendered["release-candidate"]);
      const fetchAt = check.indexOf(FETCH);
      assert.ok(fetchAt >= 0, "release-candidate check has the fetch step");
      assert.ok(check.includes("        if: github.event_name == 'workflow_dispatch'"));
      assert.ok(check.includes(`refs/remotes/origin/${branch ?? "main"}"`), "fetches into the manifest's default branch ref");
      assert.ok(fetchAt < check.indexOf("--to preflight --commit HEAD"), "fetch runs before the gate");
      assert.ok(!check.includes("Name the pull request base"), "the pull_request steps stay in the ci lane");
      assert.ok(!check.includes("Attach the pull request checkout"));
      assert.ok(checkSection(rendered.ci).includes(FETCH), "the ci lane keeps the fetch step");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }
});

test("lanes that are never dispatched without the default branch do not gain the step", () => {
  for (const lane of ["qualification", "package-smoke", "swift-check", "publish-npm"]) {
    assert.ok(!checkJob(manifest(), lane).includes(FETCH), lane);
  }
});
