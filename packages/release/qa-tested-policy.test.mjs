import assert from "node:assert/strict";
import { createHmac } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { canonicalJson } from "./ownership-approval.mjs";
import { launchedExecutablesFromEvidence } from "./release-qa-installed.mjs";
import { HOST_RUNNER_APPROVALS_FILE, loadAdmissionPolicy } from "./release-qa-policy.mjs";
import { testedAppProblem } from "./release-qa-receipt.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const sha = (c) => c.repeat(64);
const ARTIFACTS = [{ name: "Demo.dmg", sha256: sha("a") }];

test("testedAppProblem checks raw array entries so duplicate basenames cannot mask a mismatched hash", () => {
  const base = {
    artifact: "Demo.dmg",
    artifactSha256: sha("a"),
    sealed: [{ name: "demo", sha256: sha("1") }],
    installed: [{ name: "demo", sha256: sha("1") }],
    after: [{ name: "demo", sha256: sha("1") }],
    launched: [{ name: "demo", sha256: sha("1") }],
  };
  assert.equal(testedAppProblem(base, ARTIFACTS), null);
  for (const field of ["installed", "after", "launched"]) {
    const poisoned = {
      ...base,
      [field]: [{ name: "demo", sha256: sha("9") }, { name: "demo", sha256: sha("1") }],
    };
    const problem = testedAppProblem(poisoned, ARTIFACTS);
    assert.match(problem, /is not the sealed build/, `${field} must fail when an earlier duplicate entry mismatches`);
  }
});

test("testedAppProblem requires installed and after to cover every executable in sealed while launched stays a non-empty subset", () => {
  const two = {
    artifact: "Demo.dmg",
    artifactSha256: sha("a"),
    sealed: [{ name: "demo", sha256: sha("1") }, { name: "helper", sha256: sha("2") }],
    installed: [{ name: "demo", sha256: sha("1") }, { name: "helper", sha256: sha("2") }],
    after: [{ name: "demo", sha256: sha("1") }, { name: "helper", sha256: sha("2") }],
    launched: [{ name: "demo", sha256: sha("1") }],
  };
  assert.equal(testedAppProblem(two, ARTIFACTS), null, "launched may be a non-empty subset of sealed");
  assert.match(testedAppProblem({ ...two, installed: [{ name: "demo", sha256: sha("1") }] }, ARTIFACTS), /helper.*missing/);
  assert.match(testedAppProblem({ ...two, after: [{ name: "demo", sha256: sha("1") }] }, ARTIFACTS), /helper.*missing/);
  assert.match(testedAppProblem({ ...two, launched: [] }, ARTIFACTS), /no executable launched/);
  assert.match(testedAppProblem({ ...two, launched: [{ name: "other", sha256: sha("1") }] }, ARTIFACTS), /other.*not an executable/);
});

test("loadAdmissionPolicy loads host approvals when dir is a symlink to the running package (pnpm layout)", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-policy-sym-"));
  const home = path.join(tmp, "home");
  const support = path.join(home, "Library", "Application Support", "RightKit");
  fs.mkdirSync(support, { recursive: true });
  const link = path.join(tmp, "pkg-link");
  fs.symlinkSync(here, link, "dir");
  const key = "test-host-key";
  const body = { sha256: sha("b"), version: "0.10.26", platform: "mac", set_by: "adrian", since: "2026-12-19" };
  const mac = createHmac("sha256", key).update(`rightkit-qa-runner-approval/1\n${canonicalJson(body)}`).digest("hex");
  const approvalsFile = path.join(support, HOST_RUNNER_APPROVALS_FILE);
  fs.writeFileSync(path.join(support, "qa-receipt-key.token"), key);
  fs.writeFileSync(approvalsFile, `${JSON.stringify({ schema: 1, approvedRunners: [{ ...body, mac }] }, null, 2)}\n`);
  try {
    const loaded = loadAdmissionPolicy({ dir: link, baseline: false, env: { ...process.env, HOME: home, APPDATA: support } });
    assert.equal(loaded.hostApprovals, 1, "symlinked dir must resolve to here via realpathSync");
    assert.ok(loaded.policy.approvedRunners.some((runner) => runner.sha256 === sha("b") && runner.source === "host"));
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("launchedExecutablesFromEvidence extracts ui bundle executables and engine fallback without deduplicating", () => {
  assert.deepEqual(
    launchedExecutablesFromEvidence({
      identity: { ui: { path: "/mnt/Demo.app", executables: [{ path: "/mnt/Demo.app/Contents/MacOS/demo", sha256: sha("9") }, { path: "/mnt/Demo.app/Contents/MacOS/demo", sha256: sha("1") }] } },
    }),
    [{ name: "demo", sha256: sha("9") }, { name: "demo", sha256: sha("1") }],
  );
  assert.deepEqual(
    launchedExecutablesFromEvidence({ identity: { ui: null, engine: { path: "C:\\tmp\\app\\demo.exe", sha256: sha("2") } } }),
    [{ name: "demo.exe", sha256: sha("2") }],
  );
  assert.deepEqual(launchedExecutablesFromEvidence({}), []);
});
