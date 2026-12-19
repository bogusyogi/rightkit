// bogusyogi/orthic#36 RK-03 PR 5: an app's sealed release is bound to what the gate stored for its commit, and the upload asks the gate again.
// The gate is a stand-in function here (the reader takes `spawn`); no process is started, nothing is compiled. Every refusal is named, and the
// positive case is the control that shows the refusals are not a blanket.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { GATE_COMMIT } from "./gate/gate-pin.mjs";
import { gateAdmissionRecord, gateAdmissionRefusal, readGateStored } from "./gate-release-admission.mjs";
import { MANAGED_ARTIFACT_SLACK_MS, beginArtifactLease, managedArtifactCandidate, readArtifactMarker, markerPath } from "./artifact-storage.mjs";

const COMMIT = "a".repeat(40); const OTHER = "b".repeat(40);
const D1 = "1".repeat(64); const D2 = "2".repeat(64); const D3 = "3".repeat(64);
const FOLDER = path.resolve(os.tmpdir(), "gate-store", "step-key");
const reply = (over = {}) => ({ build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass", class_a: "pass", commit: COMMIT, to: "package", workspaces: { app: { not_stored: [], stored: [
  { step: "package", class: "package", folder: FOLDER, sha256: { "setup.exe": D1, "setup.exe.sig": D2 } }] } }, ...over });
// `gate version` is the pin check made before `gate stored` (the door's own); it is answered here and not counted among the calls.
const standIn = (stdout, status = 0, calls = [], commit = GATE_COMMIT) => (file, argv, options) => { if (argv[0] === "version") return { status: 0, stdout: `simple-gate 0.6.5 ${commit}\n`, stderr: "" }; calls.push({ file, argv, cwd: options.cwd }); return { status, stdout: typeof stdout === "string" ? stdout : JSON.stringify(stdout) }; };
const readFile = () => Buffer.from("gate");
const reader = (stdout, status = 0, pinned = GATE_COMMIT) => { const calls = []; return { calls, read: ({ commit }) => readGateStored({ commit, repo: os.tmpdir(), managedGate: () => ({ gate: "gate" }), readFile, spawn: standIn(stdout, status, calls, pinned) }) }; };
const recordOf = (r) => gateAdmissionRecord({ commit: COMMIT, stored: readGateStored({ commit: COMMIT, repo: os.tmpdir(), managedGate: () => ({ gate: "gate" }), readFile, spawn: standIn(r) }) });

test("the record names the commit, the stage and every stored file with its digest, in a fixed order; a reply that is not a clean pass gives none", () => {
  const rec = recordOf(reply());
  assert.deepEqual(rec, { commit: COMMIT, to: "package", build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass", entries: [{ workspace: "app", step: "package", rel: "setup.exe", sha256: D1 }, { workspace: "app", step: "package", rel: "setup.exe.sig", sha256: D2 }] });
  assert.equal(recordOf(reply({ class_a: "fail" })), null, "Class A not pass");
  assert.equal(recordOf(reply({ workspaces: { app: { not_stored: [], stored: [] } } })), null, "nothing stored (the HeardRight reply today)");
  assert.equal(recordOf(reply({ workspaces: { app: { not_stored: ["package"], stored: [] } } })), null, "an output not kept");
  assert.equal(gateAdmissionRecord({ commit: COMMIT, stored: { ok: false, early: true, problems: ["x"], entries: [] } }), null, "no gate");
});

test("the reader asks the gate once, for `stored` only, in the repository, and reports a gate that is absent as an early refusal", () => {
  const r = reader(reply());
  const got = r.read({ commit: COMMIT });
  assert.equal(got.ok, true);
  assert.equal(r.calls.length, 1);
  assert.deepEqual(r.calls[0].argv, ["stored", path.resolve(os.tmpdir()), "--commit", COMMIT, "--to", "package"]);
  assert.equal(r.calls[0].cwd, path.resolve(os.tmpdir()));
  // A gate in the RustRight folder that is not the pinned one is never asked `stored`.
  const other = reader(reply(), 0, `${GATE_COMMIT} with changes not committed`);
  const wrong = other.read({ commit: COMMIT });
  assert.equal(wrong.ok, false); assert.equal(wrong.early, true); assert.match(wrong.problems.join(" | "), /not the pinned one: the installed gate is ".*with changes not committed", the door needs /);
  assert.equal(other.calls.length, 0, "`gate stored` was asked of a gate that is not the pinned one");
  const none = readGateStored({ commit: COMMIT, repo: os.tmpdir(), managedGate: () => ({ gate: null, problem: "the managed gate is not installed on this host" }), spawn: () => { throw new Error("must not start a process"); } });
  assert.equal(none.ok, false); assert.equal(none.early, true); assert.match(none.problems.join(" | "), /managed gate is not installed on this host/);
  assert.match(readGateStored({ commit: "HEAD", managedGate: () => ({ gate: "gate" }), spawn: () => { throw new Error("must not start a process"); } }).problems.join(" | "), /40-hex commit id/);
});

test("the upload gate: a manifest without gateAdmission, for another commit, or for another stage is refused before the gate is asked", () => {
  const sealed = recordOf(reply());
  const never = () => { throw new Error("the gate must not be asked"); };
  assert.match(gateAdmissionRefusal({ gateAdmission: undefined, commit: COMMIT, readStored: never }), /carries no gateAdmission/);
  assert.match(gateAdmissionRefusal({ gateAdmission: null, commit: COMMIT, readStored: never }), /carries no gateAdmission/);
  assert.match(gateAdmissionRefusal({ gateAdmission: sealed, commit: OTHER, readStored: never }), /is for commit "a{40}", the checkout is at b{40}/);
  assert.match(gateAdmissionRefusal({ gateAdmission: { ...sealed, to: "build" }, commit: COMMIT, readStored: never }), /for stage "build", not "package"/);
  assert.match(gateAdmissionRefusal({ gateAdmission: { ...sealed, entries: [] }, commit: COMMIT, readStored: never }), /lists no stored entry/);
  assert.match(gateAdmissionRefusal({ gateAdmission: { ...sealed, entries: [{ workspace: "app", step: "package", rel: "setup.exe", sha256: "short" }] }, commit: COMMIT, readStored: never }), /not \{ workspace, step, rel, sha256/);
});

test("the upload gate: the fresh reply must be a clean pass with exactly the sealed entries", () => {
  const sealed = recordOf(reply());
  const ask = (fresh, status = 0) => { const r = reader(fresh, status); const out = gateAdmissionRefusal({ gateAdmission: sealed, commit: COMMIT, readStored: r.read }); return { out, calls: r.calls }; };
  const ok = ask(reply());
  assert.equal(ok.out, null, "positive control: the same entries admit");
  assert.equal(ok.calls.length, 1, "exactly one gate start");
  assert.equal(ok.calls[0].argv[0], "stored");
  const changed = ask(reply({ workspaces: { app: { not_stored: [], stored: [{ step: "package", class: "package", folder: FOLDER, sha256: { "setup.exe": D3, "setup.exe.sig": D2 } }] } } }));
  assert.match(changed.out, /changed digest: app\/package\/setup\.exe[^,;]*;/);
  const gone = ask(reply({ workspaces: { app: { not_stored: [], stored: [{ step: "package", class: "package", folder: FOLDER, sha256: { "setup.exe": D1 } }] } } }));
  assert.match(gone.out, /no longer stored: app\/package\/setup\.exe\.sig/);
  const added = ask(reply({ workspaces: { app: { not_stored: [], stored: [{ step: "package", class: "package", folder: FOLDER, sha256: { "setup.exe": D1, "setup.exe.sig": D2, "extra.bin": D3 } }] } } }));
  assert.match(added.out, /newly stored: app\/package\/extra\.bin/);
  assert.match(ask(reply({ class_a: "fail" }), 1).out, /does not report the stored output of a{40} now.*Class A for a{40} is "fail"/);
  assert.match(ask(reply({ commit: OTHER })).out, /answered for commit "b{40}"/);
  assert.match(ask("not json").out, /no JSON document/);
  assert.match(ask(reply({ workspaces: { app: { not_stored: [], stored: [] } } })).out, /lists no stored output at all/);
});

test("a same-named file in the managed artifact folder is sealed only when this build wrote it", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-managed-artifact-"));
  try {
    const file = path.join(dir, "App_1.0.0_x64-setup.exe"); fs.writeFileSync(file, "an earlier build's bytes");
    const since = Date.now();
    const old = new Date(since - 60 * 60 * 1000);
    fs.utimesSync(file, old, old);
    assert.throws(() => managedArtifactCandidate({ managedDir: dir, file: "src-tauri/target/release/bundle/App_1.0.0_x64-setup.exe", since }), /stale artifact .*App_1\.0\.0_x64-setup\.exe.*3600 s before this build began/);
    const fresh = new Date(since + 1000); fs.utimesSync(file, fresh, fresh);
    assert.equal(managedArtifactCandidate({ managedDir: dir, file: "App_1.0.0_x64-setup.exe", since }), file, "this build's own output is taken");
    const near = new Date(since - MANAGED_ARTIFACT_SLACK_MS + 500); fs.utimesSync(file, near, near);
    assert.equal(managedArtifactCandidate({ managedDir: dir, file: "App_1.0.0_x64-setup.exe", since }), file, "inside the clock slack");
    assert.equal(managedArtifactCandidate({ managedDir: dir, file: "absent.exe", since }), null, "no such file: the local path stands");
    assert.equal(managedArtifactCandidate({ managedDir: dir, file: "App_1.0.0_x64-setup.exe", since: null }), null, "a build that cannot say when it began takes nothing from the folder");
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("the wiring: the upload gate asks after the commit check and before the config, the seal carries the record, and the basename fallback is the dated one", () => {
  const src = (rel) => fs.readFileSync(new URL(rel, import.meta.url), "utf8");
  const gate = src("./github-upload-gate.mjs");
  const commitAt = gate.indexOf("sealed release was built from a different commit than the current checkout");
  const askAt = gate.indexOf("gateAdmissionRefusal({ gateAdmission: sealed.manifest.gateAdmission, commit: candidateCommit,");
  assert.ok(commitAt > 0 && askAt > commitAt && askAt < gate.indexOf("importReleaseConfig(configPath"), "gateAdmissionRefusal sits after the commit check and before the release config is read");
  assert.match(gate, /throw new Error\(`gate admission refused: \$\{admissionRefusal\}`\)/);
  const release = src("./build-release.mjs");
  assert.match(release, /\.\.\.\(gateAdmission \? \{ gateAdmission \} : \{\}\),\n\s+tools: toolVersions,/, "the manifest carries gateAdmission");
  assert.match(release, /: gateAdmissionRecord\(\{ commit, stored: readGateStored\(\{ commit, repo: repoRoot \}\) \}\);\n\s+if \(signOnly && gateAdmission\?\.binding !== "producer"\) fail\([^\n]*\n\s+sealRelease\(\{ gateAdmission,/);
  assert.match(release, /\? gateAdmissionRecord\(\{ commit, stored: storedApp\.stored, /, "the sign half seals with the reply it took the app from, not a second one");
  assert.doesNotMatch(release, /const managedCandidate = path\.join\(managed, path\.basename\(file\)\);/, "the undated basename fallback is gone");
  assert.match(release, /managedArtifactCandidate\(\{ managedDir: managed, file, since \}\)/);
});

test("a resumed build keeps its first lease's createdAt, so the artifact its earlier process wrote is not stale; a fresh build starts a new one", () => {
  // macOS exposes /var via a link. A managed storage root must be physical.
  const root = fs.mkdtempSync(path.join(fs.realpathSync.native(os.tmpdir()), "lease-"));
  try {
    const base = { app: "app", version: "1.0.0", managedRoot: root, log: () => {}, processIdentity: () => ({}) };
    const first = beginArtifactLease({ ...base, now: 1_000_000 });
    assert.equal(first.createdAt, 1_000_000);
    const resumed = beginArtifactLease({ ...base, now: 9_000_000, keepCreatedAt: true });
    assert.equal(resumed.createdAt, 1_000_000, "the resume keeps the first lease's start");
    assert.equal(readArtifactMarker(markerPath({ app: "app", version: "1.0.0", managedRoot: root })).createdAt, 1_000_000);
    assert.equal(beginArtifactLease({ ...base, now: 9_500_000 }).createdAt, 9_500_000, "a build that is not a resume dates itself");
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
});

test("S23 (OD-10): the build.json and test.json digests of `gate stored` are read and recorded; a missing digest or tests_status other than pass gives no record", () => {
  const rec = recordOf(reply());
  assert.deepEqual([rec.build_digest, rec.test_digest, rec.tests_status], ["b".repeat(64), "c".repeat(64), "pass"]);
  for (const over of [{ tests_status: "fail" }, { tests_status: "pending" }, { tests_status: undefined }, { build_digest: undefined }, { test_digest: "short" }]) {
    assert.equal(recordOf(reply(over)), null, JSON.stringify(over));
  }
  const got = reader(reply({ tests_status: "fail" }), 2).read({ commit: COMMIT });
  assert.equal(got.ok, false);
  assert.match(got.problems.join(" | "), /tests_status for a{40} is "fail", not "pass"/);
  // Preflight alone proves no build, so it needs no digests.
  const light = readGateStored({ commit: COMMIT, to: "preflight", requireOutputs: false, repo: os.tmpdir(), managedGate: () => ({ gate: "gate" }), readFile, spawn: standIn({ class_a: "pass", commit: COMMIT, to: "preflight", workspaces: { app: { stored: [], not_stored: [] } } }) });
  assert.equal(light.ok, true, light.problems.join(" | "));
});

test("S23: a stage `build` or `compile` in the reply satisfies a compile admission; the sealed digests must still be the gate's", () => {
  const ask = (answer) => readGateStored({ commit: COMMIT, to: "compile", requireOutputs: false, repo: os.tmpdir(), managedGate: () => ({ gate: "gate" }), readFile, spawn: standIn(answer) });
  for (const to of ["build", "compile", "package"]) assert.equal(ask(reply({ to })).ok, true, to);
  assert.equal(ask(reply({ to: "preflight" })).ok, false);
  const sealed = recordOf(reply());
  const fresh = (over) => () => readGateStored({ commit: COMMIT, repo: os.tmpdir(), managedGate: () => ({ gate: "gate" }), readFile, spawn: standIn(reply(over)) });
  assert.equal(gateAdmissionRefusal({ gateAdmission: sealed, commit: COMMIT, readStored: fresh({}) }), null);
  assert.match(gateAdmissionRefusal({ gateAdmission: sealed, commit: COMMIT, readStored: fresh({ build_digest: "d".repeat(64) }) }), /build_digest .* not the one the release was sealed against/);
  assert.match(gateAdmissionRefusal({ gateAdmission: sealed, commit: COMMIT, readStored: fresh({ test_digest: "d".repeat(64) }) }), /test_digest .* not the one the release was sealed against/);
  assert.match(gateAdmissionRefusal({ gateAdmission: { ...sealed, tests_status: "fail" }, commit: COMMIT, readStored: fresh({}) }), /tests_status "fail"/);
  // A seal made before 0.6.0 carries no digests and is still judged by its entries.
  const { build_digest, test_digest, tests_status, ...legacy } = sealed;
  assert.equal(gateAdmissionRefusal({ gateAdmission: legacy, commit: COMMIT, readStored: fresh({}) }), null);
});
