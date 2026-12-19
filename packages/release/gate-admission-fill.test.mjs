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

const reply = (over = {}) => ({ build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass", class_a: "pass", commit: COMMIT, to: "package", workspaces: { app: { not_stored: [], stored: [
  { step: "package", class: "package", folder: FOLDER, sha256: { "setup.exe": D1, "setup.exe.sig": D2 } }] } }, ...over });
const withDigest = (digest) => reply({ workspaces: { app: { not_stored: [], stored: [{ step: "package", class: "package", folder: FOLDER, sha256: { "setup.exe": digest, "setup.exe.sig": D2 } }] } } });
const DIGESTS = { build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass" };
const EXPECTED = { commit: COMMIT, to: "package", ...DIGESTS, entries: [{ workspace: "app", step: "package", rel: "setup.exe", sha256: D1 }, { workspace: "app", step: "package", rel: "setup.exe.sig", sha256: D2 }] };

// The gate stand-in: `gate version` answers the pin (not counted); everything else is counted and answered with `stdout`.
const standIn = (stdout, status = 0, calls = []) => (file, argv, options) => {
  if (argv[0] === "version") return { status: 0, stdout: `simple-gate 0.6.5 ${GATE_COMMIT}\n`, stderr: "" };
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

// The door: a stand-in 0.6.0 gate answers `version`, `preflight`, `build` (detached) with `wait` and `status`, and `stored`.
const pass = (to) => ({ status: 0, stdout: { status: "pass", to, commit: COMMIT, class_a: {
  status: "pass", counts: { total: 1, cached: 1, ran: 0, failed: 0, skipped: 0 }, checks: [{ id: "standard", status: "cached" }],
} } });
const doorIo = (repo, { run = pass("build"), stored = reply(), storedStatus = 0 } = {}) => {
  const calls = [];
  const lines = []; const errors = [];
  const spawn = (cmd, argv, opts) => {
    if (cmd === "git") { calls.push([cmd, ...argv]); return { status: 0, stdout: `${COMMIT}\n` }; }
    if (argv[0] === "version") return { status: 0, stdout: `simple-gate 0.6.5 ${GATE_COMMIT}\n`, stderr: "" };
    calls.push([cmd, ...argv]);
    if (argv[0] === "preflight") return { status: run.status, stdout: JSON.stringify(run.stdout), stderr: "" };
    if (argv[0] === "build") return run.status === 0 ? { status: 0, stdout: JSON.stringify({ run_id: "r1", state: "running" }), stderr: "" } : { status: run.status, stdout: JSON.stringify(run.stdout), stderr: "" };
    if (argv[0] === "wait") return { status: 0, stdout: "", stderr: "" };
    if (argv[0] === "status") return { status: 0, stdout: JSON.stringify(run.stdout), stderr: "" };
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
      assert.deepEqual(light.calls.map((c) => c[1]), ["preflight"]);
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
    assert.deepEqual(plain.calls.map((c) => c[1]), ["build", "wait", "status"], "only the gate's own run: no git, no stored");
  } finally { s.done(); fs.rmSync(bare, { recursive: true, force: true }); }
});

test("wiring: the upload gate checks the manifest's gateAdmission, the CLI has admit-seal, and this file is in the package's test list and a .gate.toml check", () => {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const upload = fs.readFileSync(path.join(here, "github-upload-gate.mjs"), "utf8");
  assert.match(upload, /gateAdmissionRefusal\(\{ gateAdmission: sealed\.manifest\.gateAdmission, commit: candidateCommit/);
  assert.match(fs.readFileSync(path.join(here, "cli", "right-release.mjs"), "utf8"), /\["admit-seal", "gate-admission-fill\.mjs"\]/);
  const pkg = JSON.parse(fs.readFileSync(path.join(here, "package.json"), "utf8"));
  assert.ok(pkg.scripts.test.split(/\s+/).includes("gate-admission-fill.test.mjs"));
  const toml = fs.readFileSync(path.join(here, "..", "..", ".gate.toml"), "utf8");
  const blocks = toml.split(/^\[\[check\]\]\s*$/m).slice(1).map((b) => b.split(/^\[/m)[0]);
  const check = blocks.find((b) => b.includes("packages/release/gate-admission-fill.test.mjs"));
  assert.ok(check, "a Class A check runs this file");
  assert.match(check, /reads\s*=\s*\[[^\]]*"packages\/release"/);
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

function signedSealedRepo({ commit = COMMIT, gateAdmission, producer, final } = {}) {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "fill-signed-"));
  const sealedDir = path.join(repo, ".right-release", "sealed", RELEASE_ID, "macos");
  fs.mkdirSync(sealedDir, { recursive: true });
  const dmgBytes = Buffer.from("signed notarized dmg bytes");
  const sigBytes = Buffer.from("updater signature bytes");
  fs.writeFileSync(path.join(sealedDir, "HeardRight_0.1.264_universal.dmg"), dmgBytes);
  fs.writeFileSync(path.join(sealedDir, "HeardRight.app.tar.gz.sig"), sigBytes);
  const files = [
    { role: "installer", name: "HeardRight_0.1.264_universal.dmg", sha256: createHash("sha256").update(dmgBytes).digest("hex"), sizeBytes: dmgBytes.length },
    { role: "updater-signature", name: "HeardRight.app.tar.gz.sig", sha256: createHash("sha256").update(sigBytes).digest("hex"), sizeBytes: sigBytes.length },
  ];
  const manifest = {
    schema: 1,
    releaseId: RELEASE_ID,
    app: "heardright",
    version: "0.1.264",
    commit,
    platform: "mac",
    signing: {
      contract: "macos-developer-id-notarized-portable-v1",
      receipts: [
        { file: ".right-release/state/signing.json", sha256: "a".repeat(64) },
        { file: ".right-release/state/notarization.json", sha256: "b".repeat(64) },
      ],
    },
    files,
    ...(final ? { final } : {}),
    ...(producer ? { producer } : {}),
    ...(gateAdmission ? { gateAdmission } : {}),
    checkpoints: ["preflight_complete", "build_complete", "signed", "hardened", "sealed"],
  };
  const manifestPath = path.join(sealedDir, "release-manifest.json");
  fs.writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
  return { repo, sealedDir, manifestPath, manifest, text: () => fs.readFileSync(manifestPath, "utf8"), read: () => JSON.parse(fs.readFileSync(manifestPath, "utf8")), done: () => fs.rmSync(repo, { recursive: true, force: true }) };
}

const flexReader = (stdout, status = 0) => {
  const calls = [];
  const spawn = standIn(stdout, status, calls);
  return {
    calls,
    read: ({ commit, repo, to, requireOutputs }) => readGateStored({
      commit,
      repo,
      ...(to ? { to } : {}),
      ...(requireOutputs !== undefined ? { requireOutputs } : {}),
      managedGate: () => ({ gate: "gate" }),
      readFile,
      spawn,
    }),
  };
};

test("a commit with no stored output gets no gateAdmission from admit-seal: commit-qualified is never written (retargeted from P0-3)", () => {
  const s = signedSealedRepo();
  try {
    const noOutputsBuild = {
      class_a: "pass", build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass",
      commit: COMMIT,
      to: "build",
      workspaces: {
        "tauri-app-next": { not_stored: [], stored: [] },
        "tauri-app-next-qa-e2e": { not_stored: [], stored: [] },
      },
    };
    const before = s.text();
    const r = flexReader(noOutputsBuild);
    const got = fillGateAdmission({ repo: s.repo, commit: COMMIT, readStored: r.read });
    assert.deepEqual(got.filled, []);
    assert.match(got.problems.join("\n"), /lists no stored output/);
    assert.match(got.problems.join("\n"), /commit-qualified binding is no longer written/);
    assert.equal(r.calls.length, 1);
    assert.deepEqual(r.calls[0].argv, ["stored", path.resolve(s.repo), "--commit", COMMIT, "--to", "build"]);
    assert.equal(s.read().gateAdmission, undefined, "nothing was written into the seal");
    assert.equal(s.text(), before, "the sealed manifest is byte for byte what it was");
    assert.doesNotThrow(() => verifySealedRelease(s.sealedDir));
  } finally { s.done(); }
});

test("P0-3: a seal already on disk with a commit-qualified binding is still read at publication (old seals only; never written)", () => {
  const s = signedSealedRepo();
  try {
    const noOutputsBuild = {
      class_a: "pass", build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass",
      commit: COMMIT,
      to: "build",
      workspaces: {
        "tauri-app-next": { not_stored: [], stored: [] },
        "tauri-app-next-qa-e2e": { not_stored: [], stored: [] },
      },
    };
    // The record an earlier release wrote, put on disk by hand.
    const written = {
      ...s.read(),
      gateAdmission: { commit: COMMIT, to: "compile", binding: "commit-qualified", workspaces: ["tauri-app-next", "tauri-app-next-qa-e2e"], entries: [], ...DIGESTS },
      producer: { files: [] },
      final: { files: s.manifest.files },
    };
    assert.deepEqual(written.producer, { files: [] });
    assert.deepEqual(written.final, { files: s.manifest.files });

    // Upload/publish gate admits signed final artifacts against commit-qualified gate stored reply.
    const check = (fresh, status = 0, manifestOverride = written) => {
      const fr = flexReader(fresh, status);
      return {
        out: gateAdmissionRefusal({
          gateAdmission: manifestOverride.gateAdmission,
          commit: COMMIT,
          readStored: ({ commit, to, requireOutputs }) => fr.read({ commit, repo: s.repo, to, requireOutputs }),
          files: manifestOverride.files,
          manifest: manifestOverride,
        }),
        calls: fr.calls,
      };
    };
    assert.equal(check(noOutputsBuild).out, null, "positive control: signed commit-qualified seal admits");
    // Workspace dropped or added -> refused.
    assert.match(check({ ...noOutputsBuild, workspaces: { "tauri-app-next": { not_stored: [], stored: [] } } }).out, /no longer present: tauri-app-next-qa-e2e/);
    // Pending or failed step in not_stored -> refused.
    assert.match(check({ ...noOutputsBuild, workspaces: { "tauri-app-next": { not_stored: ["test:1"], stored: [] }, "tauri-app-next-qa-e2e": { not_stored: [], stored: [] } } }, 1).out, /keeps no output for step\(s\) test:1/);
    // Gate later starts storing producer outputs -> stale commit-qualified refused.
    assert.match(check({ ...noOutputsBuild, workspaces: { "tauri-app-next": { not_stored: [], stored: [{ step: "build", class: "build", folder: FOLDER, sha256: { "heardright_next_bin": D2 } }] }, "tauri-app-next-qa-e2e": { not_stored: [], stored: [] } } }).out, /commit-qualified admission is stale/);
    // Tampered final.files -> refused before calling gate.
    const tamperedFinal = { ...written, final: { files: [{ name: "evil.dmg", sha256: D3 }] } };
    const noCall = check(noOutputsBuild, 0, tamperedFinal);
    assert.match(noCall.out, /final\.files/);
    assert.equal(noCall.calls.length, 0);
    // Unsigned seal trying to spoof commit-qualified -> refused before calling gate.
    const unsignedSpoof = { ...written, signing: null, checkpoints: ["preflight_complete", "sealed"] };
    const spoofed = check(noOutputsBuild, 0, unsignedSpoof);
    assert.match(spoofed.out, /valid only for a signed sealed release/);
    assert.equal(spoofed.calls.length, 0);
    // Preflight stage trying to bypass build -> refused before calling gate.
    const preflightSpoof = { ...written, gateAdmission: { ...written.gateAdmission, to: "preflight" } };
    assert.match(check(noOutputsBuild, 0, preflightSpoof).out, /not "compile" or "package"/);
  } finally { s.done(); }
});

test("P0-3: signed desktop seal splits producer.files (bound to gate stored) from final signed files (bound by signing receipts)", () => {
  const s = signedSealedRepo();
  try {
    const producerReply = {
      class_a: "pass", build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass",
      commit: COMMIT,
      to: "build",
      workspaces: {
        "tauri-app-next": {
          not_stored: [],
          stored: [{ step: "build", class: "build", folder: FOLDER, sha256: { "heardright_next_bin": D2 } }],
        },
      },
    };
    const r = flexReader(producerReply);
    const got = fillGateAdmission({ repo: s.repo, commit: COMMIT, to: "compile", readStored: r.read });
    assert.deepEqual(got, { filled: [s.sealedDir], problems: [] });
    const written = s.read();
    assert.deepEqual(written.gateAdmission, {
      commit: COMMIT,
      to: "compile",
      binding: "producer",
      workspaces: ["tauri-app-next"],
      entries: [{ workspace: "tauri-app-next", step: "build", rel: "heardright_next_bin", sha256: D2 }],
      ...DIGESTS,
    });
    assert.deepEqual(written.producer, {
      files: [{ workspace: "tauri-app-next", step: "build", rel: "heardright_next_bin", name: "heardright_next_bin", sha256: D2 }],
    });
    assert.deepEqual(written.final, { files: s.manifest.files });

    const check = (manifestOverride, fresh = producerReply) => gateAdmissionRefusal({
      gateAdmission: manifestOverride.gateAdmission,
      commit: COMMIT,
      readStored: ({ commit, to, requireOutputs }) => flexReader(fresh).read({ commit, repo: s.repo, to, requireOutputs }),
      files: manifestOverride.files,
      manifest: manifestOverride,
    });
    // Positive control: signed .dmg/.sig differ from D2, yet admit because producer.files binds D2 and signing receipts bind final.files.
    assert.equal(check(written), null);
    // Swapped producer digest -> refused.
    assert.match(check({ ...written, producer: { files: [{ name: "heardright_next_bin", sha256: D3 }] } }), /sealed producer file\(s\) heardright_next_bin are not output the gate stored/);
    // Missing producer.files -> refused.
    assert.match(check({ ...written, producer: { files: [] } }), /lists no producer\.files to bind/);
    // Gate stored producer digest changed -> refused.
    assert.match(check(written, { ...producerReply, workspaces: { "tauri-app-next": { not_stored: [], stored: [{ step: "build", class: "build", folder: FOLDER, sha256: { "heardright_next_bin": D3 } }] } } }), /changed digest: tauri-app-next\/build\/heardright_next_bin/);
  } finally { s.done(); }
});

test("P0-3 wiring: publish-update enforces gateAdmissionRefusal on non-dry-run and admit-seal accepts --to package for signed seals", () => {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const publishUpdate = fs.readFileSync(path.join(here, "publish-update.mjs"), "utf8");
  assert.match(publishUpdate, /gateAdmissionRefusal\(/);
  assert.ok(publishUpdate.indexOf("gateAdmissionRefusal(") < publishUpdate.indexOf("sealedL18Problem({"));

  const s = signedSealedRepo();
  try {
    const pkgNoOutputs = { build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass", class_a: "pass", commit: COMMIT, to: "package", workspaces: { "tauri-app-next": { not_stored: [], stored: [] } } };
    const r = flexReader(pkgNoOutputs);
    const got = fillGateAdmission({ repo: s.repo, commit: COMMIT, to: "package", readStored: r.read });
    // Retargeted: admit-seal --to package still asks the gate, but a reply with no stored output now writes nothing (no commit-qualified binding).
    assert.deepEqual(got.filled, []);
    assert.match(got.problems.join("\n"), /lists no stored output/);
    assert.deepEqual(r.calls[0].argv, ["stored", path.resolve(s.repo), "--commit", COMMIT, "--to", "package"]);
    assert.equal(s.read().gateAdmission, undefined);
  } finally { s.done(); }
});
