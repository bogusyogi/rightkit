// Only run as part of the hosted package proof, on its pinned engine checkout.
// TestMain calls os.Exit, so the parent must inspect the child temp directory.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { needsRealHost } from "../../../packages/release/test-support/real-host.mjs";

test("L151 the actual RustRight harness removes its programs on success and build failure", { skip: needsRealHost("builds a real Go harness with go test -c") }, (t) => {
  const { RUNNER_TEMP: temp, RUSTRIGHT: revision, GITHUB_WORKSPACE: root } = process.env;
  assert.match(revision, /^[a-f0-9]{40}$/);
  const cwd = path.join(root, "rustright/qualification-gate/src/e2e");
  assert.equal(execFileSync("git", ["rev-parse", "HEAD"], { cwd, encoding: "utf8" }).trim(), revision);
  const dir = fs.mkdtempSync(path.join(temp, "harness-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const bin = path.join(dir, "test-harness");
  execFileSync("go", ["test", "-c", "-trimpath", "-o", bin, "."], { cwd, stdio: "inherit" });
  const env = { ...process.env, TMPDIR: dir, TMP: dir, TEMP: dir };
  delete env.GATE_E2E_BINS;
  const run = (where, status, expected) => {
    const r = spawnSync(bin, ["-test.v", "-test.run=^TestPreflightCommitRangeIdentity$"], { cwd: where, env, encoding: "utf8" });
    assert.ifError(r.error);
    const log = r.stdout + r.stderr;
    assert.equal(r.status, status, log);
    assert.match(log, expected);
    assert.deepEqual(fs.readdirSync(dir).filter(name => name.startsWith("gate-e2e-bins-")), [], log);
  };
  run(cwd, 0, /--- PASS: TestPreflightCommitRangeIdentity/);
  // Outside the module the same harness fails when building its first program.
  run(dir, 2, /build .*gate-e2e-bins-.*gate failed/);
});
