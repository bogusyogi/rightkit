import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { HOST_ROWS } from "./admission-host.mjs";
import { runShip, uploadReceiptPath, uploadReceiptValid, writeUploadReceipt } from "./ship-command.mjs";
import { treeDigests, unsignedAppDocument } from "./unsigned-app.mjs";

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
    const git = (...args) => {
      const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false", ...args], { cwd: dir, encoding: "utf8" });
      assert.equal(r.status, 0, r.stderr);
      return r.stdout.trim();
    };
    git("init");
    git("add", "right-release.config.json");
    git("commit", "-m", "fixture");
    const commit = git("rev-parse", "HEAD");
    const releaseId = `demo-1.0.0-${commit.slice(0, 8)}`;
    const sealedDir = path.join(dir, ".right-release", "sealed", releaseId, "mac");
    fs.mkdirSync(sealedDir, { recursive: true });
    const manifestPath = path.join(sealedDir, "release-manifest.json");
    const makeManifest = (provider) => ({
      releaseId, app: "demo", version: "1.0.0", platform: "mac", commit,
      distribution: { provider },
      files: [{ name: "Demo.dmg", sha256: SHA("a") }],
      gateAdmission: { binding: "producer" },
    });
    const r2Manifest = makeManifest("r2-rightapps");
    fs.writeFileSync(manifestPath, JSON.stringify(r2Manifest));

    // Write a real unsignedAppDocument + payload with computed SHA-256 digests
    const storedFolder = path.join(dir, "stored-step");
    const storedAppDir = path.join(storedFolder, "app");
    fs.mkdirSync(path.join(storedAppDir, "Demo.app", "Contents", "MacOS"), { recursive: true });
    fs.writeFileSync(path.join(storedAppDir, "Demo.app", "Contents", "MacOS", "demo"), "fixture-mac-binary");
    const unsignedDoc = unsignedAppDocument({
      app: "demo",
      version: "1.0.0",
      platform: "mac",
      triples: ["universal-apple-darwin"],
      commit,
      payload: [{ role: "app", store: "Demo.app", restoreTo: "Demo.app" }],
    });
    fs.writeFileSync(path.join(storedAppDir, "unsigned-app.json"), `${JSON.stringify(unsignedDoc, null, 2)}\n`);
    const storedFiles = treeDigests(storedAppDir, { prefix: "app/" });
    const storedOk = { ok: true, early: false, problems: [], steps: [{ workspace: "app", step: "build-app", kind: "app", folder: storedFolder, files: storedFiles }] };

    // First run: doctor fails -> nothing else runs
    const calledFail = [];
    await assert.rejects(() => runShip({
      platform: "mac", tier: "patch", configPath,
      deps: {
        repoRoot: dir, commit, config: { app: "demo", version: "1.0.0", distribution: { provider: "r2-rightapps" } }, log: () => {},
        run: (_cmd, args) => { calledFail.push(args[1]); return { status: 1 }; },
        readGateStored: () => ({ ok: false }),
      },
    }), /ship stopped at doctor/);
    assert.deepEqual(calledFail, ["doctor"]);

    // Missing provider fails closed with zero publication writes
    const calledNoProvider = [];
    await assert.rejects(() => runShip({
      platform: "mac", tier: "patch", configPath,
      deps: {
        repoRoot: dir, commit, config: { app: "demo", version: "1.0.0" }, log: () => {},
        run: (_cmd, args) => { calledNoProvider.push(args[1]); return { status: 0 }; },
        readGateStored: () => ({ ok: false }),
      },
    }), /distribution\.provider must be r2-rightapps or github-releases/);
    assert.deepEqual(calledNoProvider, ["doctor"]);

    // R2 provider routes to publish-update (not upload)
    const called = [];
    const r1 = await runShip({
      platform: "mac", tier: "patch", configPath,
      deps: {
        repoRoot: dir, commit, config: { app: "demo", version: "1.0.0", distribution: { provider: "r2-rightapps" } }, log: () => {},
        readGateStored: () => storedOk,
        verifySealedRelease: () => ({ manifest: r2Manifest, manifestPath, sealedDir }),
        gateAdmissionRefusal: () => null,
        run: (_cmd, args) => { called.push(args[1]); return { status: 0 }; },
      },
    });
    assert.deepEqual(r1.steps.map((s) => [s.step, s.status]), [
      ["doctor", "passed"],
      ["build", "skipped"],
      ["package", "skipped"],
      ["upload", "passed"],
    ]);
    assert.deepEqual(called, ["doctor", "publish-update"]);
    const uploadFile = uploadReceiptPath({ repoRoot: dir, releaseId, platform: "mac" });
    assert.equal(uploadReceiptValid(JSON.parse(fs.readFileSync(uploadFile, "utf8")), { commit, platform: "mac", tier: "patch", files: r2Manifest.files }), true);

    // Retry with local upload receipt present still invokes publish-update (local receipt never suppresses remote verification)
    const calledAgain = [];
    await runShip({
      platform: "mac", tier: "patch", configPath,
      deps: {
        repoRoot: dir, commit, config: { app: "demo", version: "1.0.0", distribution: { provider: "r2-rightapps" } }, log: () => {},
        readGateStored: () => storedOk,
        verifySealedRelease: () => ({ manifest: r2Manifest, manifestPath, sealedDir }),
        gateAdmissionRefusal: () => null,
        admitInstalledQa: () => ({ status: "passed", verifiedReceipt: { status: "passed", l18: { sealedPackageSha256: [SHA("a")] } } }),
        run: (_cmd, args) => { calledAgain.push(args[1]); return { status: 0 }; },
      },
    });
    assert.equal(calledAgain.includes("publish-update"), true, "retry must re-verify remote state through publish-update");

    // GitHub provider control still routes to upload
    const ghManifest = makeManifest("github-releases");
    fs.writeFileSync(manifestPath, JSON.stringify(ghManifest));
    const calledGh = [];
    await runShip({
      platform: "mac", tier: "patch", configPath,
      deps: {
        repoRoot: dir, commit, config: { app: "demo", version: "1.0.0", distribution: { provider: "github-releases" } }, log: () => {},
        readGateStored: () => storedOk,
        verifySealedRelease: () => ({ manifest: ghManifest, manifestPath, sealedDir }),
        gateAdmissionRefusal: () => null,
        run: (_cmd, args) => { calledGh.push(args[1]); return { status: 0 }; },
      },
    });
    assert.deepEqual(calledGh, ["doctor", "upload"]);

    // Tier mismatch invalidates upload receipt
    writeUploadReceipt(uploadFile, { schema: "rightkit.upload-receipt/1", commit, platform: "mac", tier: "update", status: "passed", files: r2Manifest.files });
    assert.equal(uploadReceiptValid(JSON.parse(fs.readFileSync(uploadFile, "utf8")), { commit, platform: "mac", tier: "patch", files: r2Manifest.files }), false);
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
    const calls = []; const asked = [];
    const result = await runShip({
      platform: "mac", tier: "patch", configPath, noUpload: true,
      deps: {
        repoRoot: dir, commit: COMMIT, config: { app: "demo", version: "1.0.0" }, log: () => {},
        readGateStored: () => ({ ok: false, early: false, problems: ["nothing stored"], workspaces: [] }),
        ask: (cmd, args) => { asked.push(args); return { status: 0, stdout: JSON.stringify({ commit: COMMIT, workspaces: [{ id: "app" }, { id: "qa" }] }) }; },
        verifySealedRelease: () => ({ manifest, sealedDir }),
        gateAdmissionRefusal: () => null,
        locateManagedGate: () => ({ gate: "/gate" }),
        run: (cmd, args) => { calls.push([cmd, ...args]); return { status: 0 }; },
      },
    });
    assert.deepEqual(result.steps.map((s) => [s.step, s.status]), [
      ["doctor", "passed"],
      ["build", "passed"],
      ["package", "skipped"],
      ["upload", "skipped"],
    ]);
    const build = calls.find((call) => call[0] === "/gate" && call[1] === "build");
    // Gate 0.6.13 refuses a preflight that names nothing, and the build runs its own for what it names.
    assert.deepEqual(asked, [["preflight", dir, "--commit", COMMIT, "--dry-run", "--json"]]);
    assert.ok(!calls.some((call) => call[1] === "preflight"));
    assert.deepEqual(build.slice(-4), ["--workspace", "app", "--workspace", "qa"]);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
