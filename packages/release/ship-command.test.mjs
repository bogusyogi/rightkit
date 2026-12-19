import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { HOST_ROWS } from "./admission-host.mjs";
import { runShip, uploadReceiptPath, uploadReceiptValid, writeUploadReceipt } from "./ship-command.mjs";

const COMMIT = "c".repeat(40);
const SHA = (c) => c.repeat(64);
const row = (id) => HOST_ROWS.find((r) => r.id === id);

test("host-gate reports missing gate, too-old gate for split target, and passes on 0.6.7+", () => {
  const splitConfig = { targets: { mac: { macPackage: {} } } };
  const missing = row("host-gate").run({ env: {}, hostPlatform: "darwin", platform: "mac", config: splitConfig, exists: () => false, locateManagedGate: () => ({ problem: "gate missing" }) });
  assert.deepEqual(missing, ["gate missing"]);
  const old = row("host-gate").run({
    env: {}, hostPlatform: "darwin", platform: "mac", config: splitConfig, exists: () => true, fs: { readFileSync: () => Buffer.from("g") },
    locateManagedGate: () => ({ gate: "/gate" }), verifyManagedGate: () => ({ version: "0.6.5", commit: COMMIT, sha256: SHA("a") }),
  });
  assert.match(old[0], /requires gate 0\.6\.7 or later/);
  const ok = row("host-gate").run({
    env: {}, hostPlatform: "darwin", platform: "mac", config: splitConfig, exists: () => true, fs: { readFileSync: () => Buffer.from("g") },
    locateManagedGate: () => ({ gate: "/gate" }), verifyManagedGate: () => ({ version: "0.6.7", commit: COMMIT, sha256: SHA("a") }),
  });
  assert.equal(ok, undefined);
});

test("host-r2 checks credential presence without exposing secret values", () => {
  assert.ok(row("host-r2").run({ config: { distribution: { provider: "github-releases" } }, env: {} }).na);
  const missing = row("host-r2").run({
    config: { distribution: { provider: "r2-rightapps" } }, env: {}, mode: "doctor",
    credentialStore: { read: () => { throw new Error("Cloudflare API token is not in the protected credential store"); } },
  });
  assert.match(missing[0], /not in the protected credential store/);
  const present = row("host-r2").run({
    config: { distribution: { provider: "r2-rightapps" } }, env: {}, mode: "doctor",
    credentialStore: { read: () => "super-secret-never-printed" },
  });
  assert.equal(present, undefined);
  const buildApp = row("host-r2").run({
    config: { distribution: { provider: "r2-rightapps" } }, env: { RK_ADMISSION_STAGE: "build" }, mode: "build",
    credentialStore: { read: () => { throw new Error("must not be read at build-app"); } },
  });
  assert.match(buildApp.notRun, /checked by doctor and upload/);
});

test("host-dell probes SSH reachability in doctor mode on macOS with targets.win", () => {
  assert.ok(row("host-dell").run({ hostPlatform: "win32", config: { targets: { win: {} } }, env: {}, mode: "doctor" }).na);
  const down = row("host-dell").run({
    hostPlatform: "darwin", config: { targets: { win: {} } }, env: {}, mode: "doctor",
    spawn: () => ({ status: 255, stderr: "connection timed out" }),
  });
  assert.match(down.notRun, /Dell host dell is unreachable/);
  const up = row("host-dell").run({
    hostPlatform: "darwin", config: { targets: { win: {} } }, env: {}, mode: "doctor",
    spawn: () => ({ status: 0, stdout: "ok\n" }),
  });
  assert.equal(up, undefined);
});

test("runShip runs doctor first, skips steps whose current-commit receipts already pass, and writes upload receipt", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-ship-"));
  try {
    const configPath = path.join(dir, "right-release.config.json");
    fs.writeFileSync(configPath, "{}");
    const releaseId = `demo-1.0.0-${COMMIT.slice(0, 8)}`;
    const sealedDir = path.join(dir, ".right-release", "sealed", releaseId, "mac");
    fs.mkdirSync(sealedDir, { recursive: true });
    const manifest = { releaseId, commit: COMMIT, files: [{ name: "Demo.dmg", sha256: SHA("a") }], gateAdmission: { binding: "producer" } };
    fs.writeFileSync(path.join(sealedDir, "release-manifest.json"), JSON.stringify(manifest));

    // First run: doctor fails -> nothing else runs
    const calledFail = [];
    await assert.rejects(() => runShip({
      platform: "mac", tier: "patch", configPath,
      deps: {
        repoRoot: dir, commit: COMMIT, config: { app: "demo", version: "1.0.0" }, log: () => {},
        run: (_cmd, args) => { calledFail.push(args[1]); return { status: 1 }; },
        readGateStored: () => ({ ok: false }),
      },
    }), /ship stopped at doctor/);
    assert.deepEqual(calledFail, ["doctor"]);

    // Second run: build and package already passed; qa and upload run
    const called = [];
    const storedOk = { ok: true, early: false, problems: [], steps: [{ workspace: "app", step: "build-app", kind: "app", folder: dir, files: { "app/unsigned-app.json": SHA("1"), "app/Demo.app/Contents/MacOS/demo": SHA("2") } }] };
    const r1 = await runShip({
      platform: "mac", tier: "patch", configPath,
      deps: {
        repoRoot: dir, commit: COMMIT, config: { app: "demo", version: "1.0.0" }, log: () => {},
        readGateStored: () => storedOk,
        verifySealedRelease: () => ({ manifest, sealedDir }),
        gateAdmissionRefusal: () => null,
        readQaReceipt: () => null,
        run: (_cmd, args) => { called.push(args[1]); return { status: 0 }; },
      },
    });
    assert.deepEqual(r1.steps.map((s) => [s.step, s.status]), [
      ["doctor", "passed"],
      ["build", "skipped"],
      ["package", "skipped"],
      ["qa", "passed"],
      ["upload", "passed"],
    ]);
    assert.deepEqual(called, ["doctor", "qa", "upload"]);
    const uploadFile = uploadReceiptPath({ repoRoot: dir, releaseId, platform: "mac" });
    assert.equal(uploadReceiptValid(JSON.parse(fs.readFileSync(uploadFile, "utf8")), { commit: COMMIT, platform: "mac", tier: "patch", files: manifest.files }), true);

    // Third run: resume with all receipts valid -> only doctor runs
    const calledAgain = [];
    const r2 = await runShip({
      platform: "mac", tier: "patch", configPath,
      deps: {
        repoRoot: dir, commit: COMMIT, config: { app: "demo", version: "1.0.0" }, log: () => {},
        readGateStored: () => storedOk,
        verifySealedRelease: () => ({ manifest, sealedDir }),
        gateAdmissionRefusal: () => null,
        readQaReceipt: () => ({ commit: COMMIT, status: "passed" }),
        resolveQaReceiptKey: () => "k",
        verifyQaReceipt: () => ({ ok: true }),
        run: (_cmd, args) => { calledAgain.push(args[1]); return { status: 0 }; },
      },
    });
    assert.deepEqual(r2.steps.map((s) => [s.step, s.status]), [
      ["doctor", "passed"],
      ["build", "skipped"],
      ["package", "skipped"],
      ["qa", "skipped"],
      ["upload", "skipped"],
    ]);
    assert.deepEqual(calledAgain, ["doctor"]);

    // Tier mismatch invalidates upload receipt
    writeUploadReceipt(uploadFile, { schema: "rightkit.upload-receipt/1", commit: COMMIT, platform: "mac", tier: "update", status: "passed", files: manifest.files });
    assert.equal(uploadReceiptValid(JSON.parse(fs.readFileSync(uploadFile, "utf8")), { commit: COMMIT, platform: "mac", tier: "patch", files: manifest.files }), false);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("runShip builds through the gate, naming every workspace of the commit", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-ship-build-"));
  try {
    const configPath = path.join(dir, "right-release.config.json");
    fs.writeFileSync(configPath, "{}");
    const releaseId = `demo-1.0.0-${COMMIT.slice(0, 8)}`;
    const sealedDir = path.join(dir, ".right-release", "sealed", releaseId, "mac");
    fs.mkdirSync(sealedDir, { recursive: true });
    const manifest = { releaseId, commit: COMMIT, files: [{ name: "Demo.dmg", sha256: SHA("a") }], gateAdmission: { binding: "producer" } };
    fs.writeFileSync(path.join(sealedDir, "release-manifest.json"), JSON.stringify(manifest));
    const calls = [];
    const result = await runShip({
      platform: "mac", tier: "patch", configPath, noUpload: true,
      deps: {
        repoRoot: dir, commit: COMMIT, config: { app: "demo", version: "1.0.0" }, log: () => {},
        readGateStored: ({ to }) => (to === "preflight" ? { ok: true, early: false, problems: [], workspaces: ["app", "qa"] } : { ok: false, early: false, problems: ["nothing stored"], workspaces: [] }),
        verifySealedRelease: () => ({ manifest, sealedDir }),
        gateAdmissionRefusal: () => null,
        locateManagedGate: () => ({ gate: "/gate" }),
        readQaReceipt: () => null,
        run: (cmd, args) => { calls.push([cmd, ...args]); return { status: 0 }; },
      },
    });
    assert.deepEqual(result.steps.map((s) => [s.step, s.status]), [
      ["doctor", "passed"],
      ["preflight", "passed"],
      ["build", "passed"],
      ["package", "skipped"],
      ["qa", "passed"],
      ["upload", "skipped"],
    ]);
    const build = calls.find((call) => call[0] === "/gate" && call[1] === "build");
    assert.deepEqual(build.slice(-4), ["--workspace", "app", "--workspace", "qa"]);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
