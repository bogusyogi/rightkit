// bogusyogi/rightkit#2242, #2243, #2244 (orthic#36, RK-03): a gate release is admitted on the gate's own `gate stored`
// reply and on nothing the caller hands over. The stand-in gate here is this Node binary, made to load a script that
// records its arguments and prints a reply in the shape `gate stored` prints (rustright qualification-gate cli.go
// cmdStored, pipeline.go stored(); two real replies are kept in fixtures/gate-stored). No build, no cargo.
// The admission locates the managed gate (bogusyogi/orthic#36 RK-01 PR 2): the stand-in is handed in as that gate (`managedGate`),
// because RK_GATE and PATH no longer locate one; one test below runs the real locator and shows it starts nothing.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { GATE_COMMIT } from "./gate/gate-pin.mjs";
import { admitStoredGateRelease as admitWithLocator, declaredWithoutOutputs, gateReleaseGuard, main, GATE_PACKAGE } from "./gate-release-admission.mjs";

// The stand-in is the managed gate for the tests that ask it questions; `admitWithLocator` is the real locating.
const STAND_IN_GATE = () => ({ gate: process.execPath });
// The commit's gate.json (RK-03 condition b) is handed in too: a stand-in whose workspaces (every id these tests' replies name) have a package step that declares its outputs.
const declaredGate = (packageStep = [{ cmd: "pnpm pack --pack-destination .gate-pack", outputs: [".gate-pack"] }]) => ({ workspaces: ["root", "other", "a", "b"].map((id) => ({ id, dir: ".", b: [{ cmd: "node --check x.mjs" }], package: packageStep })) });
const admitStoredGateRelease = (args) => admitWithLocator({ managedGate: STAND_IN_GATE, readGateJson: () => declaredGate(), ...args });

const COMMIT = "c".repeat(40); const TREE = "d".repeat(40); const VERSION = "0.6.100";
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const fixture = (name) => JSON.parse(fs.readFileSync(new URL(`./fixtures/gate-stored/${name}`, import.meta.url), "utf8"));

// A .tgz holding package/package.json, made with the same `tar` the admission reads it with.
function packArchive(dir, name, pkg) {
  const src = path.join(dir, `pack-${name}`);
  fs.mkdirSync(path.join(src, "package"), { recursive: true });
  fs.writeFileSync(path.join(src, "package", "package.json"), JSON.stringify(pkg));
  const made = spawnSync("tar", ["-czf", `${name}.tgz`, "package"], { cwd: src, windowsHide: true });
  assert.equal(made.status, 0, String(made.stderr));
  const file = path.join(dir, `${name}.tgz`);
  fs.copyFileSync(path.join(src, `${name}.tgz`), file);
  return file;
}

// The stand-in prints what the plan file says and exits as it says; it logs every start with its arguments.
const STAND_IN = `const fs = require("node:fs");
// The pin check (gate version) is answered first and is not a start of gate stored.
if (require("node:path").basename(process.argv[1]) === "version") { fs.writeSync(1, "simple-gate " + (process.env.RK_TEST_GATE_VERSION || "0.6.5") + " " + process.env.RK_TEST_GATE_VERSION_COMMIT + "\\n"); process.exit(0); }
fs.appendFileSync(process.env.RK_TEST_GATE_LOG, JSON.stringify({ argv: process.argv.slice(1), cwd: process.cwd() }) + "\\n");
const plan = JSON.parse(fs.readFileSync(process.env.RK_TEST_GATE_PLAN, "utf8"));
fs.writeSync(1, plan.stdout);
process.exit(plan.code);
`;

// One gate home with the step's stored copy of a real archive, the archive the caller holds, and the reply that says so.
function withScene(body, { pkg = { name: GATE_PACKAGE, version: VERSION }, raw = null } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-admission-stored-"));
  try {
    const repo = path.join(dir, "repo"); fs.mkdirSync(repo);
    const folder = path.join(dir, "gate-home", "artifacts", "step-key"); fs.mkdirSync(folder, { recursive: true });
    const archiveFile = raw ? path.join(dir, "release.tgz") : packArchive(dir, "release", pkg);
    if (raw) fs.writeFileSync(archiveFile, raw);
    const bytes = fs.readFileSync(archiveFile);
    const storedFile = path.join(folder, "release.tgz"); fs.copyFileSync(archiveFile, storedFile);
    const preload = path.join(dir, "stand-in-gate.cjs"); fs.writeFileSync(preload, STAND_IN);
    const log = path.join(dir, "starts.log"); const plan = path.join(dir, "plan.json");
    const env = { NODE_OPTIONS: `--require ${JSON.stringify(preload)}`, RK_TEST_GATE_LOG: log, RK_TEST_GATE_PLAN: plan, RK_TEST_GATE_VERSION_COMMIT: GATE_COMMIT, PATH: process.env.PATH ?? "", SystemRoot: process.env.SystemRoot };
    const entry = (over = {}) => ({ step: "pack", class: "B", folder, sha256: { "release.tgz": sha(bytes) }, ...over });
    const reply = (over = {}) => ({ build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass", class_a: "pass", commit: COMMIT, to: "package", workspaces: { root: { not_stored: [], stored: [entry()] } }, ...over });
    const say = (text, code = 0) => fs.writeFileSync(plan, JSON.stringify({ stdout: typeof text === "string" ? text : `${JSON.stringify(text, null, 1)}\n`, code }));
    const starts = () => (fs.existsSync(log) ? fs.readFileSync(log, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : []);
    const admit = (over = {}) => admitStoredGateRelease({ archiveFile, commit: COMMIT, repo, env, version: VERSION, treeOf: () => TREE, ...over });
    say(reply());
    return body({ dir, repo, folder, archiveFile, storedFile, bytes, env, entry, reply, say, starts, admit });
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
}

const refused = (r, re) => { assert.equal(r.ok, false, "the archive was admitted"); assert.ok(r.problems.length >= 1); assert.match(r.problems.join(" | "), re); };

test("the shape the reader is written against is the shape the gate prints: two real replies, kept as captured", () => {
  for (const name of ["heardright-pass-nothing-stored.json", "rightkit-class-a-none.json"]) {
    const reply = fixture(name);
    assert.deepEqual(Object.keys(reply).sort(), ["class_a", "commit", "to", "workspaces"]);
    assert.match(reply.commit, /^[0-9a-f]{40}$/); assert.equal(reply.to, "package");
    for (const space of Object.values(reply.workspaces)) { assert.ok(Array.isArray(space.stored)); assert.ok(Array.isArray(space.not_stored)); }
  }
  assert.equal(fixture("heardright-pass-nothing-stored.json").class_a, "pass");
  assert.equal(fixture("rightkit-class-a-none.json").class_a, "none");
});

test("a reply for this commit whose stored digest is the archive's, with the stored bytes still the archive's, admits it, and the gate is only asked to read", () => withScene(({ repo, archiveFile, storedFile, bytes, folder, starts, admit, say, reply }) => {
  const r = admit();
  assert.deepEqual(r.problems, []); assert.equal(r.ok, true);
  assert.equal(r.facts.archiveSha256, sha(bytes)); assert.equal(r.facts.commit, COMMIT); assert.equal(r.facts.to, "package");
  assert.equal(r.facts.workspace, "root"); assert.equal(r.facts.step, "pack"); assert.equal(r.facts.rel, "release.tgz");
  assert.equal(r.facts.storedFile, storedFile); assert.equal(r.facts.version, VERSION); assert.equal(r.facts.tree, TREE);
  const seen = starts();
  assert.equal(seen.length, 1, "the gate was started once");
  assert.equal(path.basename(seen[0].argv[0]), "stored");
  assert.deepEqual(seen[0].argv.slice(1), [path.resolve(repo), "--commit", COMMIT, "--to", "package"]);
  assert.equal(fs.realpathSync(seen[0].cwd), fs.realpathSync(repo));
  assert.ok(fs.existsSync(archiveFile) && fs.existsSync(folder));

  say(reply({ workspaces: { root: { not_stored: [], stored: [] }, other: { not_stored: [], stored: [{ step: "pack", class: "B", folder, sha256: { "release.tgz": sha(bytes) } }] } } }));
  const ws = admit({ workspace: "other" });
  assert.equal(ws.ok, true, ws.problems.join(" | ")); assert.equal(ws.facts.workspace, "other");
  assert.deepEqual(starts()[1].argv.slice(1), [path.resolve(repo), "--commit", COMMIT, "--to", "package", "--workspace", "other"]);
  refused(admit({ workspace: "absent" }), /lists no workspace "absent"/);
}));

test("the command writes a record only when it admits, and the uploader accepts that record", async () => {
  const { gateAdmissionProblem, GATE_ADMISSION_RECORD_ENV } = await import("../../scripts/ci/upload.mjs");
  withScene(({ dir, repo, archiveFile, bytes, env, storedFile }) => {
    const record = path.join(dir, "admission.json"); const lines = [];
    const argv = ["--archive", archiveFile, "--commit", COMMIT, "--repo", repo, "--version", VERSION, "--record", record];
    assert.equal(main(argv, { out: (l) => lines.push(l), env, admit: admitStoredGateRelease }), 0, lines.join("\n"));
    const rec = JSON.parse(fs.readFileSync(record, "utf8"));
    assert.equal(rec.schema, "rightkit.gate-release-admission/1"); assert.equal(rec.ok, true); assert.equal(rec.unit, GATE_PACKAGE); assert.equal(rec.version, VERSION);
    assert.equal(rec.archiveSha256, sha(bytes)); assert.equal(rec.commit, COMMIT); assert.equal(rec.step, "pack"); assert.equal(rec.rel, "release.tgz"); assert.equal(rec.storedFile, storedFile);
    const unit = { name: GATE_PACKAGE, version: VERSION, sha256: sha(bytes) };
    assert.equal(gateAdmissionProblem({ unit, commit: COMMIT, env: { [GATE_ADMISSION_RECORD_ENV]: record } }), null);
    assert.match(gateAdmissionProblem({ unit: { ...unit, sha256: "9".repeat(64) }, commit: COMMIT, env: { [GATE_ADMISSION_RECORD_ENV]: record } }), /is for the archive/);
  });
});

test("a refusal leaves no record, and removes one an earlier admission left at the same path", () => withScene(({ dir, repo, archiveFile, env, say, reply }) => {
  const record = path.join(dir, "admission.json");
  fs.writeFileSync(record, JSON.stringify({ schema: "rightkit.gate-release-admission/1", ok: true }));
  say(reply({ class_a: "fail" }), 1);
  const lines = [];
  assert.equal(main(["--archive", archiveFile, "--commit", COMMIT, "--repo", repo, "--record", record], { out: (l) => lines.push(l), env, admit: admitStoredGateRelease }), 1);
  assert.match(lines.join("\n"), /gate-release-admission REFUSED/);
  assert.equal(fs.existsSync(record), false, "a refused admission left a record");
}));

test("a commit that is not the full 40-hex id the reply is for is refused, and no gate is started for a malformed one", () => withScene(({ starts, admit, say, reply }) => {
  for (const bad of ["abc1234", "HEAD", "C".repeat(40), "c".repeat(39), "", null, undefined]) refused(admit({ commit: bad }), /must be a full 40-hex commit id/);
  assert.equal(starts().length, 0, "a malformed commit started the gate");
  say(reply({ commit: "d".repeat(40) })); refused(admit(), /answered for commit "d{40}", not c{40}/);
  say(reply({ commit: COMMIT.slice(0, 12) })); refused(admit(), /answered for commit "c{12}", not c{40}/);
  const noCommit = reply(); delete noCommit.commit; say(noCommit); refused(admit(), /answered for commit null/);
  say(reply({ to: "build" })); refused(admit(), /stage "build", not "package"/);
}));

test("a missing archive, or a missing stored copy, is refused", () => withScene(({ dir, archiveFile, storedFile, starts, admit }) => {
  refused(admit({ archiveFile: path.join(dir, "absent.tgz") }), /cannot be read \(ENOENT\)/);
  assert.equal(starts().length, 0, "an absent archive started the gate");
  refused(admit({ archiveFile: undefined }), /no package archive was named/);
  fs.rmSync(storedFile);
  refused(admit(), /stored copy .* cannot be read \(ENOENT\)/);
  assert.ok(fs.existsSync(archiveFile));
}));

test("a tampered archive or store is refused: a changed byte, a changed store copy, a store that no longer holds what the gate recorded", () => withScene(({ archiveFile, storedFile, bytes, say, reply, entry, admit }) => {
  const flipped = Buffer.from(bytes); flipped[flipped.length - 1] ^= 0xff;
  fs.writeFileSync(archiveFile, flipped);
  refused(admit(), /stale or foreign archive: no output the gate stored for c{40} has the SHA-256/);
  say(reply({ workspaces: { root: { not_stored: [], stored: [entry({ sha256: { "release.tgz": sha(flipped) } })] } } }));
  refused(admit(), /stored copy .* has the SHA-256 [0-9a-f]{64}, not the [0-9a-f]{64} the gate recorded/);
  fs.writeFileSync(archiveFile, bytes); say(reply());
  assert.equal(admit().ok, true);
  fs.writeFileSync(storedFile, flipped);
  refused(admit(), /stored copy .* has the SHA-256 .* not the .* the gate recorded/);
}));

test("a digest that is not a SHA-256 (a link), and a stored path that leaves the step's folder, are refused", () => withScene(({ dir, bytes, say, reply, entry, admit }) => {
  say(reply({ workspaces: { root: { not_stored: [], stored: [entry({ sha256: { "release.tgz": "link to elsewhere" } })] } } }));
  refused(admit(), /release\.tgz has no SHA-256 \("link to elsewhere"\)/);
  fs.writeFileSync(path.join(dir, "gate-home", "escape.tgz"), bytes);
  say(reply({ workspaces: { root: { not_stored: [], stored: [entry({ sha256: { "../../escape.tgz": sha(bytes) } })] } } }));
  refused(admit(), /is not a file inside the gate's folder for the step/);
  say(reply({ workspaces: { root: { not_stored: [], stored: [entry({ folder: "relative/folder" })] } } }));
  refused(admit(), /a stored entry is not \{step, folder \(absolute\), sha256\}/);
}));

test("the archive must be the gate package at the version asked, and must be an archive", () => {
  withScene(({ admit }) => { refused(admit({ version: "0.6.101" }), /is @rightkit\/release@0\.6\.100, not @rightkit\/release@0\.6\.101/); assert.equal(admit({ version: null }).ok, true); });
  withScene(({ admit }) => refused(admit(), /the archive is @rightkit\/other, not @rightkit\/release/), { pkg: { name: "@rightkit/other", version: VERSION } });
  withScene(({ admit }) => refused(admit(), /has no readable package\/package\.json/), { raw: Buffer.from("not an archive") });
});

test("a stale competing artifact is not taken: another digest, a newer file beside the archive, the digest under another workspace, the digest stored twice", () => withScene(({ dir, folder, archiveFile, bytes, say, reply, entry, admit }) => {
  say(reply({ workspaces: { root: { not_stored: [], stored: [entry({ sha256: { "release.tgz": "9".repeat(64) } })] } } }));
  refused(admit(), /stale or foreign archive/);

  say(reply());
  const newer = path.join(dir, "release-newer.tgz"); fs.writeFileSync(newer, "a newer file");
  const future = new Date(Date.now() + 3_600_000); fs.utimesSync(newer, future, future);
  const admitted = admit();
  assert.equal(admitted.ok, true, admitted.problems.join(" | ")); assert.equal(admitted.facts.archiveSha256, sha(bytes), "the newest file beside the archive was taken");
  refused(admit({ archiveFile: newer }), /stale or foreign archive/);

  const there = { not_stored: [], stored: [entry()] }; const elsewhere = { not_stored: [], stored: [entry({ sha256: { "release.tgz": "8".repeat(64) } })] };
  say(reply({ workspaces: { a: elsewhere, b: there } }));
  refused(admit({ workspace: "a" }), /stale or foreign archive/);
  assert.equal(admit({ workspace: "b" }).ok, true);
  say(reply({ workspaces: { a: there, b: there } }));
  refused(admit(), /is stored more than once \(a\/pack\/release\.tgz, b\/pack\/release\.tgz\)/);
  assert.ok(fs.existsSync(folder) && fs.existsSync(archiveFile));
}));

test("no successful verdict, no admission: Class A not pass, an output not kept, nothing stored, an exit other than 0, a reply that is not one JSON document", () => withScene(({ dir, repo, archiveFile, env, say, reply, entry, admit }) => {
  const heard = fixture("heardright-pass-nothing-stored.json"); const none = fixture("rightkit-class-a-none.json");
  const good = JSON.stringify(reply(), null, 1);
  const cases = [
    ["Class A none, exit 1", () => say(reply({ class_a: "none" }), 1), {}, /exited 1/],
    ["Class A none, exit 0", () => say(reply({ class_a: "none" }), 0), {}, /Class A for c{40} is "none", not "pass"/],
    ["Class A fail, exit 1", () => say(reply({ class_a: "fail" }), 1), {}, /is "fail", not "pass"/],
    ["Class A fail, exit 0", () => say(reply({ class_a: "fail" }), 0), {}, /is "fail", not "pass"/],
    ["Class A pass with nothing stored, exit 0 (the real HeardRight reply)", () => say(heard, 0), { commit: heard.commit }, /lists no stored output at all/],
    ["Class A none (the real RightKit reply), exit 1", () => say(none, 1), { commit: none.commit }, /exited 1/],
    ["an output not kept, exit 1", () => say(reply({ workspaces: { root: { not_stored: ["pack"], stored: [entry()] } } }), 1), {}, /keeps no output for step\(s\) pack/],
    ["an output not kept, exit 0", () => say(reply({ workspaces: { root: { not_stored: ["pack"], stored: [entry()] } } }), 0), {}, /keeps no output for step\(s\) pack/],
    ["no workspace listed", () => say(reply({ workspaces: {} }), 0), {}, /lists no workspace/],
    ["workspaces absent", () => { const r = reply(); delete r.workspaces; say(r, 0); }, {}, /lists no workspace/],
    ["lists of the wrong kind", () => say(reply({ workspaces: { root: { stored: {}, not_stored: [] } } }), 0), {}, /gave no stored and not_stored lists/],
    ["usage error, exit 2, nothing on stdout", () => say("", 2), {}, /no JSON document on stdout \(exit 2\)/],
    ["usage error, exit 2, a reply that would admit", () => say(reply(), 2), {}, /exited 2/],
    ["stdout that is not JSON", () => say("gate: something went wrong\n", 0), {}, /no JSON document on stdout/],
    ["a JSON array", () => say("[]", 0), {}, /no JSON document on stdout/],
    ["a reply with a trailing line", () => say(`${good}\nstored ok\n`, 0), {}, /no JSON document on stdout/],
    ["a reply with a leading line", () => say(`note\n${good}`, 0), {}, /no JSON document on stdout/],
  ];
  for (const [label, arrange, over, re] of cases) {
    arrange();
    refused(admit(over), re);
    const record = path.join(dir, "admission.json"); const lines = [];
    assert.equal(main(["--archive", archiveFile, "--commit", over.commit ?? COMMIT, "--repo", repo, "--record", record], { out: (l) => lines.push(l), env, admit: admitStoredGateRelease }), 1, `${label}: the command admitted`);
    assert.equal(fs.existsSync(record), false, `${label}: a refused admission wrote a record`);
  }
}));

test("no gate, or a gate that cannot answer, admits nothing and starts no other gate", () => withScene(({ dir, archiveFile, repo, env, starts, admit }) => {
  // The real locator: a host whose RustRight folder is empty has no gate, and a stand-in named by RK_GATE or found on PATH is not one.
  const bare = { LOCALAPPDATA: path.join(dir, "AppData", "Local"), HOME: dir, USERPROFILE: dir, PATH: path.join(dir, "empty") };
  refused(admitWithLocator({ archiveFile, commit: COMMIT, repo, env: bare, version: VERSION, treeOf: () => TREE, homedir: () => dir }), /the RustRight gate is not installed on this host/);
  refused(admitWithLocator({ archiveFile, commit: COMMIT, repo, env: { ...env, ...bare, RK_GATE: process.execPath }, version: VERSION, treeOf: () => TREE, homedir: () => dir }), /RK_GATE is not honoured on a managed host/);
  refused(admitWithLocator({ archiveFile, commit: COMMIT, repo, env: { ...env, ...bare, PATH: path.dirname(process.execPath) }, version: VERSION, treeOf: () => TREE, homedir: () => dir, exists: (p) => path.basename(p).startsWith("node") }), /the RustRight gate is not installed on this host/);
  assert.equal(starts().length, 0, "a gate that is not the managed one was started");
  const pinned = (answer) => (c, a, o) => (a[0] === "version" ? { status: 0, stdout: `simple-gate 0.6.5 ${GATE_COMMIT}\n`, stderr: "" } : answer(c, a, o));
  const broke = (error, status = null) => admit({ exists: () => true, spawn: pinned(() => ({ error, status, stdout: "", stderr: "" })) });
  refused(broke(Object.assign(new Error("spawn gate ENOENT"), { code: "ENOENT" })), /could not be run \(ENOENT\)/);
  refused(broke(Object.assign(new Error("spawnSync gate ETIMEDOUT"), { code: "ETIMEDOUT" })), /could not be run \(ETIMEDOUT\)/);
  refused(admit({ exists: () => true, spawn: pinned(() => ({ status: null, signal: "SIGTERM", stdout: "", stderr: "" })) }), /no JSON document on stdout \(exit null\)/);
  assert.ok(archiveFile && repo);
}));

test("the managed gate is the one started: the same stand-in, handed in as the managed gate, is started once when the admission is open", () => withScene(({ repo, archiveFile, env, starts }) => {
  // The negative control of the test above: without it the 'never started' assertions would pass for a stand-in nothing can start.
  const r = admitStoredGateRelease({ archiveFile, commit: COMMIT, repo, env, version: VERSION, treeOf: () => TREE });
  assert.equal(r.ok, true, r.problems.join(" | "));
  assert.equal(starts().length, 1);
}));

test("a selected workspace whose package step declares no outputs in the commit's gate.json is refused, whatever the gate stored", () => withScene(({ admit }) => {
  const ok = admit();
  assert.equal(ok.ok, true, ok.problems.join(" | "));
  // The negative control passes above; each declaration below leaves the gate's reply untouched (it still stores the archive).
  for (const [label, step] of [["no outputs key", [{ cmd: "pnpm pack" }]], ["empty outputs", [{ cmd: "pnpm pack", outputs: [] }]], ["blank output", [{ cmd: "pnpm pack", outputs: [" "] }]], ["second step bare", [{ cmd: "pnpm pack", outputs: [".gate-pack"] }, { cmd: "node sign.mjs" }]], ["step not an object", ["pnpm pack"]]]) {
    refused(admit({ readGateJson: () => declaredGate(step) }), /workspace root: package step \d+.* declares no outputs in gate\.json/);
    assert.ok(label);
  }
  // A workspace with no package step is not asked for an archive; one gate.json does not declare is refused; an unreadable or empty gate.json is refused.
  assert.equal(admit({ readGateJson: () => ({ workspaces: [{ id: "root", b: [{ cmd: "x" }] }] }) }).ok, true);
  refused(admit({ readGateJson: () => ({ workspaces: [{ id: "other", package: [{ cmd: "x", outputs: ["o"] }] }] }) }), /workspace root: the commit's gate\.json does not declare it/);
  refused(admit({ readGateJson: () => { throw Object.assign(new Error("no such path"), { code: "ENOENT" }); } }), /gate\.json cannot be read \(ENOENT\)/);
  refused(admit({ readGateJson: () => ({}) }), /gate\.json declares no workspaces/);
  // Only a selected workspace counts: with --workspace, a sibling's bare package step is not this archive's problem.
  const two = { workspaces: [{ id: "root", package: [{ cmd: "pack", outputs: ["o"] }] }, { id: "docs", package: [{ cmd: "pack" }] }] };
  assert.equal(admit({ workspace: "root", readGateJson: () => two }).ok, true);
  assert.deepEqual(declaredWithoutOutputs(two, ["docs"]).length, 1);
  assert.deepEqual(declaredWithoutOutputs(two, ["root"]), []);
}));

test("a managed-folder gate that is not the pinned one is never asked `stored`: admission is refused before the reply is read", () => withScene(({ repo, archiveFile, env, starts, admit }) => {
  refused(admit({ env: { ...env, RK_TEST_GATE_VERSION: "0.6.4" } }), /not the pinned one: the installed gate is 0\.6\.4, the door needs 0\.6\.5 or later/);
  refused(admit({ env: { ...env, RK_TEST_GATE_VERSION_COMMIT: `${GATE_COMMIT} with changes not committed` } }), /not the pinned one/);
  assert.equal(starts().length, 0, "`gate stored` was asked of a gate that is not the pinned one");
  assert.ok(archiveFile && repo);
}));

test("admission consumes without rebuilding: every start is `gate stored`, once, and nothing is written but the record", () => withScene(({ dir, repo, archiveFile, env, starts, say, reply, folder }) => {
  const listing = () => fs.readdirSync(dir, { recursive: true }).filter((f) => f !== "starts.log").sort();
  const before = listing();
  const calls = [];
  const spy = (command, args, options) => { if (args[0] !== "version") calls.push({ command, args }); return spawnSync(command, args, options); };
  const r = admitStoredGateRelease({ archiveFile, commit: COMMIT, repo, env, version: VERSION, spawn: spy, treeOf: () => TREE });
  assert.equal(r.ok, true, r.problems.join(" | "));
  assert.equal(calls.length, 1, "one gate start per admission");
  assert.equal(calls[0].args[0], "stored");
  for (const word of ["run", "ci", "wait", "build", "serve", "broker"]) assert.ok(!calls[0].args.includes(word), `the gate was started with ${word}`);
  assert.equal(calls[0].args[calls[0].args.indexOf("--to") + 1], "package");
  refused(admitStoredGateRelease({ archiveFile, commit: COMMIT, repo, env, spawn: spy, treeOf: () => TREE, version: "9.9.9" }), /not @rightkit\/release@9\.9\.9/);
  assert.equal(calls.length, 2); assert.ok(calls.every((c) => c.args[0] === "stored"));
  say(reply({ class_a: "none" }), 1);
  assert.equal(admitStoredGateRelease({ archiveFile, commit: COMMIT, repo, env, spawn: spy, treeOf: () => TREE }).ok, false);
  assert.ok(calls.every((c) => c.args[0] === "stored"), "a refusal started something other than `gate stored`");
  for (const s of starts()) assert.equal(path.basename(s.argv[0]), "stored");
  assert.deepEqual(listing(), before, "admission wrote something");
  assert.ok(fs.existsSync(folder));
}));

test("the publish guard admits only the gate package, on the gate's reply, and refuses by name when the gate does not", () => withScene(({ repo, archiveFile, env, say, reply, starts }) => {
  let asked = 0;
  assert.deepEqual(gateReleaseGuard({ name: "@rightkit/theme", archiveFile, commit: COMMIT, repo, env, admit: () => { asked += 1; return { ok: false, problems: ["x"] }; } }), { required: false });
  assert.equal(asked, 0); assert.equal(starts().length, 0, "a package that is not the gate's started the gate");
  const seen = [];
  assert.throws(() => gateReleaseGuard({ name: GATE_PACKAGE, archiveFile: "/p/r.tgz", commit: COMMIT, repo: "/r", version: "1.2.3", env: {}, admit: (a) => { seen.push(a); return { ok: false, problems: ["the gate stored no such archive"] }; } }),
    /^Error: @rightkit\/release is not published without the gate's own stored output for this exact archive \(GATE-CONTRACT NN31\): the gate does not admit it \(1 problem\(s\)\): the gate stored no such archive$/);
  assert.deepEqual(seen, [{ archiveFile: "/p/r.tgz", commit: COMMIT, repo: "/r", workspace: null, version: "1.2.3", env: {} }]);
  const facts = gateReleaseGuard({ name: GATE_PACKAGE, archiveFile, commit: COMMIT, repo, version: VERSION, env, admit: admitStoredGateRelease });
  assert.equal(facts.required, true); assert.equal(facts.facts.archiveSha256, sha(fs.readFileSync(archiveFile)));
  say(reply({ class_a: "none" }), 1);
  assert.throws(() => gateReleaseGuard({ name: GATE_PACKAGE, archiveFile, commit: COMMIT, repo, version: VERSION, env, admit: admitStoredGateRelease }), /is not published without the gate's own stored output .*NN31.*"none", not "pass"/);
}));

test("the command takes no receipt, no go-gate result and no pipeline, and starts no gate for a usage error", () => withScene(({ repo, archiveFile, env, starts }) => {
  for (const gone of ["--receipt", "--go-gate", "--pipeline", "--repo-root"]) {
    const lines = [];
    assert.equal(main([gone, "x", "--archive", archiveFile, "--commit", COMMIT, "--repo", repo], { out: (l) => lines.push(l), env, admit: admitStoredGateRelease }), 64);
    assert.match(lines.join("\n"), new RegExp(`unknown option ${gone}`));
  }
  const lines = [];
  assert.equal(main([], { out: (l) => lines.push(l), env, admit: admitStoredGateRelease }), 1);
  assert.match(lines.join("\n"), /--archive <package archive in question> is required/); assert.match(lines.join("\n"), /--commit <40-hex release commit> is required/);
  assert.equal(main(["--archive", archiveFile, "--commit", "HEAD"], { out: () => {}, env, admit: admitStoredGateRelease }), 1);
  assert.equal(starts().length, 0, "a usage error started the gate");
}));
