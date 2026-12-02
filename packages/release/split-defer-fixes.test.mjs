import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { expandPackageRecipeTarget } from "./package-recipe-targets.mjs";
import { runBuildStateMachine } from "./release-state.mjs";
import { packageHookBinaries, writePackageHookSignedReceipt } from "./package-hook-signed.mjs";
import { packageSignedInPlace } from "./bin/rightkit-gate.mjs";

const tmp = (name) => fs.mkdtempSync(path.join(os.tmpdir(), `rk-${name}-`));
const read = (file) => fs.readFileSync(new URL(file, import.meta.url), "utf8");

// Fix 1: a split env whose Cargo target the gate's compile stage has not proved yet must not refuse before the start barrier.
test("deferSplitTarget: a split target is bound only when not deferred", () => {
  const appRoot = tmp("defer");
  fs.mkdirSync(path.join(appRoot, "src-tauri"), { recursive: true });
  fs.writeFileSync(path.join(appRoot, "src-tauri", "Cargo.toml"), "[package]\nname = \"x\"\nversion = \"0.0.0\"\n");
  const exe = "src-tauri/target/x86_64-pc-windows-msvc/release/app.exe";
  const setup = "src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/setup.exe";
  const target = { signed: true, winPackage: { installer: "nsis", productName: "App", updater: false, rawExe: exe, installerFile: setup }, sign: { prePackageFiles: [exe], files: [setup] } };
  const env = { RK_GATE_CHECKOUT: appRoot };
  const resolveTargetRoot = () => { throw new Error("no proved target yet"); };
  const base = { platform: "win", appRoot, config: {}, env, resolveTargetRoot };
  assert.throws(() => expandPackageRecipeTarget(target, base), /RK_SPLIT_TARGET_UNRESOLVED|cannot resolve the Cargo target directory/);
  const deferred = expandPackageRecipeTarget(target, { ...base, deferSplitTarget: true });
  assert.ok(deferred.recipe || deferred.prePackage, "the recipe still expands");
  assert.doesNotThrow(() => expandPackageRecipeTarget(target, { ...base, env: {}, deferSplitTarget: true, resolveTargetRoot: () => path.join(appRoot, "src-tauri", "target") }));
});

test("deferSplitTarget: admission and the worker pass the barrier state and the worker re-binds strictly after go", () => {
  assert.match(read("./admission.mjs"), /deferSplitTarget: Boolean\(startBarrierOf\(env\)\)/);
  const worker = read("./release.mjs");
  assert.match(worker, /config, deferSplitTarget: Boolean\(startBarrierOf\(process\.env\)\) \}\)/);
  const before = worker.indexOf("const barrierDeferredTarget = Boolean(startBarrierOf(process.env));");
  const wait = worker.indexOf("await awaitStartBarrier();");
  const rebind = worker.indexOf("target = expandPackageRecipeTarget(config.targets[opts.platform]");
  const assertPaths = worker.indexOf("if (splitPathsAfterBarrier) {");
  assert.ok(before > 0 && before < wait && wait < rebind && rebind < assertPaths, "captured before the barrier clears its env, re-bound before the split path check");
  assert.match(worker, /command = target\.package;/);
});

// Fix 2: RK_GATE_IGNORE_SEALED=1 makes the state machine rebuild over an earlier seal.
test("runBuildStateMachine: ignoreSealed rebuilds instead of resuming a sealed release", async () => {
  const root = tmp("sealed");
  const commit = "a".repeat(40);
  const sealedDir = path.join(root, ".right-release", "sealed", `app-1.0.0-${commit.slice(0, 8)}`, "windows");
  fs.mkdirSync(sealedDir, { recursive: true });
  fs.writeFileSync(path.join(sealedDir, "release-manifest.json"), "{}");
  const ran = [];
  const ops = Object.fromEntries(["preflight", "prepare", "build", "sign", "harden", "preSeal", "seal"].map((name) => [name, async () => { ran.push(name); }]));
  const params = { root, app: "app", version: "1.0.0", commit, platform: "win", ops };
  await assert.rejects(runBuildStateMachine(params), /./, "without ignoreSealed the seal is verified, not rebuilt");
  assert.deepEqual(ran, []);
  const result = await runBuildStateMachine({ ...params, ignoreSealed: true });
  assert.equal(result.resumed, false);
  assert.equal(ran.at(-1), "seal");
});

test("build-release and the gate honor RK_GATE_IGNORE_SEALED", () => {
  const build = read("./build-release.mjs");
  assert.match(build, /const ignoreSealed = process\.env\.RK_GATE_IGNORE_SEALED === "1";/);
  assert.match(build, /const sealedExists = !ignoreSealed && existsSync\(sealedManifestPath\);/);
  assert.match(build, /const sealed = !ignoreSealed && config\?\.app/);
  assert.match(build, /renameSync\(sealedDir, aside\);\s+\}\s+sealRelease\(/);
  const gate = read("./bin/rightkit-gate.mjs");
  assert.match(gate, /!ignoreSealed && receipt\.stages\.compile\?\.ok && compileStageReuse/);
  assert.match(gate, /stage === "compile" && !ignoreSealed && receipt\.stages\.compile\?\.ok/);
});

// Fix 3: a packageHook that signs an EXE in place leaves a receipt the gate accepts.
test("packageHook signed-in-place receipt records changed binaries only, and the gate's reader accepts it", () => {
  const root = tmp("hook");
  const stateRoot = tmp("state");
  const exe = path.join(root, "bin", "tool.exe");
  fs.mkdirSync(path.dirname(exe), { recursive: true });
  fs.writeFileSync(exe, "unsigned");
  fs.writeFileSync(path.join(root, "bin", "other.dll"), "same");
  const hook = { cmd: "node", args: ["sign.mjs", "bin/tool.exe", "bin/other.dll", "bin/missing.exe", "notes.txt"] };
  const binaries = packageHookBinaries(hook, root);
  assert.deepEqual(binaries.map((b) => b.path), ["bin/tool.exe", "bin/other.dll"]);
  assert.equal(writePackageHookSignedReceipt(root, binaries, { stateRoot, log() {} }), null, "nothing changed, nothing written");
  fs.writeFileSync(exe, "signed!");
  const file = writePackageHookSignedReceipt(root, binaries, { stateRoot, log() {} });
  assert.equal(file, path.join(stateRoot, "package-hook-signed.json"));
  const doc = JSON.parse(fs.readFileSync(file, "utf8"));
  assert.equal(doc.contract, "rightkit-external-bin-v1");
  assert.deepEqual(doc.files.map((f) => f.path), ["bin/tool.exe"]);
  assert.notEqual(doc.files[0].preSignSha256, doc.files[0].signedSha256);
  const ds = { path: root, ledger: { entries: [{ kind: "staged", path: "bin/tool.exe", sha256: doc.files[0].preSignSha256 }] } };
  assert.equal(packageSignedInPlace({ ds, receipt: file }).get("bin/tool.exe").sha256After, doc.files[0].signedSha256);
  assert.equal(packageHookBinaries({ args: "x.exe" }, root).length, 0);
});

test("the worker records the hook's in-place signing; the gate reads both receipts and still verifies Authenticode; a dead parked build stops staging", () => {
  const worker = read("./release.mjs");
  assert.match(worker, /const hookBinaries = packageHookBinaries\(nativeAssembly\.packageHook, root\);\s+await runCommand\(nativeAssembly\.packageHook, root\);\s+if \(!opts\.dryRun\) writePackageHookSignedReceipt\(root, hookBinaries\);/);
  const gate = read("./bin/rightkit-gate.mjs");
  assert.match(gate, /for \(const receiptName of \["external-bin\.json", "package-hook-signed\.json"\]\)[^\n]+\n\s+await assertSignedInPlaceSigned\(o, ds\.path, packageSigned\);/);
  const web = gate.indexOf("ok = await stageWebBuildOnce(");
  const identity = gate.indexOf("ok = await stageWindowsIdentityOnce(");
  const sidecars = gate.indexOf("stageSidecarsOnce(", identity);
  const guard = "if (ok && parkedPackage?.failure()) ok = false;";
  assert.ok(gate.slice(gate.lastIndexOf("\n", web - 120), web).includes(guard), "guard before web staging");
  assert.ok(gate.slice(web, identity).includes(guard), "guard between web and identity");
  assert.ok(gate.slice(identity, sidecars).includes(guard), "guard between identity and sidecars");
});

test("installCargoShim on win32 survives leftover read-only cargo.exe after killed run", async () => {
  const { installCargoShim, TRAMPOLINE_SCHEMA } = await import("./cargo-target-shim.mjs");
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-shim-ro-"));
  try {
    const base = path.join(root, "base");
    const snap = path.join(root, "snap");
    fs.mkdirSync(base, { recursive: true });
    fs.mkdirSync(snap, { recursive: true });
    const fakeClient = path.join(root, "rustright.exe");
    fs.writeFileSync(fakeClient, "fake-rustright-client-bytes");
    fs.chmodSync(fakeClient, 0o444);
    const opts = {
      base,
      snapshotRoot: snap,
      broker: { section: { client: fakeClient }, checkoutDirs: { ".": path.join(root, "target") } },
      platform: "win32",
      realpath: (p) => p,
      probe: () => TRAMPOLINE_SCHEMA,
    };
    const first = installCargoShim(opts);
    // Simulate a killed run leaving a ReadOnly cargo.exe behind
    fs.chmodSync(first.shim, 0o444);
    const second = installCargoShim(opts);
    assert.equal(second.shim, first.shim);
    // Also survive a ReadOnly corrupt/truncated leftover cargo.exe
    fs.chmodSync(first.shim, 0o666);
    fs.writeFileSync(first.shim, "corrupt");
    fs.chmodSync(first.shim, 0o444);
    const third = installCargoShim(opts);
    assert.equal(fs.readFileSync(third.shim, "utf8"), "fake-rustright-client-bytes");
  } finally {
    try { fs.chmodSync(path.join(root, "rustright.exe"), 0o666); } catch {}
    fs.rmSync(root, { recursive: true, force: true });
  }
});
