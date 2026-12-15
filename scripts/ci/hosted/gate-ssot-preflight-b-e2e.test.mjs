// Preflight rows L154, L170 and L207 (batch preflight-b), end to end: the real `right-release sync` and the real
// `rightkit-gate` entry run as processes on real files in a temporary folder. Each test has its good arm and, as its
// negative control, the same command on an input broken in exactly the recorded way.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const SYNC = path.join(root, "packages/release/cli/right-release.mjs");
const DOOR = path.join(root, "packages/release/bin/rightkit-gate.mjs");

function sandbox(t) {
  const dir = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "rk-ssot-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}
const env = (home) => ({ PATH: process.env.PATH, HOME: home, GIT_CONFIG_GLOBAL: path.join(home, "none"), GIT_CONFIG_NOSYSTEM: "1" });
function run(file, args, cwd, home) {
  const r = spawnSync(process.execPath, [file, ...args], { cwd, env: env(home), encoding: "utf8" });
  return { status: r.status, out: r.stdout + r.stderr };
}
function app(dir, extra = {}) {
  const git = (...a) => { const r = spawnSync("git", a, { cwd: dir, env: env(dir), encoding: "utf8" }); assert.equal(r.status, 0, r.stderr); };
  const files = {
    "Cargo.toml": '[workspace]\nmembers = ["core"]\nresolver = "2"\n\n[profile.release]\nstrip = "symbols"\n',
    "Cargo.lock": 'version = 4\n\n[[package]]\nname = "app-core"\nversion = "0.1.0"\n',
    "core/Cargo.toml": '[package]\nname = "app-core"\nversion = "0.1.0"\nedition = "2021"\n',
    "core/src/lib.rs": "pub fn f() {}\n",
    ...extra,
  };
  for (const [rel, body] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true });
    fs.writeFileSync(path.join(dir, rel), body);
  }
  git("init", "-q", "-b", "main");
  git("-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "add", "-A");
  git("-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "fixture");
}
const readJson = (file) => JSON.parse(fs.readFileSync(file, "utf8"));

test("L154 the generated step list names the standard first and each drifted field is reported by the real sync and repaired", (t) => {
  const dir = sandbox(t);
  app(dir);
  const before = run(SYNC, ["sync", "--check", "--repo", dir], dir, dir);
  assert.equal(before.status, 1, before.out);
  assert.match(before.out, /\[create\] gate\.json/);
  const first = run(SYNC, ["sync", "--repo", dir], dir, dir);
  assert.equal(first.status, 0, first.out);
  const gatePath = path.join(dir, "gate.json");
  const good = readJson(gatePath);
  assert.deepEqual(good.checks[0], { id: "standard", standard: true });
  assert.equal(good.checks.filter((c) => c.standard).length, 1);
  const clean = run(SYNC, ["sync", "--check", "--repo", dir], dir, dir);
  assert.equal(clean.status, 0, clean.out);
  assert.match(clean.out, /status: clean/);
  assert.match(run(SYNC, ["sync", "--repo", dir], dir, dir).out, /wrote 0 file\(s\)/, "a second sync writes nothing");

  const rest = good.checks.filter((c) => !c.standard);
  const marker = { id: "standard", standard: true };
  const drift = {
    missing: [...rest],
    "own command": [{ id: "standard", standard: true, cmd: "true" }, ...rest],
    "narrowed reads": [{ id: "standard", standard: true, reads: ["Cargo.toml"] }, ...rest],
    "flag off": [{ id: "standard", standard: false }, ...rest],
    renamed: [{ id: "std", standard: true }, ...rest],
    "not first": [...rest, marker],
    doubled: [marker, marker, ...rest],
  };
  for (const [field, checks] of Object.entries(drift)) {
    fs.writeFileSync(gatePath, `${JSON.stringify({ ...good, checks }, null, 2)}\n`);
    const refused = run(SYNC, ["sync", "--check", "--repo", dir], dir, dir);
    assert.equal(refused.status, 1, `${field}: ${refused.out}`);
    assert.match(refused.out, /\[update\] gate\.json/, field);
    assert.doesNotMatch(refused.out, /status: clean/, field);
    const repaired = run(SYNC, ["sync", "--repo", dir], dir, dir);
    assert.equal(repaired.status, 0, `${field}: ${repaired.out}`);
    assert.deepEqual(readJson(gatePath).checks, good.checks, `${field}: the canonical list, every other check kept`);
    assert.equal(run(SYNC, ["sync", "--check", "--repo", dir], dir, dir).status, 0, field);
  }
});

test("L207 a regeneration keeps the app's own checks and scripts and a second render writes nothing", (t) => {
  const dir = sandbox(t);
  const scripts = {
    check: "rightkit-gate check --commit HEAD",
    custom: "rightkit-host-gate --to compile && node extra.mjs",
    deploy: "node deploy.mjs --to staging",
  };
  app(dir, { "package.json": JSON.stringify({ name: "x", private: true, scripts }) });
  const ownCheck = { id: "desktop-web", cmd: "node --test core", dir: ".", reads: ["core"] };
  fs.writeFileSync(path.join(dir, "gate.json"), JSON.stringify({ checks: [ownCheck] }, null, 2));
  const first = run(SYNC, ["sync", "--sync-doors", "--repo", dir], dir, dir);
  const gate = readJson(path.join(dir, "gate.json"));
  assert.deepEqual(gate.checks[0], { id: "standard", standard: true });
  assert.deepEqual(gate.checks.find((c) => c.id === "desktop-web"), ownCheck, "the app's own check is kept as written");
  const after = readJson(path.join(dir, "package.json")).scripts;
  // Good arm: the script the door owns is migrated.
  assert.equal(after.check, "rightkit-gate --to preflight --commit HEAD", first.out);
  // Defect arm: the scripts that carry the app's own actions are not rewritten, and a proposal is withheld with its name.
  assert.equal(after.custom, scripts.custom, "a custom script with an extra command survives");
  assert.equal(after.deploy, scripts.deploy, "an unrelated script survives");
  assert.equal(first.status, 1, first.out);
  assert.match(first.out, /blocker.*package\.json.*custom/);
  const second = run(SYNC, ["sync", "--sync-doors", "--repo", dir], dir, dir);
  assert.match(second.out, /wrote 0 file\(s\)/, "an idempotent second render");
  assert.deepEqual(readJson(path.join(dir, "gate.json")), gate);
});

test("L170 the real entry takes the four routes and refuses a selector that cannot match before any gate is asked", (t) => {
  const dir = sandbox(t);
  spawnSync("git", ["init", "-q"], { cwd: dir, env: env(dir) });
  const door = (...args) => run(DOOR, args, dir, dir);
  const help = door("--help");
  assert.equal(help.status, 0);
  for (const route of ["preflight", "compile", "ci", "ci-only"]) assert.match(help.out, new RegExp(`\\n  ${route} `), `the help names ${route}`);
  // Good arm: each route reaches the door's gate stage (no gate is installed on this host: nothing ran, and it says so).
  for (const route of ["preflight", "compile", "ci", "ci-only"]) {
    const r = door("--to", route);
    assert.equal(r.status, 2, route);
    assert.match(r.out, /the RustRight gate is not installed on this host[^]*nothing ran/, route);
  }
  // Defect arms: selectors and stages that cannot match the requested scope never reach the gate.
  for (const route of ["ci", "ci-only"]) {
    const r = door("--to", route, "--workspace", "app");
    assert.equal(r.status, 2);
    assert.match(r.out, new RegExp(`--to ${route}: the CI workflow runs the whole commit; it cannot be limited to a workspace`));
  }
  for (const args of [["--to", "compile", "--workspace"], ["--to", "compile", "--workspace="]]) {
    const r = door(...args);
    assert.equal(r.status, 2);
    assert.match(r.out, /--workspace needs a value/);
    assert.doesNotMatch(r.out, /not installed/);
  }
  for (const stage of ["package", "bogus"]) {
    const r = door("--to", stage);
    assert.equal(r.status, 2);
    assert.match(r.out, new RegExp(`unsupported stage --to ${stage}; use --to preflight, --to compile, --to ci, or --to ci-only`));
  }
});

const SYNC_CI = path.join(root, "packages/ci/cli/right-git.mjs");

// A stand-in for the GitHub service only: `gh repo view` says the repository is public (sync is public-only).
function ghShim(dir) {
  const shim = path.join(dir, "shim");
  fs.mkdirSync(shim);
  fs.writeFileSync(path.join(shim, "gh"), '#!/bin/sh\necho \'{"visibility":"PUBLIC"}\'\n', { mode: 0o755 });
  return { ...env(dir), PATH: `${shim}${path.delimiter}${process.env.PATH}` };
}
function rightGit(args, cwd, e) {
  const r = spawnSync(process.execPath, [SYNC_CI, ...args], { cwd, env: e, encoding: "utf8" });
  return { status: r.status, out: r.stdout + r.stderr };
}

test("L190 the real rendered hosted workflow pins the standard floor before app code, and a removed or altered floor is refused", (t) => {
  const dir = sandbox(t);
  const repo = path.join(dir, "repo");
  fs.mkdirSync(repo);
  const e = ghShim(dir);
  app(repo, {
    "package.json": JSON.stringify({ name: "fixture", version: "1.0.0", devDependencies: { "@rightkit/release": "0.6.103" }, packageManager: "pnpm@12.29.0" }),
    ".rightgit.json": JSON.stringify({ schemaVersion: 1, compile: "github-actions-only", matrix: { os: ["macos-15"], node: ["24"] }, packageManager: "pnpm@12.29.0", templateVersion: "1.0.0",
      profile: "rust-hybrid", gate: { path: "tools/gate" }, candidate: { os: ["macos-15"], buildScript: "b", checkScript: "c", artifactRoot: "t", admissionScript: "a", stageSummaryScript: "s" }, lanes: ["ci"] }),
  });
  const rendered = rightGit(["sync", repo], repo, e);
  assert.equal(rendered.status, 0, rendered.out);
  const file = path.join(repo, ".github/workflows/ci.yml");
  const text = fs.readFileSync(file, "utf8");
  assert.equal(rightGit(["drift", repo], repo, e).status, 0, "the rendered workflow is the manifest's");

  // Every job that runs the gate pins the floor first.
  const jobs = text.split(/\n  (?=[A-Za-z0-9_-]+:\n    )/).filter((block) => /RK_GATE|rightkit-gate --to/.test(block));
  assert.ok(jobs.length >= 1, "the workflow runs the gate somewhere");
  for (const block of jobs) {
    const floor = block.indexOf("<<'FLOOR'");
    const use = block.search(/\$RK_GATE|rightkit-gate --to/);
    assert.ok(floor >= 0 && floor < use, `a job runs the gate before pinning the floor:\n${block.slice(0, 200)}`);
  }

  // The floor's own script, taken from the rendered file, pins the exact checker path and digest, and refuses a missing checker.
  const script = text.match(/<<'FLOOR'\n([^]*?)\n\s*FLOOR\n/)[1].split("\n").map((l) => l.replace(/^ {10}/, "")).join("\n");
  const temp = path.join(dir, "runner-temp");
  const bin = path.join(temp, "gate-bin");
  const pin = () => spawnSync(process.execPath, ["--input-type=commonjs"], { env: { PATH: process.env.PATH, RUNNER_TEMP: temp }, input: script, encoding: "utf8" });
  fs.mkdirSync(bin, { recursive: true });
  assert.notEqual(pin().status, 0, "a missing checker is refused");
  assert.equal(fs.existsSync(path.join(temp, "gate-home", "floor.json")), false);
  const checker = path.join(bin, "gate-standard");
  for (const bytes of ["first checker", "altered checker"]) {
    fs.writeFileSync(checker, bytes);
    assert.equal(pin().status, 0);
    const pinned = readJson(path.join(temp, "gate-home", "floor.json"));
    assert.deepEqual(pinned.cmd, [checker]);
    assert.deepEqual(pinned.sha256, [(sha256Hex(bytes))]);
  }

  // Defect arm: the floor is removed from the workflow, or its program altered: drift refuses it and sync restores it.
  for (const [what, edit] of [["floor step removed", (s) => s.replace(/      - name: Build the pinned RustRight gate and name its home[^]*?"\$RUNNER_TEMP\/gate-bin\/gate-standard\$exe" \.\/standard\)\n/, "")],
    ["floor program altered", (s) => s.replaceAll('"gate-standard.exe" : "gate-standard"', '"gate-standard.exe" : "gate-other"')]]) {
    const edited = edit(text);
    assert.notEqual(edited, text, `${what}: the edit changed nothing`);
    fs.writeFileSync(file, edited);
    const drift = rightGit(["drift", repo], repo, e);
    assert.equal(drift.status, 1, `${what}: ${drift.out}`);
    assert.match(drift.out, /ci\.yml/, what);
    const fixed = rightGit(["sync", repo], repo, e);
    assert.equal(fixed.status, 0, `${what}: ${fixed.out}`);
    assert.equal(fs.readFileSync(file, "utf8"), text, `${what}: sync restores the rendered workflow`);
  }
});
function sha256Hex(bytes) {
  return crypto.createHash("sha256").update(bytes).digest("hex");
}

test("L168 a packaged copy with no origin/main is judged against the selected base given explicitly", (t) => {
  const dir = sandbox(t);
  const git = (...a) => { const r = spawnSync("git", a, { cwd: dir, env: env(dir), encoding: "utf8" }); assert.equal(r.status, 0, r.stderr); return r.stdout.trim(); };
  const commit = (msg) => git("-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-q", "-m", msg);
  git("init", "-q", "-b", "main");
  const crate = (version, fs) => fs_write("crates/rightkit-http/Cargo.toml", `[package]\nname = "rightkit-http"\nversion = "${version}"\n\n[dependencies]\nrightkit-fs = "${fs}"\n`);
  const fs_write = (rel, body) => { fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true }); fs.writeFileSync(path.join(dir, rel), body); };
  fs_write("Cargo.toml", '[workspace]\nmembers = ["crates/*"]\n\n[workspace.package]\nversion = "9.9.9"\n');
  fs_write("packages/release/rightkit-versions.json", JSON.stringify({ registry: { cargo: { "rightkit-http": "0.4.0" } } }));
  crate("0.4.0", "0.4.9");
  git("add", "-A");
  commit("published base");
  const base = git("rev-parse", "HEAD");
  assert.equal(spawnSync("git", ["rev-parse", "--verify", "--quiet", "origin/main"], { cwd: dir, env: env(dir) }).status, 1, "the copy has no origin/main");
  const preflight = (extra = {}) => {
    const r = spawnSync(process.execPath, [path.join(root, "scripts/preflight.mjs"), "--repo", dir, "--commit", "HEAD", "--only", "published-manifest-frozen"],
      { cwd: dir, env: { ...env(dir), ...extra }, encoding: "utf8" });
    return { status: r.status, out: r.stdout + r.stderr };
  };
  // Good arm: a requirement changed together with a raised version is accepted against the selected base.
  crate("0.4.1", "0.5.0");
  git("add", "-A");
  commit("a raised version");
  const raised = preflight({ RK_PUSH_BEFORE: base });
  assert.equal(raised.status, 0, raised.out);
  assert.match(raised.out, /passed 1 rules/);
  // Defect arm: the same requirement change at the published version is refused, with no origin/main to lean on.
  crate("0.4.0", "0.5.0");
  git("add", "-A");
  commit("a changed requirement at a published version");
  const refused = preflight({ RK_PUSH_BEFORE: base });
  assert.equal(refused.status, 1, refused.out);
  assert.match(refused.out, /rightkit-http 0\.4\.0 is published, and this push changes its RightKit requirements at that version \(rightkit-fs 0\.4\.9 -> 0\.5\.0\)/);
});
