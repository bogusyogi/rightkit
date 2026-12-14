// bogusyogi/orthic#36 RK-03: after the gate's run passes, the sealed app release gets its gateAdmission from `gate stored`, and the upload admits it.
// The gate is a stand-in handed in through the managedGate and spawn parameters (never RK_GATE); no process starts, nothing is compiled.
// Every refusal has a positive control beside it, so a refusal is not a blanket.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { GATE_COMMIT } from "./gate/gate-pin.mjs";
import { runGoDoor } from "./gate/go-door.mjs";
import { gateAdmissionRefusal, readGateStored } from "./gate-release-admission.mjs";
import { fillGateAdmission, unfilledSealedReleases } from "./gate-admission-fill.mjs";
import { verifySealedRelease } from "./release-state.mjs";
import { LEGACY_RELEASES_ENV } from "./rightkit-registry-resolver.mjs";

const COMMIT = "a".repeat(40); const OTHER = "b".repeat(40);
const D1 = createHash("sha256").update("installer bytes").digest("hex"); const D2 = "2".repeat(64); const D3 = "3".repeat(64);
const FOLDER = path.resolve(os.tmpdir(), "gate-store", "step-key");
const RELEASE_ID = "app-1.0.0-aaaaaaaa";
process.env[LEGACY_RELEASES_ENV] = RELEASE_ID;

const reply = (over = {}) => ({ class_a: "pass", commit: COMMIT, to: "package", workspaces: { app: { not_stored: [], stored: [
  { step: "package", class: "package", folder: FOLDER, sha256: { "setup.exe": D1, "setup.exe.sig": D2 } }] } }, ...over });
const withDigest = (digest) => reply({ workspaces: { app: { not_stored: [], stored: [{ step: "package", class: "package", folder: FOLDER, sha256: { "setup.exe": digest, "setup.exe.sig": D2 } }] } } });
const EXPECTED = { commit: COMMIT, to: "package", entries: [{ workspace: "app", step: "package", rel: "setup.exe", sha256: D1 }, { workspace: "app", step: "package", rel: "setup.exe.sig", sha256: D2 }] };

// The gate stand-in: `gate version` answers the pin (not counted); everything else is counted and answered with `stdout`.
const standIn = (stdout, status = 0, calls = []) => (file, argv, options) => {
  if (argv[0] === "version") return { status: 0, stdout: `simple-gate 0.5.0 ${GATE_COMMIT}\n`, stderr: "" };
  calls.push({ file, argv, cwd: options?.cwd });
  return { status, stdout: typeof stdout === "string" ? stdout : JSON.stringify(stdout) };
};
const readFile = () => Buffer.from("gate");
const reader = (stdout, status = 0) => {
  const calls = [];
  const spawn = standIn(stdout, status, calls);
  return { calls, read: ({ commit, repo }) => readGateStored({ commit, repo, managedGate: () => ({ gate: "gate" }), readFile, spawn }) };
};

// A repository folder with one sealed release (one real file, the manifest the build writes minus gateAdmission).
function sealedRepo({ commit = COMMIT, gateAdmission } = {}) {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "fill-"));
  const sealedDir = path.join(repo, ".right-release", "sealed", RELEASE_ID, "windows");
  fs.mkdirSync(sealedDir, { recursive: true });
  const bytes = Buffer.from("installer bytes");
  fs.writeFileSync(path.join(sealedDir, "setup.exe"), bytes);
  const manifest = { schema: 1, releaseId: RELEASE_ID, app: "app", version: "1.0.0", commit, platform: "win", files: [{ role: "installer", name: "setup.exe", sha256: createHash("sha256").update(bytes).digest("hex"), sizeBytes: bytes.length }], ...(gateAdmission ? { gateAdmission } : {}), checkpoints: ["preflight_complete", "sealed"] };
  const manifestPath = path.join(sealedDir, "release-manifest.json");
  fs.writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
  return { repo, sealedDir, manifestPath, manifest, text: () => fs.readFileSync(manifestPath, "utf8"), read: () => JSON.parse(fs.readFileSync(manifestPath, "utf8")), done: () => fs.rmSync(repo, { recursive: true, force: true }) };
}

test("a passing gate run: `gate stored` is asked once and its record is written into the sealed manifest, the sealed files untouched", () => {
  const s = sealedRepo();
  try {
    assert.equal(s.read().gateAdmission, undefined);
    const r = reader(reply());
    const got = fillGateAdmission({ repo: s.repo, commit: COMMIT, readStored: r.read });
    assert.deepEqual(got, { filled: [s.sealedDir], problems: [] });
    assert.equal(r.calls.length, 1, "exactly one gate start");
    assert.deepEqual(r.calls[0].argv, ["stored", path.resolve(s.repo), "--commit", COMMIT, "--to", "package"]);
    assert.deepEqual(s.read().gateAdmission, EXPECTED);
    assert.deepEqual({ ...s.read(), gateAdmission: undefined }, { ...s.manifest, gateAdmission: undefined }, "nothing else in the manifest changed");
    assert.equal(fs.readFileSync(path.join(s.sealedDir, "setup.exe"), "utf8"), "installer bytes");
    assert.doesNotThrow(() => verifySealedRelease(s.sealedDir), "the filled seal still verifies");
    assert.equal(fs.readdirSync(s.sealedDir).filter((n) => n.includes(".tmp-")).length, 0, "no temporary file is left");
  } finally { s.done(); }
});

test("the filled manifest is admitted by the upload gate's check, and a tampered digest or a missing or different stored record is refused", () => {
  const s = sealedRepo();
  try {
    fillGateAdmission({ repo: s.repo, commit: COMMIT, readStored: reader(reply()).read });
    const filled = s.read().gateAdmission;
    // The upload (github-upload-gate.mjs) hands `readStored({ commit, repo })` to this check with the manifest's own gateAdmission.
    const ask = (gateAdmission, fresh, status = 0) => { const r = reader(fresh, status); return { out: gateAdmissionRefusal({ gateAdmission, commit: COMMIT, readStored: ({ commit }) => r.read({ commit, repo: s.repo }) }), calls: r.calls }; };
    const ok = ask(filled, reply());
    assert.equal(ok.out, null, "positive control: the record the fill wrote admits against the same stored output");
    assert.equal(ok.calls.length, 1, "the upload asks the gate once");
    // A manifest edited after the fill: a digest changed.
    const edited = { ...filled, entries: filled.entries.map((e) => (e.rel === "setup.exe" ? { ...e, sha256: D3 } : e)) };
    assert.match(ask(edited, reply()).out, /changed digest: app\/package\/setup\.exe/);
    // The gate's store changed after the fill.
    assert.match(ask(filled, withDigest(D3)).out, /changed digest: app\/package\/setup\.exe/);
    // No stored record any more, or a failing one.
    assert.match(ask(filled, reply({ workspaces: { app: { not_stored: [], stored: [] } } })).out, /lists no stored output at all/);
    assert.match(ask(filled, reply({ workspaces: { app: { not_stored: ["package"], stored: [] } } })).out, /keeps no output for step\(s\) package/);
    assert.match(ask(filled, reply({ class_a: "fail" }), 1).out, /Class A for a{40} is "fail"/);
    // Sealed bytes the gate did not store are refused, though the record restates the stored entries.
    const foreign = [{ ...s.manifest.files[0], sha256: D3 }];
    assert.match(gateAdmissionRefusal({ gateAdmission: filled, commit: COMMIT, readStored: ({ commit }) => reader(reply()).read({ commit, repo: s.repo }), files: foreign }), /not output the gate stored/);
    assert.equal(gateAdmissionRefusal({ gateAdmission: filled, commit: COMMIT, readStored: ({ commit }) => reader(reply()).read({ commit, repo: s.repo }), files: s.manifest.files }), null, "the sealed installer is a stored digest");
    // The manifest as the seal leaves it (no record): refused before the gate is asked.
    const never = () => { throw new Error("the gate must not be asked"); };
    assert.match(gateAdmissionRefusal({ gateAdmission: s.manifest.gateAdmission, commit: COMMIT, readStored: never }), /carries no gateAdmission.*admit-seal/);
  } finally { s.done(); }
});

test("a gate that did not pass leaves the manifest as it was: no gateAdmission, the reason named", () => {
  const cases = [
    ["Class A not pass", reader(reply({ class_a: "fail" }), 1), /gate admission not written: .*Class A for a{40} is "fail"/],
    ["nothing stored", reader(reply({ workspaces: { app: { not_stored: [], stored: [] } } })), /lists no stored output at all/],
    ["an output not kept", reader(reply({ workspaces: { app: { not_stored: ["package"], stored: [] } } })), /keeps no output for step\(s\) package/],
    ["answer for another commit", reader(reply({ commit: OTHER })), /answered for commit "b{40}"/],
    ["no JSON", reader("not json"), /no JSON document/],
  ];
  for (const [name, r, expected] of cases) {
    const s = sealedRepo();
    try {
      const before = s.text();
      const got = fillGateAdmission({ repo: s.repo, commit: COMMIT, readStored: r.read });
      assert.deepEqual(got.filled, [], name);
      assert.match(got.problems.join(" | "), expected, name);
      assert.equal(s.text(), before, `${name}: the manifest bytes are unchanged`);
      assert.equal(s.read().gateAdmission, undefined, name);
    } finally { s.done(); }
  }
  // No managed gate on the host at all: nothing is started and nothing is written.
  const s = sealedRepo();
  try {
    const got = fillGateAdmission({ repo: s.repo, commit: COMMIT, readStored: ({ commit, repo }) => readGateStored({ commit, repo, managedGate: () => ({ gate: null, problem: "the managed gate is not installed on this host" }), spawn: () => { throw new Error("must not start a process"); } }) });
    assert.deepEqual(got.filled, []);
    assert.match(got.problems.join(" | "), /managed gate is not installed/);
    assert.equal(s.read().gateAdmission, undefined);
  } finally { s.done(); }
});

test("the gate is asked only when a sealed release of this commit lacks a record: not for one that has it, not for another commit, not with no seal", () => {
  const filled = sealedRepo({ gateAdmission: EXPECTED });
  const other = sealedRepo({ commit: OTHER });
  const bare = fs.mkdtempSync(path.join(os.tmpdir(), "fill-bare-"));
  try {
    const never = () => { throw new Error("the gate must not be asked"); };
    for (const repo of [filled.repo, other.repo, bare]) assert.deepEqual(fillGateAdmission({ repo, commit: COMMIT, readStored: never }), { filled: [], problems: [] });
    assert.equal(unfilledSealedReleases({ repo: other.repo, commit: null }).length, 1, "any commit when null");
    assert.deepEqual(filled.read().gateAdmission, EXPECTED, "an existing record is not rewritten");
    assert.match(fillGateAdmission({ repo: bare, commit: "HEAD", readStored: never }).problems.join(" "), /40-hex commit id/);
  } finally { filled.done(); other.done(); fs.rmSync(bare, { recursive: true, force: true }); }
});

test("a seal whose files no longer match their hashes is not given a record", () => {
  const s = sealedRepo();
  try {
    fs.writeFileSync(path.join(s.sealedDir, "setup.exe"), "other bytes!!!!!");
    const before = s.text();
    const got = fillGateAdmission({ repo: s.repo, commit: COMMIT, readStored: reader(reply()).read });
    assert.deepEqual(got.filled, []);
    assert.match(got.problems.join(" | "), /sealed file (hash|size) mismatch: setup\.exe/);
    assert.equal(s.text(), before);
  } finally { s.done(); }
});

// The door: a stand-in gate answers `version`, `run` (the requested stage) and `stored`.
const pass = (to) => ({ status: 0, stdout: { status: "pass", to, commit: COMMIT, class_a: {
  status: "pass", counts: { total: 1, cached: 1, ran: 0, failed: 0, skipped: 0 }, checks: [{ id: "standard", status: "cached" }],
} } });
const doorIo = (repo, { run = pass("build"), stored = reply(), storedStatus = 0 } = {}) => {
  const calls = [];
  const lines = []; const errors = [];
  const spawn = (cmd, argv, opts) => {
    if (cmd === "git") { calls.push([cmd, ...argv]); return { status: 0, stdout: `${COMMIT}\n` }; }
    if (argv[0] === "version") return { status: 0, stdout: `simple-gate 0.5.0 ${GATE_COMMIT}\n`, stderr: "" };
    calls.push([cmd, ...argv]);
    if (argv[0] === "run") return { status: run.status, stdout: JSON.stringify(run.stdout), stderr: "" };
    if (argv[0] === "stored") return { status: storedStatus, stdout: JSON.stringify(stored), stderr: "" };
    return { status: 2, stdout: "", stderr: "" };
  };
  return { calls, lines, errors, options: { cwd: repo, env: { PATH: "" }, platform: "win32", spawn, exists: () => true, readFile: () => Buffer.from("gate"), managedGate: () => ({ gate: "/opt/gate/gate" }), out: (l) => lines.push(l), err: (l) => errors.push(l) } };
};

test("the door: after the gate's run passes it asks `gate stored` once and writes gateAdmission; a failed run asks nothing and writes nothing", () => {
  const s = sealedRepo();
  try {
    const failed = doorIo(s.repo, { run: { status: 1, stdout: { status: "class-a-failed", class_a: { checks: [{ id: "x", status: "fail" }] } } } });
    assert.equal(runGoDoor(["--to", "compile", "--commit", COMMIT], failed.options), 1);
    assert.equal(failed.calls.filter((c) => c[1] === "stored").length, 0, "the gate was not asked what it stored");
    assert.equal(s.read().gateAdmission, undefined, "gate failure leaves no gateAdmission");

    for (const name of ["preflight", "check"]) {
      const light = doorIo(s.repo, { run: pass("check") });
      assert.equal(runGoDoor(["--to", name, "--commit", COMMIT], light.options), 0);
      assert.deepEqual(light.calls.map((c) => c[1]), ["run"]);
      assert.equal(s.read().gateAdmission, undefined);
    }

    const passed = doorIo(s.repo);
    assert.equal(runGoDoor(["--to", "compile", "--commit", COMMIT], passed.options), 0);
    assert.equal(passed.calls.filter((c) => c[1] === "stored").length, 1, "asked once");
    assert.deepEqual(passed.calls.find((c) => c[1] === "stored").slice(2), [path.resolve(s.repo), "--commit", COMMIT, "--to", "package"]);
    assert.deepEqual(s.read().gateAdmission, EXPECTED);
    assert.ok(passed.lines.some((l) => /gateAdmission written for a{40}/.test(l)));
    assert.deepEqual(passed.errors, []);

    // Already filled: a later pass asks nothing more.
    const again = doorIo(s.repo);
    assert.equal(runGoDoor(["--to", "compile", "--commit", COMMIT], again.options), 0);
    assert.equal(again.calls.filter((c) => c[1] === "stored").length, 0);
  } finally { s.done(); }
});

test("the door: a pass whose `gate stored` is not clean keeps its exit 0, writes no record and tells why; a repository with no seal starts nothing extra", () => {
  const s = sealedRepo();
  const bare = fs.mkdtempSync(path.join(os.tmpdir(), "fill-bare-"));
  try {
    const d = doorIo(s.repo, { stored: reply({ workspaces: { app: { not_stored: ["package"], stored: [] } } }) });
    assert.equal(runGoDoor(["--to", "compile", "--commit", COMMIT], d.options), 0);
    assert.equal(s.read().gateAdmission, undefined);
    assert.match(d.errors.join(" | "), /gate admission not written: .*keeps no output for step\(s\) package/);
    const plain = doorIo(bare);
    assert.equal(runGoDoor(["--to", "compile", "--commit", COMMIT], plain.options), 0);
    assert.deepEqual(plain.calls.map((c) => c[1]), ["run"], "only the gate's own run: no git, no stored");
  } finally { s.done(); fs.rmSync(bare, { recursive: true, force: true }); }
});

test("wiring: the upload gate checks the manifest's gateAdmission, the CLI has admit-seal, and this file is in the package's test list and a gate.json check", () => {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const upload = fs.readFileSync(path.join(here, "github-upload-gate.mjs"), "utf8");
  assert.match(upload, /gateAdmissionRefusal\(\{ gateAdmission: sealed\.manifest\.gateAdmission, commit: candidateCommit/);
  assert.match(fs.readFileSync(path.join(here, "cli", "right-release.mjs"), "utf8"), /\["admit-seal", "gate-admission-fill\.mjs"\]/);
  const pkg = JSON.parse(fs.readFileSync(path.join(here, "package.json"), "utf8"));
  assert.ok(pkg.scripts.test.split(/\s+/).includes("gate-admission-fill.test.mjs"));
  const gate = JSON.parse(fs.readFileSync(path.join(here, "..", "..", "gate.json"), "utf8"));
  assert.ok(gate.checks.some((c) => c.id === "standard" && c.standard === true && !("cmd" in c)), "the floor supplies its own command");
  const check = gate.checks.find((c) => c.cmd?.includes("packages/release/gate-admission-fill.test.mjs"));
  assert.ok(check, "a Class A check runs this file");
  assert.ok(check.reads.includes("packages/release"));
});

test("a seal whose installer bytes are not any output the gate stored gets no record", () => {
  const s = sealedRepo();
  try {
    const got = fillGateAdmission({ repo: s.repo, commit: COMMIT, readStored: reader(withDigest(D3)).read });
    assert.deepEqual(got.filled, []);
    assert.match(got.problems.join(" | "), /sealed file\(s\) setup\.exe are not output the gate stored/);
    assert.equal(s.read().gateAdmission, undefined);
  } finally { s.done(); }
});
