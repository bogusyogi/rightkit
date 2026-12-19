// The two halves: build-app (a gate step) writes the unsigned app; package (outside the gate) signs what the gate stored and seals it
// with a producer binding. Nothing here compiles or signs.
import test from "node:test";
import assert from "node:assert/strict";
import childProcess from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { gateAdmissionRecord, gateAdmissionRefusal, producerFilesOf, readGateStored } from "./gate-release-admission.mjs";
import { HalfRefusal, assertBuildAppInGateStep, assertPackageOutsideGate, collectPayload, denormalizeTree, isRecipeTarget, normalizeTree, readStoredAppReceipt, writeStoredAppReceipt } from "./sign-half.mjs";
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

test("the CLI routes build-app to the build half with --build-app, and package/build/release stay one script that decides the half from the target", () => {
  const cli = fs.readFileSync(path.join(here, "cli", "right-release.mjs"), "utf8");
  assert.match(cli, /first === "build-app"\) \{[^}]*run\("build-release\.mjs", \["--build-app", \.\.\.args\.slice\(1\)\]\)/s);
  assert.match(cli, /\["package", "build-release\.mjs"\]/);
  assert.equal(isRecipeTarget("mac", { macPackage: {} }), true);
  assert.equal(isRecipeTarget("mac", { prePackage: { cmd: "x" } }), false, "a hand-written target keeps its flow");
  assert.equal(isRecipeTarget("android", { macPackage: {} }), false);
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
  for (const [bad, pattern] of [[{ ...back, commit: "short" }, /full 40-hex/], [{ ...back, platform: "linux" }, /not mac or win/], [{ ...back, payload: [] }, /lists no payload/], [{ ...back, payload: [{ role: "sidecar", store: "a", restoreTo: "a" }] }, /no app or exe root/], [{ ...back, payload: [...back.payload, { ...back.payload[0] }] }, /twice/], [{ ...back, payload: [{ role: "app", store: "/abs", restoreTo: "a" }] }, /relative paths/]]) {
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

test("the sign half never seals commit-qualified: an empty reply is refused there, and only a target not split yet still gets that record", () => {
  const { readStored } = storedReply({ workspaces: { app: { not_stored: [], stored: [] } } });
  const stored = readStored({ commit: COMMIT, to: "compile", requireOutputs: false, repo: os.tmpdir() });
  // Windows and hand-written targets are not split yet and still store nothing: they keep the record until they are split.
  assert.equal(gateAdmissionRecord({ commit: COMMIT, stored, to: "compile", allowEmptyOutputs: true })?.binding, "commit-qualified");
  for (const file of ["build-release.mjs", "release.mjs", "sign-half.mjs", "stored-app-input.mjs"]) {
    assert.doesNotMatch(fs.readFileSync(path.join(here, file), "utf8"), /binding:\s*["']commit-qualified["']/, `${file} writes no commit-qualified binding`);
  }
  const buildRelease = fs.readFileSync(path.join(here, "build-release.mjs"), "utf8");
  assert.match(buildRelease, /gateAdmissionRecord\(\{ commit, stored: storedApp\.stored, to: "compile", allowEmptyOutputs: true \}\)/, "the sign half seals from the very reply it took the app from");
  assert.match(buildRelease, /signOnly && gateAdmission\?\.binding !== "producer"/);
});

test("the sign half never runs the build: the worker restores the stored app where it used to run prePackage", () => {
  const worker = fs.readFileSync(path.join(here, "release.mjs"), "utf8");
  assert.match(worker, /if \(signStored\) restoreStoredApp\(storedInput\);\s+(?:\/\/[^\n]*\n\s+)?else if \(!opts\.buildApp && !opts\.dryRun && isRecipeTarget\([^\n]*\) fail\([^\n]*\n\s+else await runCommand\(target\.prePackage, root\);/);
  assert.match(worker, /if \(opts\.buildApp\) \{[^}]*await finishBuildApp\(\{ sidecarPlan, externalPlan \}\);[^}]*process\.exit\(0\);\s+\}\s+if \(runMacPhase\("sign"\)\)/s, "the build half stops before the first signing action");
  assert.match(worker, /skipChecks: opts\.skipChecks \|\| signStored/);
  assert.match(worker, /recordedClosure: \{ treeText: denormalizeTree/);
});
