// Process-level replays for release-tool failures: the door, the stored-archive admission command and the
// uploader are started as real programs. No network, no signing, no install; the gate is a stand-in program.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { root } from "../gate-regressions.mjs";
import { GATE_COMMIT } from "../../../packages/release/gate/gate-pin.mjs";
import { archiveTool } from "../registry-consumer.mjs";

const release = path.join(root, "packages/release");
const sha = (b) => createHash("sha256").update(b).digest("hex");
const scratch = (t) => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-ssot-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
};
const baseEnv = (dir) => ({ PATH: process.env.PATH, HOME: dir, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: os.devNull });
const hostedEnv = (dir, gate) => ({ ...baseEnv(dir), GITHUB_ACTIONS: "true", GATE_HOME: path.join(dir, "gate-home"), RUNNER_TEMP: path.join(dir, "rt"), RK_GATE: gate });
const run = (args, cwd, env) => spawnSync(process.execPath, args, { cwd, env, encoding: "utf8", timeout: 60000 });

// A stand-in gate: a Node program that logs every call and answers from a plan written beside it.
function standIn(dir, { versionLine, plan }) {
  const gate = path.join(dir, "rt", "gate-bin", "gate");
  fs.mkdirSync(path.dirname(gate), { recursive: true });
  const log = path.join(dir, "calls.log");
  fs.writeFileSync(gate, `#!${process.execPath}
const fs = require("node:fs");
fs.appendFileSync(${JSON.stringify(log)}, JSON.stringify(process.argv.slice(2)) + "\\n");
if (process.argv[2] === "version") { process.stdout.write(${JSON.stringify(versionLine)} + "\\n"); process.exit(0); }
process.stdout.write(JSON.stringify(${JSON.stringify(plan.reply)}));
process.exit(${plan.code ?? 0});
`, { mode: 0o755 });
  return { gate, calls: () => (fs.existsSync(log) ? fs.readFileSync(log, "utf8").trim().split("\n").filter(Boolean).map((l) => JSON.parse(l)) : []) };
}
function repoWith(dir, files) {
  const repo = path.join(dir, "repo");
  fs.mkdirSync(repo);
  const env = baseEnv(dir);
  const git = (...a) => execFileSync("git", a, { cwd: repo, env, encoding: "utf8" }).trim();
  git("init", "-q");
  for (const [name, body] of Object.entries(files)) fs.writeFileSync(path.join(repo, name), body);
  git("add", "-A");
  git("-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-qm", "x");
  return { repo, commit: git("rev-parse", "HEAD") };
}

test("L9 L35 L205 the door asks the installed gate for its commit first and refuses any gate that is not the pinned one", (t) => {
  const dir = scratch(t);
  const { repo, commit } = repoWith(dir, { "a.txt": "a" });
  const reply = { status: "pass", to: "check", commit, class_a: { status: "pass", counts: { total: 1, cached: 0, ran: 1, failed: 0, skipped: 0 }, checks: [{ id: "standard", status: "pass" }] } };
  const door = (versionLine) => {
    fs.rmSync(path.join(dir, "calls.log"), { force: true });
    const s = standIn(dir, { versionLine, plan: { reply } });
    const r = run([path.join(release, "bin/rightkit-gate.mjs"), "--to", "preflight", "--repo", repo, "--commit", commit], repo, hostedEnv(dir, s.gate));
    return { r, calls: s.calls() };
  };
  const good = door(`simple-gate 0.5.0 ${GATE_COMMIT}`);
  assert.equal(good.r.status, 0, good.r.stdout + good.r.stderr);
  assert.equal(good.calls[0][0], "version");
  assert.equal(good.calls[1][0], "ci", "the pinned gate was then asked for the preflight");
  assert.ok(good.r.stdout.includes(`commit ${GATE_COMMIT}`));
  for (const [why, line, re] of [
    ["the Mac's older gate", `simple-gate 0.5.0 ${"a".repeat(40)}`, new RegExp(`the installed gate is a{40}, the door needs ${GATE_COMMIT}; nothing ran`)],
    ["a build with uncommitted changes", `simple-gate 0.5.0 ${GATE_COMMIT} with changes not committed`, /the installed gate is ".*with changes not committed", the door needs/],
    ["a gate that does not say", "", /the installed gate is "", the door needs/],
  ]) {
    const bad = door(line);
    assert.equal(bad.r.status, 2, why);
    assert.match(bad.r.stderr, re, why);
    assert.deepEqual(bad.calls, [["version"]], `${why}: only the version was asked`);
  }
});

// One scene for the admission command and the uploader: a repo whose gate.json declares a package output, a real archive,
// the stand-in gate's stored reply, and the sealed set the uploader reads.
function scene(t, { extraNeighbours = false } = {}) {
  const dir = scratch(t);
  const gateJson = JSON.stringify({ workspaces: [{ id: "root", dir: ".", b: [{ cmd: "x" }], package: [{ cmd: "y", outputs: ["rk.tgz"] }] }] });
  const { repo, commit } = repoWith(dir, { "gate.json": gateJson });
  const src = path.join(dir, "pk", "package");
  fs.mkdirSync(src, { recursive: true });
  fs.writeFileSync(path.join(src, "package.json"), JSON.stringify({ name: "@rightkit/release", version: "0.6.100" }));
  execFileSync(archiveTool(), ["-czf", path.join(dir, "rk.tgz"), "package"], { cwd: path.join(dir, "pk") });
  const archive = path.join(dir, "rk.tgz");
  const bytes = fs.readFileSync(archive);
  const folder = path.join(dir, "gate-home", "artifacts", "k");
  fs.mkdirSync(folder, { recursive: true });
  fs.copyFileSync(archive, path.join(folder, "rk.tgz"));
  if (extraNeighbours) fs.writeFileSync(path.join(folder, "other.tgz"), "a newer neighbouring archive");
  const stored = (digest) => ({ class_a: "pass", commit, to: "package", workspaces: { root: { not_stored: [], stored: [{ step: "package:1", class: "B", folder, sha256: { "rk.tgz": digest } }] } } });
  return { dir, repo, commit, archive, bytes, folder, stored, digest: sha(bytes) };
}
const admit = (s, reply, extra = []) => {
  fs.rmSync(path.join(s.dir, "calls.log"), { force: true });
  const g = standIn(s.dir, { versionLine: `simple-gate 0.5.0 ${GATE_COMMIT}`, plan: { reply } });
  const record = path.join(s.dir, "record.json");
  const r = run([path.join(release, "gate-release-admission.mjs"), "--archive", s.archive, "--commit", s.commit, "--repo", s.repo, "--workspace", "root", "--version", "0.6.100", "--record", record, ...extra], s.repo, hostedEnv(s.dir, g.gate));
  return { r, record, calls: g.calls() };
};

test("L187 L169 the admission command hashes the stored file and refuses stale, foreign, altered or duplicated archives", (t) => {
  const s = scene(t, { extraNeighbours: true });
  const good = admit(s, s.stored(s.digest));
  assert.equal(good.r.status, 0, good.r.stdout);
  const rec = JSON.parse(fs.readFileSync(good.record, "utf8"));
  assert.equal(rec.archiveSha256, s.digest);
  assert.equal(rec.commit, s.commit);
  assert.equal(rec.rel, "rk.tgz");
  assert.deepEqual(good.calls.map((c) => c[0]), ["version", "stored"], "the gate was only asked to read");
  // stale neighbour: the gate stored another digest, the archive in hand is not it
  const stale = admit(s, s.stored("0".repeat(64)));
  assert.equal(stale.r.status, 1);
  assert.match(stale.r.stdout, /stale or foreign archive: no output the gate stored/);
  assert.equal(fs.existsSync(stale.record), false, "a refusal leaves no record");
  // the stored copy no longer holds the recorded bytes
  fs.appendFileSync(path.join(s.folder, "rk.tgz"), "x");
  const altered = admit(s, s.stored(s.digest));
  assert.equal(altered.r.status, 1);
  assert.match(altered.r.stdout, /stored copy .* has the SHA-256/);
  fs.writeFileSync(path.join(s.folder, "rk.tgz"), s.bytes);
  // the same digest stored twice
  const twice = s.stored(s.digest);
  twice.workspaces.root.stored.push({ ...twice.workspaces.root.stored[0], step: "package:2" });
  const dup = admit(s, twice);
  assert.equal(dup.r.status, 1);
  assert.match(dup.r.stdout, /is stored more than once/);
});

test("L208 L10 L169 the uploader refuses the gate package without the real admission record for these exact bytes, and then wants both hosts' receipts", (t) => {
  const s = scene(t);
  const good = admit(s, s.stored(s.digest));
  assert.equal(good.r.status, 0, good.r.stdout);
  const sealed = path.join(s.dir, "sealed");
  fs.mkdirSync(path.join(sealed, "packed"), { recursive: true });
  fs.mkdirSync(path.join(sealed, "receipts"));
  const file = "rightkit-release-0.6.100.tgz";
  fs.copyFileSync(s.archive, path.join(sealed, "packed", file));
  const manifest = (commit) => ({ schema: 1, registry: "npm", repository: "bogusyogi/rightkit", runId: "44124086166", runAttempt: 1, commit, units: [{ name: "@rightkit/release", version: "0.6.100", file, sha256: s.digest, size: s.bytes.length, integrity: "sha512-x", sha1: "y" }] });
  const upload = (commit, record) => {
    fs.writeFileSync(path.join(sealed, "packed", "manifest.json"), JSON.stringify(manifest(commit)));
    const env = { ...baseEnv(s.dir), GITHUB_ACTIONS: "true", GITHUB_REF: "refs/heads/main", GITHUB_REPOSITORY: "bogusyogi/rightkit", PUBLISH_REGISTRY: "npm", PUBLISH_UNITS: "@rightkit/release", GITHUB_RUN_ID: "44124086166", GITHUB_RUN_ATTEMPT: "1", GITHUB_SHA: commit, SEALED_DIR: sealed, RUNNER_TEMP: s.dir };
    if (record) env.RK_GATE_ADMISSION_RECORD = record;
    return run([path.join(root, "scripts/ci/upload.mjs"), "run", "--dry-run"], s.dir, env);
  };
  const NN31 = /is not uploaded without a passing contract-test admission/;
  const none = upload(s.commit);
  assert.equal(none.status, 1);
  assert.match(none.stderr, NN31);
  assert.match(none.stderr, /RK_GATE_ADMISSION_RECORD names no admission record/);
  // a record for other bytes (a repack) and for another commit
  const other = path.join(s.dir, "other.json");
  fs.writeFileSync(other, JSON.stringify({ ...JSON.parse(fs.readFileSync(good.record, "utf8")), archiveSha256: "0".repeat(64) }));
  assert.match(upload(s.commit, other).stderr, /is for the archive 0{64}/);
  const moved = "b".repeat(40);
  assert.match(upload(moved, good.record).stderr, /is for commit .*, the sealed commit is b{40}/);
  // the real record is accepted by the gate check; the run then still needs both hosts' verify receipts
  const ok = upload(s.commit, good.record);
  assert.equal(ok.status, 1);
  assert.doesNotMatch(ok.stderr, NN31);
  assert.match(ok.stderr, /expected exactly one verify receipt from macos, found 0/);
  assert.match(ok.stderr, /expected exactly one verify receipt from windows, found 0/);
});

test("L205 the repository preflight refuses a launcher pin that differs from the generator and workflow pins", (t) => {
  const dir = scratch(t);
  const files = ["scripts/preflight.mjs", "docs/GATE-PREFLIGHT.md", "packages/release/gate/gate-pin.mjs", "packages/ci/manifest.mjs", ...fs.readdirSync(path.join(root, ".github/workflows")).map((n) => ".github/workflows/" + n)];
  const body = Object.fromEntries(files.map((f) => [f, fs.readFileSync(path.join(root, f), "utf8")]));
  const preflight = (pinFile) => {
    const d = fs.mkdtempSync(path.join(dir, "r-"));
    const sub = { ...body };
    if (pinFile) sub["packages/release/gate/gate-pin.mjs"] = pinFile;
    fs.mkdirSync(path.join(d, "repo"));
    const env = baseEnv(dir);
    const git = (...a) => execFileSync("git", a, { cwd: path.join(d, "repo"), env, encoding: "utf8" });
    git("init", "-q");
    for (const [f, text] of Object.entries(sub)) { fs.mkdirSync(path.dirname(path.join(d, "repo", f)), { recursive: true }); fs.writeFileSync(path.join(d, "repo", f), text); }
    git("add", "-A");
    git("-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-qm", "x");
    return run([path.join(root, "scripts/preflight.mjs"), "--repo", path.join(d, "repo"), "--commit", "HEAD", "--only", "gate-ci-contract"], root, env);
  };
  const good = preflight();
  assert.equal(good.status, 0, good.stdout + good.stderr);
  const moved = preflight(body["packages/release/gate/gate-pin.mjs"].replace(GATE_COMMIT, "a".repeat(40)));
  assert.equal(moved.status, 1, moved.stdout + moved.stderr);
  assert.match(moved.stdout + moved.stderr, /app generator and launcher pins differ/);
});

// A copy of the checked-in sample app as a git repository, for the right-release commands.
function appCopy(t, edit) {
  const dir = scratch(t);
  const app = path.join(dir, "app");
  fs.cpSync(path.join(root, "e2e-app"), app, { recursive: true, filter: (f) => !["node_modules", "target", ".git"].includes(path.basename(f)) });
  fs.writeFileSync(path.join(app, ".gitignore"), ".right-release/\n");
  if (edit) edit(path.join(app, "right-release.config.json"), app);
  const env = baseEnv(dir);
  const git = (...a) => execFileSync("git", a, { cwd: app, env, encoding: "utf8" }).trim();
  git("init", "-q");
  git("remote", "add", "origin", "https://github.com/example/rke2e.git");
  git("add", "-A");
  git("-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-qm", "x");
  return { dir, app, env, head: git("rev-parse", "HEAD") };
}
const rr = (a, args, extra = {}) => spawnSync(process.execPath, [path.join(release, "cli/right-release.mjs"), ...args], { cwd: a.app, env: { ...a.env, ...extra }, encoding: "utf8", timeout: 60000, input: "" });
const editConfig = (fn) => (file) => { const c = JSON.parse(fs.readFileSync(file, "utf8")); fn(c); fs.writeFileSync(file, JSON.stringify(c, null, 2)); };

test("L46 publish-update refuses an unsupported or missing distribution provider and describes a supported route without sending", (t) => {
  const publish = (provider, repository) => {
    const a = appCopy(t, editConfig((c) => { if (provider === undefined) delete c.distribution.provider; else c.distribution.provider = provider; if (repository) c.distribution.repository = repository; }));
    return spawnSync(process.execPath, [path.join(release, "publish-update.mjs"), "--dry-run", "--tier", "patch", "--platform", "mac"], { cwd: a.app, env: a.env, encoding: "utf8", timeout: 60000, input: "" });
  };
  const good = publish("r2-rightapps");
  assert.equal(good.status, 0, good.stderr);
  assert.match(good.stdout, /\[dry-run\] UPLOAD public\/rke2e\/installers\/mac\/current\/RkE2E\.app\.tar\.gz/);
  assert.match(good.stdout, /\[dry-run\] POST /, "the request is described, not sent");
  for (const provider of ["ftp", undefined]) {
    const bad = publish(provider);
    assert.equal(bad.status, 1, String(provider));
    assert.match(bad.stderr, /publish-update: release config distribution\.provider must be r2-rightapps or github-releases/);
    assert.doesNotMatch(bad.stdout, /\[dry-run\]/, "nothing was described for an unsupported provider");
  }
  const noRepo = publish("github-releases");
  assert.equal(noRepo.status, 1);
  assert.doesNotMatch(noRepo.stdout, /\[dry-run\]/);
});

test("L47 a build-only app with no installed QA outcome is flagged by the QA audit; one with a recorded passing outcome is not", (t) => {
  const a = appCopy(t);
  const rel = path.join(a.app, ".right-release");
  fs.mkdirSync(path.join(rel, "sealed/rel/mac"), { recursive: true });
  fs.mkdirSync(path.join(rel, "state/rel/mac"), { recursive: true });
  fs.writeFileSync(path.join(rel, "sealed/rel/mac/release-manifest.json"), JSON.stringify({ schema: 1, version: "0.1.0" }));
  const audit = () => rr(a, ["qa", "audit", "--app", a.app]);
  const notUploaded = audit();
  assert.equal(notUploaded.status, 0, notUploaded.stdout);
  assert.match(notUploaded.stdout, /ok \(not uploaded\)/);
  fs.writeFileSync(path.join(rel, "state/rel/mac/verified-patch-github-releases.json"), "{}"); // what a real upload leaves
  const flagged = audit();
  assert.equal(flagged.status, 1, flagged.stdout);
  assert.match(flagged.stdout, /rel mac: installed missing \(uploaded with no recorded installed QA outcome\)/);
  fs.writeFileSync(path.join(rel, "state/rel/mac/qa-installed.json"), JSON.stringify({ status: "refused", reason: "no installed QA receipt" }));
  assert.equal(audit().status, 1, "a refused QA outcome is flagged too");
  fs.writeFileSync(path.join(rel, "state/rel/mac/qa-installed.json"), JSON.stringify({ status: "passed" }));
  const ok = audit();
  assert.equal(ok.status, 0, ok.stdout);
  assert.match(ok.stdout, /all uploaded builds have passing QA/);
});

test("L45 right-release qa refuses a product that declares no journeys and maps the journey floor id to nothing", (t) => {
  const gateLane = (a) => ({ GATE_COMMIT: a.head, GATE_LANE: "package", GATE_HOME: path.join(a.dir, "gh") });
  const qa = (a) => rr(a, ["qa", "--stage", "installed", "--platform", "mac", "--release", "rel"], gateLane(a));
  const declared = appCopy(t);
  const good = qa(declared);
  assert.equal(good.status, 1);
  assert.match(good.stderr, /sealed manifest missing/, "with journeys declared the config is accepted and the next step is the sealed release");
  const without = appCopy(t, editConfig((c) => { delete c.qa.journeys; }));
  const bad = qa(without);
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /release config QA plan does not meet the protected QA floor:\n- qa\.checks must map required floor check "journey" to evidence check names/);
});
