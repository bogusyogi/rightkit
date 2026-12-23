// Linux producer. The two records the archive's annex still had no test for, each driven through the real program as a child process:
//   LR10-5  scripts/ci/gate.mjs (the hosted gate) with packages/release/cross-targets.mjs: a host lints its own target only, so a crate that
//           bundles helper programs never gets a row for another operating system; the opt-in that would add one is refused.
//   S12.4-1 scripts/generate-index.mjs --check (the command behind preflight rule generated-docs): a hand-edited INDEX.md row and a commit
//           that reverted lines of a generated doc are refused; scripts/ci/main-green.mjs: a publish is judged on its own commit only.
// Stand-ins, said plainly: gate.mjs runs here with GITHUB_ACTIONS=true and RK_SCANS_JOB_RESULT=success and a stand-in `cargo` that only writes
// down the arguments it was given; main-green.mjs is given a stand-in GitHub API through a preloaded fetch. No network, no real compile,
// no global git config. What the real Tauri build says about a missing helper for a foreign target, and what GitHub does, is not observed.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const HOST_TARGET = "x86_64-unknown-linux-gnu";

const temp = (t, label) => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), `rk-annex-${label}-`)));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
};
const cleanEnv = (dir, extra = {}) => ({
  PATH: `${path.join(dir, "bin")}${path.delimiter}${path.dirname(process.execPath)}${path.delimiter}/usr/bin${path.delimiter}/bin`,
  HOME: dir, TMPDIR: dir, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: os.devNull, ...extra,
});
const run = (args, { cwd, env }) => {
  const r = spawnSync(process.execPath, args, { cwd, env, encoding: "utf8", timeout: 120000, maxBuffer: 64 * 1024 * 1024 });
  assert.ifError(r.error);
  return { status: r.status, stdout: r.stdout, stderr: r.stderr, text: r.stdout + r.stderr };
};
const gitIn = (dir, env) => (...args) => execFileSync("git", ["-c", "user.name=Annex", "-c", "user.email=annex@example.invalid", ...args], { cwd: dir, env, encoding: "utf8" }).trim();

// ---- LR10-5: a hosted gate scratch repository whose one crate bundles a helper program (tauri.conf.json bundle.externalBin) --------------
function gateRepo(t, gateConfig) {
  const dir = temp(t, "lr105");
  fs.mkdirSync(path.join(dir, "bin"));
  fs.mkdirSync(path.join(dir, "ci"));
  fs.mkdirSync(path.join(dir, "packages"));
  fs.cpSync(path.join(root, "scripts"), path.join(dir, "scripts"), { recursive: true });
  fs.cpSync(path.join(root, "packages/release"), path.join(dir, "packages/release"), { recursive: true });
  fs.symlinkSync(path.join(root, "node_modules"), path.join(dir, "node_modules"));
  fs.mkdirSync(path.join(dir, "crates/fx/src"), { recursive: true });
  fs.writeFileSync(path.join(dir, "Cargo.toml"), '[workspace]\nmembers = ["crates/fx"]\nresolver = "2"\n');
  fs.writeFileSync(path.join(dir, "crates/fx/Cargo.toml"), '[package]\nname = "fx"\nversion = "0.1.0"\nedition = "2021"\n[features]\ndefault = []\n');
  fs.writeFileSync(path.join(dir, "crates/fx/src/lib.rs"), "pub fn f() {}\n");
  fs.writeFileSync(path.join(dir, "crates/fx/tauri.conf.json"), JSON.stringify({ bundle: { externalBin: ["binaries/helper"] } }));
  fs.writeFileSync(path.join(dir, "Cargo.lock"), 'version = 4\n\n[[package]]\nname = "fx"\nversion = "0.1.0"\n');
  fs.writeFileSync(path.join(dir, "package.json"), '{"name":"fixture","private":true}\n');
  fs.writeFileSync(path.join(dir, "ci/gate.config.json"), JSON.stringify(gateConfig));
  const log = path.join(dir, "cargo-args.log");
  fs.writeFileSync(path.join(dir, "bin/cargo"), `#!/bin/sh\necho "$@" >> '${log}'\nexit 0\n`);
  fs.chmodSync(path.join(dir, "bin/cargo"), 0o755);
  const git = gitIn(dir, cleanEnv(dir));
  git("init", "-q");
  git("add", "-A");
  git("commit", "-qm", "base");
  const gate = () => {
    fs.rmSync(log, { force: true });
    const r = run(["scripts/ci/gate.mjs", "--select", "rust:fx", "--steps", "test"], { cwd: dir, env: cleanEnv(dir, { GITHUB_ACTIONS: "true", RK_SCANS_JOB_RESULT: "success" }) });
    return { ...r, rows: fs.existsSync(log) ? fs.readFileSync(log, "utf8").split("\n").filter(Boolean) : [] };
  };
  return { dir, gate, setConfig: (config) => fs.writeFileSync(path.join(dir, "ci/gate.config.json"), JSON.stringify(config)) };
}

function onlyHostRows(rows) {
  assert.ok(rows.length >= 3, `rows: ${rows.join(" | ")}`);
  assert.ok(rows.some((row) => /^clippy /.test(row)), "a lint row ran for the host");
  for (const row of rows) {
    const targets = [...row.matchAll(/--target[= ](\S+)/g)].map((m) => m[1]);
    assert.deepEqual([...new Set(targets)], [HOST_TARGET], `a row names a target other than the host: ${row}`);
  }
}

test("LR10-5 a crate that bundles helper programs is linted for the host target only, and a crossTargets opt-in for other operating systems is refused", (t) => {
  const repo = gateRepo(t, { rust: { fx: {} } });
  const control = repo.gate();
  assert.equal(control.status, 0, control.text);
  assert.match(control.stdout, /PASS rust:fx: .*clippy /);
  onlyHostRows(control.rows);
  assert.ok(!control.rows.some((row) => /windows|apple-darwin/.test(row)), "no row for Windows or macOS");
  // Break exactly one thing: ask for the Windows target, which is what made the helper-bundling app fail.
  repo.setConfig({ rust: { fx: { crossTargets: ["x86_64-pc-windows-gnu"] } } });
  const broken = repo.gate();
  assert.equal(broken.status, 1, broken.text);
  assert.match(broken.stderr, /ci\/gate\.config\.json crossTargets\/crossTargetsSkip is not allowed: a host checks its own target only/);
  assert.ok(!broken.rows.some((row) => /windows/.test(row)), `no row ran for Windows: ${broken.rows.join(" | ")}`);
});

test("LR10-5 the crossTargetsSkip opt-out is refused as well, so no config can switch the other-OS lint on or off per crate", (t) => {
  const repo = gateRepo(t, { rust: { fx: {} } });
  const control = repo.gate();
  assert.equal(control.status, 0, control.text);
  onlyHostRows(control.rows);
  repo.setConfig({ rust: { fx: { crossTargetsSkip: { "x86_64-pc-windows-gnu": "bundles helpers" } } } });
  const broken = repo.gate();
  assert.equal(broken.status, 1, broken.text);
  assert.match(broken.stderr, /crossTargets\/crossTargetsSkip is not allowed: a host checks its own target only/);
});

// ---- S12.4-1: generated docs -------------------------------------------------------------------------------------------------------
function docsRepo(t) {
  const dir = temp(t, "s1241");
  fs.mkdirSync(path.join(dir, "bin"));
  const repo = path.join(dir, "rightkit");
  fs.mkdirSync(path.join(repo, "crates/fx/src"), { recursive: true });
  fs.mkdirSync(path.join(repo, "packages/release"), { recursive: true });
  fs.mkdirSync(path.join(repo, "docs"));
  fs.writeFileSync(path.join(repo, "crates/fx/Cargo.toml"), '[package]\nname = "fx"\nversion = "0.1.0"\nedition = "2021"\n');
  for (const file of ["rightkit-versions.json", "rightkit-ownership.json", "ownership-mandatory-set.json"]) fs.copyFileSync(path.join(root, "packages/release", file), path.join(repo, "packages/release", file));
  for (const file of ["PORT-MATRIX.md", "port-matrix.html", "port-matrix.json"]) fs.copyFileSync(path.join(root, "docs", file), path.join(repo, "docs", file));
  const env = cleanEnv(dir);
  const generator = path.join(root, "scripts/generate-index.mjs");
  const written = run([generator, "--local-only", "--root", repo], { cwd: repo, env });
  assert.equal(written.status, 0, written.text);
  const git = gitIn(repo, env);
  git("init", "-q");
  git("add", "-A");
  git("commit", "-qm", "generated docs");
  return { repo, git, check: () => run([generator, "--check", "--root", repo], { cwd: repo, env }) };
}

test("S12.4-1 a hand-edited INDEX.md row is refused by the generated-docs check, and regenerating it makes the check pass again", (t) => {
  const d = docsRepo(t);
  const control = d.check();
  assert.equal(control.status, 0, control.text);
  assert.match(control.stdout, /generated docs are current \(INDEX\.md, docs\/CAPABILITY-MAP\.md\)/);
  const index = path.join(d.repo, "INDEX.md");
  const before = fs.readFileSync(index, "utf8");
  const edited = before.replace("| `fx` | crates.io | 0.1.0 | none recorded |", "| `fx` | crates.io | 0.1.0 | 0.1.0 |");
  assert.notEqual(edited, before, "the fx row was found");
  fs.writeFileSync(index, edited);
  d.git("commit", "-qam", "edit the INDEX row by hand");
  const refused = d.check();
  assert.equal(refused.status, 1, refused.text);
  assert.match(refused.stderr, /^DRIFT INDEX\.md: committed file differs from the generated output$/m);
  assert.doesNotMatch(refused.stderr, /DRIFT docs\/CAPABILITY-MAP\.md/);
  assert.match(refused.stderr, /Run: node rightkit\/scripts\/generate-index\.mjs/);
  assert.doesNotMatch(refused.stdout, /generated docs are current/);
  const again = run([path.join(root, "scripts/generate-index.mjs"), "--local-only", "--root", d.repo], { cwd: d.repo, env: cleanEnv(path.dirname(d.repo)) });
  assert.equal(again.status, 0, again.text);
  assert.equal(fs.readFileSync(index, "utf8"), before, "the generator restores the generated row");
  assert.equal(d.check().status, 0);
});

test("S12.4-1 a commit that reverts two lines of a generated doc is refused by name, and reverting that commit makes the check pass again", (t) => {
  const d = docsRepo(t);
  assert.equal(d.check().status, 0);
  const map = path.join(d.repo, "docs/CAPABILITY-MAP.md");
  const lines = fs.readFileSync(map, "utf8").split("\n");
  const at = lines.map((line, i) => (/^[A-Za-z]/.test(line) && line.length > 20 ? i : -1)).filter((i) => i >= 0);
  assert.ok(at.length >= 2, "the generated map has prose lines to change");
  lines[at[0]] = "an older wording of the first line";
  lines[at[1]] = "an older wording of the second line";
  fs.writeFileSync(map, lines.join("\n"));
  d.git("commit", "-qam", "revert two doc lines");
  const refused = d.check();
  assert.equal(refused.status, 1, refused.text);
  assert.match(refused.stderr, /^DRIFT docs\/CAPABILITY-MAP\.md: committed file differs from the generated output$/m);
  assert.doesNotMatch(refused.stderr, /DRIFT INDEX\.md/);
  d.git("revert", "--no-edit", "HEAD");
  const healed = d.check();
  assert.equal(healed.status, 0, healed.text);
  assert.match(healed.stdout, /generated docs are current/);
});

// ---- S12.4-1: main moves under a running publish ------------------------------------------------------------------------------------
// The failure was pushes moving main under running publishes. The protection is that a publish is bound to its own commit
// (GC-T23, GC-A03): its own gate-dispatched qualification must be green on that exact sha, and main's tip never decides.
const TIP = "b5010167ca359b9a50c781f4ebe4e232746d058e";
const MOVED = "1111111111111111111111111111111111111111";
const OTHER = "2222222222222222222222222222222222222222";
function publishGate(t) {
  const dir = temp(t, "main-green");
  const state = path.join(dir, "github-state.json");
  const preload = path.join(dir, "stand-in-github.mjs");
  fs.writeFileSync(preload, [
    'import fs from "node:fs";',
    "const reply = (body) => ({ ok: true, status: 200, json: async () => body });",
    "globalThis.fetch = async (url) => {",
    "  const state = JSON.parse(fs.readFileSync(process.env.RK_STAND_IN_STATE, 'utf8'));",
    "  if (state.apiError) return { ok: false, status: state.apiError, json: async () => ({}) };",
    "  if (String(url).includes('/actions/workflows/ci.yml/runs')) {",
    "    const sha = new URL(String(url)).searchParams.get('head_sha');",
    "    return reply({ workflow_runs: state.runs.filter((r) => !sha || r.head_sha === sha) });",
    "  }",
    "  return { ok: false, status: 404, json: async () => ({}) };",
    "};",
    "",
  ].join("\n"));
  const ciRun = (over = {}) => ({ id: 77, event: "workflow_dispatch", head_branch: "main", head_sha: TIP, status: "completed", conclusion: "success", created_at: "2026-11-25T07:00:00Z", ...over });
  const set = (runs, apiError) => fs.writeFileSync(state, JSON.stringify({ runs, apiError }));
  const publish = (...args) => run(["--import", pathToFileURL(preload).href, path.join(root, "scripts/ci/main-green.mjs"), ...args],
    { cwd: dir, env: cleanEnv(dir, { GITHUB_REPOSITORY: "bogusyogi/rightkit", RK_STAND_IN_STATE: state }) });
  return { set, ciRun, publish };
}

test("S12.4-1 a publish is bound to its own commit: main moving, red or mid-run never blocks it; its own run red, running, missing or a push run refuses it", (t) => {
  const g = publishGate(t);
  const ok = /main-green: the gate-dispatched ci run on commit b5010167ca359b9a50c781f4ebe4e232746d058e is green/;
  const refused = (r, reason) => { assert.equal(r.status, 1, r.text); assert.match(r.stdout, reason); assert.match(r.stdout, /RK_MAIN_NOT_GREEN/); assert.match(r.stdout, /Nothing was published\./); assert.doesNotMatch(r.stdout, /main-green: the gate-dispatched ci run/); };
  g.set([g.ciRun()]);
  const control = g.publish("--commit", TIP);
  assert.equal(control.status, 0, control.text);
  assert.match(control.stdout, ok);
  // A push lands: main has moved on to a commit with no run yet. The commit being published is unaffected.
  g.set([g.ciRun()]);
  const moved = g.publish("--commit", TIP);
  assert.equal(moved.status, 0, moved.text);
  assert.match(moved.stdout, ok);
  // Main's tip is red, or its run is mid-run: the published commit's own green run still decides.
  g.set([g.ciRun(), g.ciRun({ id: 78, head_sha: MOVED, conclusion: "failure", created_at: "2026-11-25T07:05:00Z" })]);
  assert.equal(g.publish("--commit", TIP).status, 0);
  g.set([g.ciRun(), g.ciRun({ id: 79, head_sha: MOVED, status: "in_progress", conclusion: null, created_at: "2026-11-25T07:06:00Z" })]);
  const midRun = g.publish("--commit", TIP);
  assert.equal(midRun.status, 0, midRun.text);
  assert.match(midRun.stdout, ok);
  // The commit's own run red, still going, missing or only a push run: refused, each with its own reason.
  g.set([g.ciRun({ conclusion: "failure" })]);
  refused(g.publish("--commit", TIP), /ci run 77 \(workflow_dispatch\) on commit b5010167ca359b9a50c781f4ebe4e232746d058e is failure/);
  g.set([g.ciRun({ status: "in_progress", conclusion: null })]);
  refused(g.publish("--commit", TIP), /ci run 77 \(workflow_dispatch\) on commit b5010167ca359b9a50c781f4ebe4e232746d058e is in_progress/);
  g.set([g.ciRun({ head_sha: MOVED })]);
  refused(g.publish("--commit", TIP), /commit b5010167ca359b9a50c781f4ebe4e232746d058e has no gate-dispatched ci run on main/);
  // A green push run on the commit does not qualify: ci has no push trigger and such a run compiled nothing.
  g.set([g.ciRun({ event: "push" })]);
  refused(g.publish("--commit", TIP), /no gate-dispatched ci run on main/);
  // An API error refuses.
  g.set([g.ciRun()], 500);
  refused(g.publish("--commit", TIP), /could not be read .*HTTP 500/);
  // No commit given: refused, never a fallback to main's tip.
  g.set([g.ciRun()]);
  refused(g.publish(), /no commit was given/);
});

test("S12.4-1 regression (#2386): main red on another package does not block a qualified commit's publish", (t) => {
  const g = publishGate(t);
  // 474ee9e8f's own gate-dispatched qualification is green; main's newest tip is red (a broken unrelated package) and ahead of it.
  const QUALIFIED = "474ee9e8f0000000000000000000000000000000";
  g.set([
    g.ciRun({ id: 49473830372, head_sha: QUALIFIED, created_at: "2026-12-15T09:00:00Z" }),
    g.ciRun({ id: 49480000001, head_sha: OTHER, conclusion: "failure", created_at: "2026-12-15T10:00:00Z" }),
  ]);
  const published = g.publish("--commit", QUALIFIED);
  assert.equal(published.status, 0, published.text);
  assert.match(published.stdout, /main-green: the gate-dispatched ci run on commit 474ee9e8f0+ is green/);
  assert.doesNotMatch(published.stdout, /RK_MAIN_NOT_GREEN/);
  // The red commit itself is still refused.
  const red = g.publish("--commit", OTHER);
  assert.equal(red.status, 1, red.text);
  assert.match(red.stdout, /RK_MAIN_NOT_GREEN: ci run 49480000001 \(workflow_dispatch\) on commit 2{40} is failure/);
});
