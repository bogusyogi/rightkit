// The two halves: build-app (a gate step) writes the unsigned app; package (outside the gate) signs what the gate stored and seals it
// with a producer binding. Nothing here compiles or signs.
import test from "node:test";
import { unstagedSidecars } from "./stage-sidecar.mjs";
import { assertMacPolicyReceipt } from "./mac-signed-policy.mjs";
import assert from "node:assert/strict";
import childProcess from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { gateAdmissionRecord, gateAdmissionRefusal, producerFilesOf, readGateStored } from "./gate-release-admission.mjs";
import { HalfRefusal, assertBuildAppInGateStep, assertPackageOutsideGate, collectBuildAppTools, collectPayload, denormalizeTree, bundleTargetDir, isSplitTarget, resolveSignOnlyTools, splitTriples, normalizeTree, readStoredAppReceipt, writeStoredAppReceipt } from "./sign-half.mjs";
import { planSwiftBuild } from "./swift-build-context.mjs";
import { assertStoredResources, windowsResourceDigests } from "./tauri-resource-record.mjs";
import { UNSIGNED_APP_SCHEMA, UnsignedAppError, restoreUnsignedApp, treeDigests, unsignedAppDocument, validateUnsignedApp, writeUnsignedApp } from "./unsigned-app.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const COMMIT = "d".repeat(40);
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const GATE_ENV = { GATE_COMMIT: COMMIT, GATE_HOME: "/gate-home", GATE_WORKSPACE: "app", GATE_LANE: "build", GATE_TARGET_DIR: "/gate-home/targets/key" };
const tmp = (body) => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-sign-half-")); try { return body(dir); } finally { fs.rmSync(dir, { recursive: true, force: true }); } };

test("build-app refuses outside a gate step and names the gate command to run", () => {
  for (const env of [{}, { GATE_COMMIT: COMMIT, GATE_WORKSPACE: "app" }, { ...GATE_ENV, GATE_LANE: "elsewhere" }, { ...GATE_ENV, GATE_HOME: "" }]) {
    assert.throws(() => assertBuildAppInGateStep(env), (error) => error instanceof HalfRefusal && /runs only as a gate step/.test(error.message) && /`gate build`/.test(error.message));
  }
  assert.throws(() => assertBuildAppInGateStep({ ...GATE_ENV, GATE_TARGET_DIR: "relative" }), /GATE_TARGET_DIR/);
  assert.doesNotThrow(() => assertBuildAppInGateStep(GATE_ENV), "positive control: a full gate step is accepted");
});

test("build-app, started as a real process with no gate step and a fake cargo first on PATH, refuses and starts nothing", () => tmp((dir) => {
  const bin = path.join(dir, "bin"); fs.mkdirSync(bin);
  const marker = path.join(dir, "RAN");
  fs.writeFileSync(path.join(bin, "cargo"), `#!/bin/sh\necho ran >> '${marker}'\n`, { mode: 0o755 });
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GATE_") && !name.startsWith("RK_GATE")));
  const result = childProcess.spawnSync(process.execPath, [path.join(here, "build-release.mjs"), "--build-app", "--platform", "mac"], { cwd: dir, env: { ...env, PATH: `${bin}${path.delimiter}${env.PATH ?? ""}` }, encoding: "utf8" });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /runs only as a gate step/);
  assert.match(result.stderr, /gate build/);
  assert.equal(fs.existsSync(marker), false);
}));

test("package refuses inside a gate step and names the new flow", () => {
  assert.throws(() => assertPackageOutsideGate(GATE_ENV), (error) => error instanceof HalfRefusal && /no longer runs inside the gate/.test(error.message) && /right-release build-app --platform mac\|win/.test(error.message) && /gate build/.test(error.message));
  assert.doesNotThrow(() => assertPackageOutsideGate({}));
});

test("the split covers a mac or win Tauri recipe and an assembled app; every other target keeps its flow", () => {
  assert.equal(isSplitTarget("mac", { targets: { mac: { macPackage: {} } } }), true);
  assert.equal(isSplitTarget("win", { targets: { win: { winPackage: {} } } }), true);
  assert.equal(isSplitTarget("win", { targets: { win: { macPackage: {} } } }), false, "a recipe of the other system is not this target's");
  assert.equal(isSplitTarget("mac", { targets: { mac: { prePackage: { cmd: "x" } } } }), false, "a hand-written target keeps its flow");
  assert.equal(isSplitTarget("mac", { assembly: { mac: {} }, targets: { mac: { prePackage: { cmd: "x" } } } }), true, "an assembled app is built by the gate");
  assert.equal(isSplitTarget("win", { assembly: { mac: {} }, targets: { win: { prePackage: { cmd: "x" } } } }), false, "the assembly must be this system's");
  assert.equal(isSplitTarget("android", { targets: { android: { macPackage: {} } } }), false);
  assert.equal(isSplitTarget("mac", {}), false);
  assert.deepEqual(splitTriples("mac", { targets: { mac: { macPackage: { triple: "x" } } } }, { macTriple: (spec) => `${spec.triple}-apple-darwin` }), ["x-apple-darwin"]);
  assert.deepEqual(splitTriples("win", { targets: { win: { winPackage: {} } } }, { winDefault: "x86_64-pc-windows-msvc" }), ["x86_64-pc-windows-msvc"]);
  assert.deepEqual(splitTriples("win", { targets: { win: { winPackage: { triple: "aarch64-pc-windows-msvc" } } } }, { winDefault: "x" }), ["aarch64-pc-windows-msvc"]);
  assert.deepEqual(splitTriples("mac", { assembly: { mac: { targetTriple: "aarch64-apple-darwin" } }, targets: { mac: { prePackage: {} } } }), ["aarch64-apple-darwin"]);
  assert.deepEqual(splitTriples("win", { assembly: { win: {} }, targets: { win: { prePackage: {} } } }, { arch: "x64" }), ["x86_64-pc-windows-msvc"]);
});

test("a Windows build carries the raw EXE, sidecars and the identity folder; an assembled app is carried whole", () => {
  const root = path.resolve("/app");
  const win = { sign: { prePackageFiles: ["src-tauri/target/x86_64-pc-windows-msvc/release/Demo.exe"] } };
  const built = { sign: { prePackageFiles: ["/gate/target/x86_64-pc-windows-msvc/release/Demo.exe"] } };
  const payload = collectPayload({ platform: "win", root, declared: win, expanded: built, resolve: (p) => path.resolve(root, p), plans: [{ kind: "externalBin", files: [{ stagedPath: path.join(root, "src-tauri/binaries/tool-x86_64-pc-windows-msvc.exe") }] }], identityFiles: ["src-tauri/identity"] });
  assert.deepEqual(payload.map((e) => [e.role, e.restoreTo, e.source.replaceAll("\\", "/").replace(/^[A-Za-z]:/, "")]), [
    ["exe", "src-tauri/target/x86_64-pc-windows-msvc/release/Demo.exe", "/gate/target/x86_64-pc-windows-msvc/release/Demo.exe"],
    ["externalBin", "src-tauri/binaries/tool-x86_64-pc-windows-msvc.exe", "/app/src-tauri/binaries/tool-x86_64-pc-windows-msvc.exe"],
    ["identity", "src-tauri/identity", "/app/src-tauri/identity"],
  ]);
  const assembled = { prePackage: { cmd: "x" }, sign: { prePackageFiles: ["dist/staging/windows/Pulse/Pulse.exe", "dist/staging/windows/Pulse/Helpers/pulse.exe"] } };
  const whole = collectPayload({ platform: "win", root, declared: assembled, expanded: assembled, resolve: (p) => path.resolve(root, p), assembly: { stagingOutput: "dist/staging/windows/Pulse", bindingFile: "dist/staging/windows/payload-binding.json" }, exists: () => true });
  assert.deepEqual(whole.map((e) => [e.role, e.restoreTo]), [["staging", "dist/staging/windows/Pulse"], ["file", "dist/staging/windows/payload-binding.json"]], "the signed EXEs are inside the staging folder and are not carried twice");
  const macApp = { prePackage: { cmd: "x" }, notarize: { app: "dist/staging/Pulse.app" }, sign: { prePackageFiles: [{ file: "dist/staging/Pulse.app" }] } };
  assert.deepEqual(collectPayload({ platform: "mac", root, declared: macApp, expanded: macApp, resolve: (p) => path.resolve(root, p), assembly: { stagingOutput: "dist/staging/Pulse.app" } }).map((e) => [e.role, e.restoreTo]), [["app", "dist/staging/Pulse.app"]]);
  const msix = { msix: { stageDir: "dist/msix/stage" }, sign: {} };
  assert.deepEqual(collectPayload({ platform: "win", root, declared: msix, expanded: msix, resolve: (p) => path.resolve(root, p) }).map((e) => [e.role, e.restoreTo]), [["staging", "dist/msix/stage"]]);
});

test("the Windows installer step is told the Cargo target folder that holds the restored EXE", () => {
  const exe = path.join(path.resolve("/app"), "src-tauri", "target", "x86_64-pc-windows-msvc", "release", "Demo.exe");
  assert.equal(bundleTargetDir(exe, "x86_64-pc-windows-msvc"), path.join(path.resolve("/app"), "src-tauri", "target"));
  assert.throws(() => bundleTargetDir(path.join(path.resolve("/app"), "dist", "Demo.exe"), "x86_64-pc-windows-msvc"), (error) => error instanceof HalfRefusal && /is not at <target>\/x86_64-pc-windows-msvc\/release\//.test(error.message));
  assert.throws(() => bundleTargetDir(exe, "aarch64-pc-windows-msvc"), HalfRefusal);
});

test("unsigned-app.json: schema, identities and payload are validated; an example is written beside the payload and read back", () => tmp((dir) => {
  const out = path.join(dir, "app");
  const src = path.join(dir, "built", "Demo.app"); fs.mkdirSync(path.join(src, "Contents", "MacOS"), { recursive: true });
  fs.writeFileSync(path.join(src, "Contents", "MacOS", "demo"), "x", { mode: 0o755 });
  const doc = unsignedAppDocument({ app: "Demo", version: "1.2.3", platform: "mac", triples: ["universal-apple-darwin"], commit: COMMIT, payload: [{ role: "app", store: "Demo.app", restoreTo: "src-tauri/target/universal-apple-darwin/release/bundle/macos/Demo.app" }], tools: { node: "v22.0.0", rustc: "rustc 1.90.0\nhost: aarch64-apple-darwin" }, featureTree: "demo v1.2.3 (\u0000rightkit-root\u0000/src-tauri)" });
  assert.equal(doc.schema, UNSIGNED_APP_SCHEMA);
  writeUnsignedApp({ outDir: out, document: doc, sources: new Map([["Demo.app", src]]) });
  assert.deepEqual(Object.keys(treeDigests(out)).sort(), ["Demo.app/Contents/MacOS/demo", "unsigned-app.json"]);
  const back = JSON.parse(fs.readFileSync(path.join(out, "unsigned-app.json"), "utf8"));
  assert.deepEqual(back, doc);
  assert.doesNotThrow(() => validateUnsignedApp(back, { commit: COMMIT, platform: "mac", app: "Demo", version: "1.2.3" }));
  for (const [bad, pattern] of [[{ ...back, commit: "short" }, /full 40-hex/], [{ ...back, platform: "linux" }, /not mac or win/], [{ ...back, payload: [] }, /lists no payload/], [{ ...back, payload: [{ role: "sidecar", store: "a", restoreTo: "a" }] }, /no app, exe or staging root/], [{ ...back, payload: [...back.payload, { ...back.payload[0] }] }, /twice/], [{ ...back, payload: [{ role: "app", store: "/abs", restoreTo: "a" }] }, /relative paths/]]) {
    assert.throws(() => validateUnsignedApp(bad), (error) => error instanceof UnsignedAppError && pattern.test(error.message), String(pattern));
  }
  assert.throws(() => writeUnsignedApp({ outDir: path.join(dir, "o2"), document: doc, sources: new Map() }), /was not produced/);
}));

test("restoring a verified app puts it at the declared path and refuses a copy that does not hold what the gate stored", () => tmp((dir) => {
  const work = path.join(dir, "work");
  const put = (rel, bytes) => { const file = path.join(work, "app", ...rel.split("/")); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, bytes); };
  put("Demo.app/Contents/Info.plist", "<plist/>"); put("side/ffmpeg", "ff");
  fs.symlinkSync("Info.plist", path.join(work, "app", "Demo.app", "Contents", "alias"));
  const document = { schema: UNSIGNED_APP_SCHEMA, app: "Demo", version: "1", platform: "mac", triples: ["universal-apple-darwin"], commit: COMMIT, payload: [{ role: "app", store: "Demo.app", restoreTo: "t/Demo.app" }, { role: "sidecar", store: "side/ffmpeg", restoreTo: "src-tauri/binaries/ffmpeg" }], tools: {} };
  const expected = treeDigests(path.join(work, "app"));
  const root = path.join(dir, "checkout");
  const restored = restoreUnsignedApp({ workDir: work, document, expected, resolve: (declared) => path.join(root, declared) });
  assert.deepEqual(restored.map((item) => item.restoreTo), ["t/Demo.app", "src-tauri/binaries/ffmpeg"]);
  assert.equal(fs.readFileSync(path.join(root, "src-tauri", "binaries", "ffmpeg"), "utf8"), "ff");
  assert.equal(fs.readlinkSync(path.join(root, "t", "Demo.app", "Contents", "alias")), "Info.plist");
  assert.throws(() => restoreUnsignedApp({ workDir: work, document, expected: { ...expected, "Demo.app/Contents/Info.plist": "0".repeat(64) }, resolve: (declared) => path.join(root, declared) }), /does not hold what the gate stored/);
}));

test("payload collection: the app, the other signed files, staged sidecars, the stage receipt and its rows; paths stay inside the app", () => tmp((dir) => {
  fs.mkdirSync(path.join(dir, "src-tauri", "binaries"), { recursive: true });
  fs.writeFileSync(path.join(dir, "src-tauri", "binaries", "stage-sidecar.json"), JSON.stringify({ files: [{ path: "src-tauri/binaries/ffmpeg-aarch64-apple-darwin", name: "ffmpeg", sha256: "0".repeat(64) }] }));
  fs.writeFileSync(path.join(dir, "src-tauri", "binaries", "ffmpeg-aarch64-apple-darwin"), "x");
  const declared = { notarize: { app: "src-tauri/target/release/bundle/macos/Demo.app" }, sign: { prePackageFiles: ["src-tauri/target/release/bundle/macos/Demo.app", { file: "tools/helper" }], stageReceipt: { receipt: "src-tauri/binaries/stage-sidecar.json" } } };
  const expanded = { ...declared, notarize: { app: "/gate/cargo-target/release/bundle/macos/Demo.app" }, sign: { ...declared.sign, prePackageFiles: ["/gate/cargo-target/release/bundle/macos/Demo.app", { file: "/gate/tools/helper" }] } };
  const payload = collectPayload({ platform: "mac", root: dir, declared, expanded, resolve: (file) => file, plans: [{ kind: "sidecar", files: [{ stagedPath: path.join(dir, "src-tauri", "binaries", "ffmpeg-aarch64-apple-darwin") }] }] });
  assert.deepEqual(payload.map((entry) => [entry.role, entry.restoreTo, entry.source]), [
    ["app", "src-tauri/target/release/bundle/macos/Demo.app", "/gate/cargo-target/release/bundle/macos/Demo.app"],
    ["file", "tools/helper", "/gate/tools/helper"],
    ["sidecar", "src-tauri/binaries/ffmpeg-aarch64-apple-darwin", path.join(dir, "src-tauri", "binaries", "ffmpeg-aarch64-apple-darwin")],
    ["receipt", "src-tauri/binaries/stage-sidecar.json", path.join(dir, "src-tauri", "binaries", "stage-sidecar.json")],
  ]);
  // CodeRight, 22 December 2026: the engine was declared, no step staged it, and the app was signed and notarized without it.
  const engine = [{ kind: "cargo-bin", package: "demo", bin: "demo", manifestPath: "../engine/Cargo.toml", dest: "src-tauri/resources/engine/demo" }];
  const unstaged = () => unstagedSidecars({ appRoot: dir, manifest: engine, target: "aarch64-apple-darwin", env: {} });
  assert.deepEqual(unstaged(), ["src-tauri/resources/engine/demo"]);
  fs.mkdirSync(path.join(dir, "src-tauri", "resources", "engine"), { recursive: true });
  fs.writeFileSync(path.join(dir, "src-tauri", "resources", "engine", "demo"), "");
  assert.deepEqual(unstaged(), ["src-tauri/resources/engine/demo"], "an empty file is not an engine");
  fs.writeFileSync(path.join(dir, "src-tauri", "resources", "engine", "demo"), "x");
  assert.deepEqual(unstaged(), []);
  assert.deepEqual(unstagedSidecars({ appRoot: dir, manifest: undefined, target: "aarch64-apple-darwin" }), []);
  assert.throws(() => collectPayload({ platform: "mac", root: dir, declared: { ...declared, notarize: { app: "../outside/Demo.app" } }, expanded, resolve: (file) => file }), HalfRefusal);
}));

test("the feature tree travels between checkouts: absolute roots become a marker and come back as the other checkout's root", () => {
  const tree = "demo v1 (/gate/snap/src-tauri)\n└── dep v2 (/gate/snap/crates/dep)\n";
  const normalized = normalizeTree(tree, ["/gate/snap"]);
  assert.ok(!normalized.includes("/gate/snap"));
  assert.equal(denormalizeTree(normalized, "/Volumes/D/claude/app"), "demo v1 (/Volumes/D/claude/app/src-tauri)\n└── dep v2 (/Volumes/D/claude/app/crates/dep)\n");
  assert.equal(normalizeTree(undefined, ["/x"]), null);
});

test("the receipt the worker reads names the verified copy and the gate's map", () => tmp((dir) => {
  const file = writeStoredAppReceipt({ stateRoot: path.join(dir, "state"), commit: COMMIT, selected: { workspace: "w", step: "s" }, expected: { a: "1".repeat(64) }, workDir: path.join(dir, "work") });
  const receipt = readStoredAppReceipt(file);
  assert.equal(receipt.workDir, path.join(dir, "work")); assert.deepEqual(receipt.expected, { a: "1".repeat(64) });
  fs.writeFileSync(file, "{}");
  assert.throws(() => readStoredAppReceipt(file), HalfRefusal);
}));

// What the seal records: a stand-in gate reply over a stored unsigned app, read by the real reader.
function storedReply(over = {}) {
  const files = { "app/Demo.app/Contents/MacOS/demo": sha("bin"), "app/Demo.app/Contents/link": "link to Versions/A/demo", "app/unsigned-app.json": sha("doc") };
  const reply = { commit: COMMIT, to: "build", class_a: "pass", build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass", workspaces: { app: { not_stored: [], stored: [{ step: "build-app", class: "build", folder: path.join(os.tmpdir(), "x"), sha256: files }] } }, ...over };
  const spawn = (_gate, argv) => (argv[0] === "version" ? { status: 0, stdout: "simple-gate 99.0.0\n" } : { status: 0, stdout: JSON.stringify(reply) });
  return { files, readStored: (opts) => readGateStored({ ...opts, spawn, managedGate: () => ({ gate: "gate" }), readFile: () => Buffer.from("g") }) };
}

test("the seal made from a stored input binds as producer, producer.files are the stored map, and the publication check admits it", () => {
  const { files, readStored } = storedReply();
  const stored = readStored({ commit: COMMIT, to: "build", repo: os.tmpdir() });
  assert.equal(stored.ok, true, stored.problems.join("; "));
  const record = gateAdmissionRecord({ commit: COMMIT, stored, to: "compile", allowEmptyOutputs: true });
  assert.equal(record.binding, "producer");
  assert.equal(record.to, "compile");
  assert.deepEqual(record.workspaces, ["app"]);
  const linkDigest = sha("link to Versions/A/demo");
  assert.deepEqual(record.entries.map((e) => [e.rel, e.sha256]), Object.entries({ ...files, "app/Demo.app/Contents/link": linkDigest }).sort(([a], [b]) => (a < b ? -1 : 1)));
  const producer = producerFilesOf(record);
  assert.deepEqual(producer.map((f) => [f.workspace, f.step, f.rel, f.sha256]), record.entries.map((e) => [e.workspace, e.step, e.rel, e.sha256]));
  assert.deepEqual(producer.map((f) => f.name).sort(), ["demo", "link", "unsigned-app.json"]);
  const manifest = {
    checkpoints: ["preflight_complete", "build_complete", "signed", "sealed"], signing: { receipts: [{ file: "r.json", sha256: sha("r") }] },
    files: [{ role: "installer", name: "Demo.dmg", sha256: sha("dmg") }], final: { files: [{ role: "installer", name: "Demo.dmg", sha256: sha("dmg") }] }, producer: { files: producer }, gateAdmission: record,
  };
  assert.equal(gateAdmissionRefusal({ gateAdmission: record, commit: COMMIT, readStored: ({ commit, to, requireOutputs }) => readStored({ commit, to, requireOutputs, repo: os.tmpdir() }), files: manifest.files, manifest }), null);
  const changed = storedReply({ workspaces: { app: { not_stored: [], stored: [{ step: "build-app", class: "build", folder: path.join(os.tmpdir(), "x"), sha256: { ...files, "app/Demo.app/Contents/MacOS/demo": sha("other") } }] } } });
  assert.match(gateAdmissionRefusal({ gateAdmission: record, commit: COMMIT, readStored: (opts) => changed.readStored({ ...opts, repo: os.tmpdir() }), files: manifest.files, manifest }), /changed digest: app\/build-app\/app\/Demo\.app\/Contents\/MacOS\/demo/);
});

test("a signed app with a nested helper passes its policy check when sign.entitlements is one path (CodeRight, 22 December 2026)", () => tmp((dir) => {
  const plist = "<plist><dict/></plist>";
  fs.writeFileSync(path.join(dir, "app.plist"), plist);
  const app = path.join(dir, "Demo.app"), embed = "Contents/Library/LoginItems/Helper.app";
  const signed = (file, identifier) => ({ file, identity: "Developer ID", codesign: "strict-valid", timestampPresent: true, after: { sha256: sha(file) },
    entitlements: { sha256: sha(plist) }, codePolicy: { identifier, architectures: ["arm64"], entitlementsSha256: sha(plist) } });
  const receipt = { identity: "Developer ID", files: [signed(app, "demo")], nestedCode: [signed(path.join(app, embed), "demo.helper")] };
  const target = { macPackage: { nativeHelpers: [{ kind: "app", embed, entitlements: "app.plist", info: { bundleId: "demo.helper" } }] },
    sign: { prePackageFiles: [{ file: app, entitlements: "app.plist" }], entitlements: "app.plist" } };
  assertMacPolicyReceipt(receipt, target, dir);
  assert.throws(() => assertMacPolicyReceipt({ ...receipt, nestedCode: [] }, target, dir), /signed code policy for Contents\/Library\/LoginItems\/Helper\.app/);
  assert.throws(() => assertMacPolicyReceipt(receipt, { ...target, sign: { ...target.sign, entitlements: { "Contents/Other.app": "app.plist" } } }, dir), /signed code policy for Contents\/Other\.app/);
}));
test("an empty gate reply gives no admission record: nothing is admitted on the commit alone", () => {
  const { readStored } = storedReply({ workspaces: { app: { not_stored: [], stored: [] } } });
  const stored = readStored({ commit: COMMIT, to: "compile", requireOutputs: false, repo: os.tmpdir() });
  assert.equal(gateAdmissionRecord({ commit: COMMIT, stored, to: "compile", allowEmptyOutputs: true }), null);
});

test("build-app records swift and go toolchains when applicable, and sign-only resolves Swift cache identity for both fresh and legacy stored unsigned-app.json", () => tmp((dir) => {
  const probe = (table) => (cmd, args) => {
    const key = cmd + " " + args.join(" ");
    if (!Object.hasOwn(table, key)) throw new Error("unexpected tool probe: " + key);
    return table[key];
  };
  const swiftTools = collectBuildAppTools({
    projectType: "swiftpm",
    packageManager: "pnpm",
    nodeVersion: "v22.11.0",
    toolOutput: probe({ "pnpm --version": "12.29.0", "swift --version": "Apple Swift version 6.4.4 (swiftlang-6.4.4)" }),
  });
  assert.equal(swiftTools.swift, "Apple Swift version 6.4.4 (swiftlang-6.4.4)");
  assert.equal(swiftTools.packageManager, "12.29.0");

  const goTools = collectBuildAppTools({
    projectType: "go",
    packageManager: "pnpm",
    nodeVersion: "v22.11.0",
    toolOutput: probe({ "pnpm --version": "12.29.0", "go version": "go version go1.24.1 darwin/arm64" }),
  });
  assert.equal(goTools.go, "go version go1.24.1 darwin/arm64");

  const freshSignTools = resolveSignOnlyTools({
    recorded: swiftTools,
    triples: ["aarch64-apple-darwin"],
    projectType: "swiftpm",
    packageNode: "v22.12.0",
    toolOutput: () => { throw new Error("swift must not be re-probed when unsigned-app.json already recorded tools.swift"); },
  });
  assert.equal(freshSignTools.swift, "Apple Swift version 6.4.4 (swiftlang-6.4.4)");
  assert.equal(freshSignTools.packageNode, "v22.12.0");
  assert.equal(freshSignTools.rustHost, "aarch64-apple-darwin");
  const freshPlan = planSwiftBuild({ appRoot: dir, vaultRoot: dir, platform: "mac", target: {}, toolVersions: freshSignTools, hostArch: "arm64" });
  assert.match(freshPlan.identity.fingerprint, /^[0-9a-f]{16}$/);

  let swiftProbes = 0;
  const legacySignTools = resolveSignOnlyTools({
    recorded: { node: "v22.11.0", packageManager: "12.29.0", cargo: "cargo 1.90.0", rustc: "rustc 1.90.0\nhost: aarch64-apple-darwin" },
    triples: ["aarch64-apple-darwin"],
    projectType: "swiftpm",
    packageNode: "v22.12.0",
    toolOutput: (cmd, args) => {
      assert.deepEqual([cmd, args], ["swift", ["--version"]]);
      swiftProbes += 1;
      return "Apple Swift version 6.4.4 (swiftlang-6.4.4)";
    },
  });
  assert.equal(swiftProbes, 1);
  assert.equal(legacySignTools.swift, "Apple Swift version 6.4.4 (swiftlang-6.4.4)");
  const legacyPlan = planSwiftBuild({ appRoot: dir, vaultRoot: dir, platform: "mac", target: {}, toolVersions: legacySignTools, hostArch: "arm64" });
  assert.equal(legacyPlan.identity.fingerprint, freshPlan.identity.fingerprint);

  const legacyGoTools = resolveSignOnlyTools({
    recorded: { node: "v22.11.0", packageManager: "12.29.0" },
    triples: ["aarch64-apple-darwin"],
    projectType: "go",
    packageNode: "v22.12.0",
    toolOutput: probe({ "go version": "go version go1.24.1 darwin/arm64" }),
  });
  assert.equal(legacyGoTools.go, "go version go1.24.1 darwin/arm64");
}));

// The installer step packs `bundle.resources` from the checkout, not from the store, and git-ignored files are invisible to the dirty
// check: without a record, a file another commit's build staged is packed under this commit's name.
test("the build half records every file the effective Windows Tauri config bundles; the sign half refuses one that is missing, changed or new", () => tmp((dir) => {
  const put = (rel, bytes) => { const file = path.join(dir, ...rel.split("/")); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, bytes); };
  put("src-tauri/tauri.conf.json", JSON.stringify({ bundle: { resources: { "resources/runtime/*": "runtime/", "../legal/": "legal/", "mac-only.bin": "mac-only.bin" } } }));
  put("src-tauri/tauri.windows.conf.json", JSON.stringify({ bundle: { resources: { "mac-only.bin": null, "resources/whisper.dll": "whisper.dll" } } }));
  put("src-tauri/tauri.extra.conf.json", JSON.stringify({ bundle: { resources: { "resources/tree/**/*": "tree/" } } }));
  for (const rel of ["src-tauri/resources/runtime/ffmpeg.exe", "src-tauri/resources/runtime/deep/lib/model.bin", "src-tauri/resources/whisper.dll", "src-tauri/resources/tree/a/b/c.txt", "legal/NOTICE.txt", "src-tauri/mac-only.bin", "src-tauri/resources/unbundled.txt"]) put(rel, rel);
  put("src-tauri/resources/runtime/empty", "");
  const target = { winPackage: { installer: "nsis", tauriConfig: "src-tauri/tauri.extra.conf.json" } };
  const recorded = windowsResourceDigests({ appRoot: dir, target });
  assert.deepEqual(Object.keys(recorded).sort(), ["legal/NOTICE.txt", "src-tauri/resources/runtime/deep/lib/model.bin", "src-tauri/resources/runtime/empty", "src-tauri/resources/runtime/ffmpeg.exe", "src-tauri/resources/tree/a/b/c.txt", "src-tauri/resources/whisper.dll"], "the glob's folders, the merged platform file, the passed config and the null removal all count");
  assert.equal(recorded["legal/NOTICE.txt"], sha("legal/NOTICE.txt"));
  assert.equal(windowsResourceDigests({ appRoot: dir, target: { prePackage: {} } }), null, "only a Tauri recipe bundles from the checkout");

  const document = unsignedAppDocument({ app: "Demo", version: "1.2.3", platform: "win", triples: ["x86_64-pc-windows-msvc"], commit: COMMIT, payload: [{ role: "exe", store: "Demo.exe", restoreTo: "src-tauri/target/x86_64-pc-windows-msvc/release/Demo.exe" }], resources: recorded });
  assert.deepEqual(validateUnsignedApp(JSON.parse(JSON.stringify(document))).resources, recorded, "the record travels in unsigned-app.json");
  const check = () => assertStoredResources({ document, actual: windowsResourceDigests({ appRoot: dir, target }) });
  assert.doesNotThrow(check, "positive control: the checkout the build left");
  put("src-tauri/resources/runtime/ffmpeg.exe", "another commit's ffmpeg");
  fs.rmSync(path.join(dir, "src-tauri", "resources", "whisper.dll"));
  put("src-tauri/resources/runtime/leftover.dll", "x");
  assert.throws(check, (error) => error instanceof HalfRefusal && /missing: src-tauri\/resources\/whisper\.dll/.test(error.message) && /changed: src-tauri\/resources\/runtime\/ffmpeg\.exe/.test(error.message) && /extra: src-tauri\/resources\/runtime\/leftover\.dll/.test(error.message) && /`gate build`/.test(error.message));
  assert.throws(() => assertStoredResources({ document: { ...document, resources: undefined }, actual: recorded }), (error) => error instanceof HalfRefusal && /records no resource digests/.test(error.message) && /`gate build`/.test(error.message));
  // A path the store carries is put back from the store, so what the checkout holds before the restore does not matter.
  const carried = { ...document, payload: [...document.payload, { role: "file", store: "runtime", restoreTo: "src-tauri/resources/runtime" }, { role: "file", store: "whisper.dll", restoreTo: "src-tauri/resources/whisper.dll" }] };
  assert.doesNotThrow(() => assertStoredResources({ document: carried, actual: windowsResourceDigests({ appRoot: dir, target }) }));
}));

test("release.mjs finishBuildApp and build-release.mjs signOnly wire collectBuildAppTools and resolveSignOnlyTools", () => {
  const stripComments = (text) => text.split("\n").filter((l) => !/^\s*\/\//.test(l)).join("\n");
  const releaseCode = stripComments(fs.readFileSync(path.join(here, "release.mjs"), "utf8"));
  const buildReleaseCode = stripComments(fs.readFileSync(path.join(here, "build-release.mjs"), "utf8"));
  assert.match(releaseCode, /\bcollectBuildAppTools\s*\(/, "release.mjs finishBuildApp must call collectBuildAppTools");
  assert.match(buildReleaseCode, /\bresolveSignOnlyTools\s*\(/, "build-release.mjs signOnly must call resolveSignOnlyTools");
  // CodeRight, 22 December 2026: signed and notarized, then refused, because only the gate's folder had the web files.
  assert.match(releaseCode, /async function finishBuildApp\([^)]*\) \{\s*assertNoWebBundleMocksInFrontend\("built", \{ required: true \}\)/, "build-app scans the web files it built");
  assert.match(releaseCode, /"post-package", \{ required: !opts\.dryRun && !signStored \}/, "the sign half does not need them in its checkout");
});
