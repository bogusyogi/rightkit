// Item 7 rows 7.02 (the door's snapshot route on every host), 7.03 (`--to dev|test` build a commit), 7.04 (package), 7.05 (sidecars) and
// 7.06 (the stage table cannot drift): docs/GATE-CONTRACT.md "Commit-only build", signed map signed/item7-MAP-SIGNED.md.
//
// Evidence labels. Every door test here runs the real snapshot route (a real `git` export synced into the test's own snapshot root, real
// build ownership, real verification) on a *simulated* Linux host (`platform: "linux"`): that is fixture evidence on the Mac and the
// Dell, native only where the file runs on Linux. The tests that start the real right-release CLI are Linux-only (`LINUX`): on a Mac or
// a Dell right-release's children go through the broker, which this gate refuses until the snapshot carrier is wired (rows 7.20 to 7.24).
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { createHash } from "node:crypto";
import { STAGE_SOURCES, STAGES, stageReadiness, stageSourceGaps, stageSourceProblems } from "./gate-stages.mjs";
import { stageSidecars } from "./stage-sidecar.mjs";
import { needsRealHost } from "./test-support/real-host.mjs";
function tmp(t, prefix) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

// ---- 7.06: the stage table cannot drift --------------------------------------------------------------------------------------

test("[7.06] every stage the gate dispatches has a row in STAGE_SOURCES, and none that compiles or packages lacks a snapshot source, an exclusion basis or a registered gap", () => {
  // The door's dev and test rows went with the old door (cbbe0dd33); qualify and release left STAGES (6c866e0bf) and keep their rows.
  const expected = [...STAGES, "qualify", "release", "stage", ...[...STAGES, "qualify", "release"].map((s) => `unit:${s}`), "unit:tool"].sort();
  assert.deepEqual(Object.keys(STAGE_SOURCES).sort(), expected, "the table names STAGES, qualify, release, stage and every per-unit stage, and nothing else");
  assert.deepEqual(stageSourceProblems(), [], "no compiling or packaging stage without a source");
  // The two stages the contract excludes carry their stated basis, not a bare flag.
  for (const stage of ["release", "stage", "unit:release"]) assert.match(STAGE_SOURCES[stage].basis, /.{40}/, `${stage} states why it reads no snapshot`);
  // Row 7.06a closed the unit-stage gap: no stage compiles or packages from the checkout any more, and a new one fails here.
  assert.deepEqual(stageSourceGaps(), [], "a new stage that compiles from the checkout fails here");
  for (const stage of ["compile", "package", "qualify", "unit:check", "unit:compile", "unit:package", "unit:qualify", "unit:tool"]) assert.equal(STAGE_SOURCES[stage].source, "snapshot", `${stage} reads the commit's snapshot`);
  // GB-86: implementation support and host acceptance are separate facts; the old `wired: false` conflated them and described a refusal that no code applies.
  for (const stage of ["package", "qualify"]) {
    assert.equal(STAGE_SOURCES[stage].implemented, true, `${stage}: the executable route exists and runs (door-package.test.mjs runs it)`);
    assert.equal(STAGE_SOURCES[stage].witnessed, false, `${stage}: host acceptance is pending, and the table says so`);
    assert.match(STAGE_SOURCES[stage].pending, /.{40}/, `${stage}: it names what is pending`);
    assert.equal(Object.hasOwn(STAGE_SOURCES[stage], "wired"), false, "the ambiguous flag is gone");
    assert.equal(stageReadiness(stage).appFacingReady, false, `${stage}: unproved host acceptance is never presented as ready for apps`);
  }
  for (const [stage, row] of Object.entries(STAGE_SOURCES)) {
    assert.equal(Object.hasOwn(row, "interim"), false, `${stage}: no stale checkout-route text (the checkout route is deleted, rightkit#1301)`);
    assert.equal(Object.hasOwn(row, "blocker"), false, `${stage}: pending host acceptance is \`pending\`, not a blocker the code never applies`);
  }
  for (const stage of ["check", "compile", "unit:check", "unit:compile", "unit:package", "unit:qualify"]) assert.deepEqual(stageReadiness(stage), { stage, implemented: true, witnessed: true, pending: null, appFacingReady: true }, stage);
  assert.equal(stageReadiness("nope"), null);
  assert.equal(stageReadiness("x", { x: { compiles: true, source: "snapshot", implemented: false } }).implemented, false, "an unimplemented route is reported as such");
});
test("[7.06] negative: a stage stub that compiles from the checkout, or packages with no basis, fails the table check", () => {
  assert.equal(stageSourceProblems({ ...STAGE_SOURCES, extra: { compiles: true, packages: false, source: "checkout" } }).length, 1);
  assert.equal(stageSourceProblems({ ...STAGE_SOURCES, extra: { compiles: false, packages: true, source: "checkout", gap: "" } }).length, 1, "an empty gap note is no registered gap");
  assert.equal(stageSourceProblems({ ...STAGE_SOURCES, extra: { compiles: true, packages: false, source: "sealed" } }).length, 1, "an exclusion with no basis");
  assert.equal(stageSourceProblems({ ...STAGE_SOURCES, extra: { compiles: true, packages: false, source: "publisher", basis: "x" } }).length, 0, "a stated basis excludes (here a one-character one, which the other test forbids for real rows)");
  assert.deepEqual(stageSourceGaps({ ...STAGE_SOURCES, extra: { compiles: true, packages: false, source: "checkout", gap: "g" } }).sort(), ["extra"], "a new gap shows in the list the table test pins");
  assert.equal(stageSourceProblems({ ...STAGE_SOURCES, extra: { compiles: false, packages: false, source: "checkout" } }).length, 0, "a stage that neither compiles nor packages needs no source");
});
test("[7.05] stage-sidecar source split: caches and cmake trees go to the checkout's app directory, the staged file to the snapshot; cargo output is pinned to the checkout's target; catalog kinds are refused", async (t) => {
  const dir = tmp(t, "rk-ds-sc-");
  const snapshot = path.join(dir, "snapshot", "app"); const checkout = path.join(dir, "checkout", "app");
  for (const d of [snapshot, checkout]) fs.mkdirSync(d, { recursive: true });
  const bytes = Buffer.from("model-bytes");
  const sha = (b) => createHash("sha256").update(b).digest("hex");
  const fetched = [];
  const fetch = async (url) => { fetched.push(url); return { ok: true, status: 200, arrayBuffer: async () => bytes }; };
  const entry = { kind: "remote", name: "r2", url: "https://models.example.com/r2.onnx", sha256: sha(bytes), dest: "src-tauri/resources/models/r2.onnx" };
  const target = "x86_64-unknown-linux-gnu";
  const result = await stageSidecars({ appRoot: snapshot, cacheRoot: checkout, manifest: [entry], target, deps: { fetch, env: {}, log: () => {}, now: () => "2026-10-29T00:00:00.000Z" } });
  assert.equal(fs.readFileSync(path.join(snapshot, "src-tauri", "resources", "models", "r2.onnx")).toString(), "model-bytes", "the staged file is beside the snapshot's sources");
  assert.ok(fs.existsSync(path.join(checkout, ".right-release", "cache", "remote", sha(bytes))), "the download cache is the checkout's");
  assert.ok(!fs.existsSync(path.join(snapshot, ".right-release")), "nothing of right-release's own under the snapshot");
  assert.equal(path.dirname(result.receiptPath), path.join(snapshot, "src-tauri", "binaries"));
  // Without a split the cache stays under the app root (unchanged behavior).
  const plain = path.join(dir, "plain"); fs.mkdirSync(plain);
  await stageSidecars({ appRoot: plain, manifest: [entry], target, deps: { fetch, env: {}, log: () => {}, now: () => "2026-10-29T00:00:00.000Z" } });
  assert.ok(fs.existsSync(path.join(plain, ".right-release", "cache", "remote", sha(bytes))));
  // The boundary (row 7.05a): a catalog or source the config names must resolve inside the snapshot, never into the checkout.
  await assert.rejects(stageSidecars({ appRoot: snapshot, cacheRoot: checkout, manifest: [{ kind: "onnxruntime", version: "1.0.0", catalog: path.join(checkout, "catalog.json") }], target, deps: { env: {}, log: () => {} } }), { code: "STAGE_SIDECAR_SOURCE_OUTSIDE_SNAPSHOT" });
  await assert.rejects(stageSidecars({ appRoot: snapshot, cacheRoot: "relative", manifest: [entry], target, deps: { env: {} } }), { code: "STAGE_SIDECAR_CONFIG_INVALID" });
});

// sidecarCargoMetadata runs the cargo on PATH and never the injected runner (a707d4914), so the stand-in is a program named cargo.
test("[7.05] stage-sidecar source split: cargo output is resolved in the snapshot and pinned to the checkout's target", { skip: (process.platform === "win32" && "POSIX stand-in cargo") || needsRealHost("runs a stand-in program named cargo, which the closed setting refuses") }, async (t) => {
  const dir = tmp(t, "rk-ds-sc-cargo-");
  const snapshot = path.join(dir, "snapshot", "app"); const checkout = path.join(dir, "checkout", "app");
  for (const d of [snapshot, checkout, path.join(dir, "bin")]) fs.mkdirSync(d, { recursive: true });
  const target = "x86_64-unknown-linux-gnu";
  const calls = [];
  const targetDir = path.join(dir, "checkout-target");
  const exe = path.join(targetDir, target, "release", "eng");
  const asked = path.join(dir, "metadata-cwd");
  fs.writeFileSync(path.join(dir, "bin", "cargo"), `#!/bin/sh\npwd -P > '${asked}'\nprintf '%s' '${JSON.stringify({ target_directory: targetDir })}'\n`, { mode: 0o755 });
  const run = (command, args, options) => {
    calls.push({ command, args, options });
    if (args[1] === "build") { fs.mkdirSync(path.dirname(exe), { recursive: true }); fs.writeFileSync(exe, "engine"); return { status: 0, stdout: `${JSON.stringify({ reason: "compiler-artifact", executable: exe, target: { name: "eng", kind: ["bin"] } })}\n`, stderr: "" }; }
    return { status: 0, stdout: "", stderr: "" };
  };
  await stageSidecars({ appRoot: snapshot, cacheRoot: checkout, manifest: [{ kind: "cargo-bin", package: "eng" }], target, deps: { run, env: { PATH: path.join(dir, "bin"), RIGHTKIT_DATA_ROOT: dir }, log: () => {}, now: () => "2026-10-29T00:00:00.000Z" } });
  const build = calls.find((c) => c.args[1] === "build");
  assert.equal(fs.readFileSync(asked, "utf8").trim(), snapshot, "the output directory is resolved in the snapshot (the committed manifests), never by asking the checkout (GB-16)");
  assert.equal(build.options.cwd, snapshot, "the build reads the snapshot's sources");
  assert.equal(build.options.env.CARGO_TARGET_DIR, targetDir, "and writes to the checkout's target directory");
  assert.ok(!fs.existsSync(path.join(snapshot, "target")), "no target/ under the snapshot");
});
