// SSOT rows L6, L83, L91, L93, L97 and L103 (batch preflight-a), driven as real processes on real files in a temporary
// folder: the door (`rightkit-gate`), the repository preflight (`scripts/preflight.mjs`) and `right-release sync`'s
// own command. The gate the door asks is a tripwire program (a stand-in that records every call and answers as the
// pinned gate does), so what is observed is what the door asks of it; the engine's own refusals are observed by the
// engine's end-to-end tests. No network, no global git configuration, no compiler.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { GATE_COMMIT } from "../../../packages/release/gate/gate-pin.mjs";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const doorEntry = path.join(root, "packages/release/bin/rightkit-gate.mjs");
const preflight = path.join(root, "scripts/preflight.mjs");
const syncCommand = path.join(root, "packages/release/app-sync-command.mjs");

function scratch(t) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-ssot-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}
const baseEnv = (dir) => ({ PATH: process.env.PATH, HOME: dir, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: os.devNull });
function gitIn(dir, env) {
  return (...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false", ...args], { cwd: dir, env, encoding: "utf8" }).trim();
}
function write(dir, rel, body) {
  fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true });
  fs.writeFileSync(path.join(dir, rel), body);
}

// A gate that writes down what it was asked and answers a passing preflight.
function tripwireGate(dir) {
  const bin = path.join(dir, "runner", "gate-bin");
  fs.mkdirSync(bin, { recursive: true });
  const log = path.join(bin, "calls.log");
  const sha = "a".repeat(40);
  const body = [
    "#!/bin/sh",
    `echo "$@" >> '${log}'`,
    `if [ "$1" = version ]; then echo 'simple-gate 0.5.0 ${GATE_COMMIT}'; exit 0; fi`,
    `to=check; commit=${sha}; prev=`,
    'for a in "$@"; do',
    '  [ "$prev" = --to ] && to=$a',
    `  [ "$prev" = --commit ] && case "$a" in ????????????????????????????????????????) commit=$a;; esac`,
    '  prev=$a',
    "done",
    `printf '{"status":"pass","to":"%s","commit":"%s","final":"pass","jobs":[],"class_a":{"status":"pass","counts":{"total":1,"cached":1,"ran":0,"failed":0},"checks":[{"id":"standard","status":"cached"}]}}\\n' "$to" "$commit"`,
    "exit 0", "",
  ].join("\n");
  fs.writeFileSync(path.join(bin, "gate"), body, { mode: 0o755 });
  return { gate: path.join(bin, "gate"), calls: () => (fs.existsSync(log) ? fs.readFileSync(log, "utf8").trim().split("\n") : []) };
}

function door(dir, tripwire, args) {
  const env = { ...baseEnv(dir), GITHUB_ACTIONS: "true", GATE_HOME: path.join(dir, "home"), RUNNER_TEMP: path.join(dir, "runner"), RK_GATE: tripwire.gate };
  const r = spawnSync(process.execPath, [doorEntry, ...args], { cwd: dir, env, encoding: "utf8", timeout: 60000 });
  assert.ifError(r.error);
  return { status: r.status, out: r.stdout, err: r.stderr };
}

test("L6 L103 the door refuses wrong flags and an unsupported stage before the gate is asked anything", t => {
  const dir = scratch(t);
  const app = path.join(dir, "app");
  fs.mkdirSync(app);
  gitIn(app, baseEnv(dir))("init", "-q");
  const gate = tripwireGate(dir);
  const refused = [
    [["--to", "preflight", "--unit", "ws1"], /--unit is not supported by the door; pass --workspace <id>/],
    [["--to", "preflight", "--unit", "a", "--unit", "b"], /--unit is not supported by the door/],
    [["--to", "compile", "--changed"], /--changed is not supported by the door/],
    [["--to", "compile", "--platform", "win"], /--platform is not supported by the door/],
    [["--to", "preflight", "--bogus"], /--bogus is not supported by the door/],
    [["--to", "preflight", "--worktree"], /--worktree is refused: /],
    [["--to", "preflight", "--commit"], /--commit needs a value/],
    [["--to", "preflight", "--commit", "a", "--commit", "b"], /--commit is given more than once|more than once/],
    [["--to", "package"], /unsupported stage --to package/],
  ];
  for (const [args, said] of refused) {
    const r = door(dir, gate, [...args, "--repo", app]);
    assert.equal(r.status, 2, args.join(" "));
    assert.match(r.err, said, args.join(" "));
    assert.equal(gate.calls().length, 0, `${args.join(" ")}: the gate was asked`);
  }
  // Good arm: the same door, a valid request. The gate is asked its version, then the request, and the commit
  // that was typed is forwarded as typed (the door invents none, and judges none: the gate refuses an unknown one).
  const made = "f".repeat(40);
  const good = door(dir, gate, ["--to", "preflight", "--repo", app, "--commit", made]);
  assert.equal(good.status, 0, good.err);
  const calls = gate.calls();
  assert.equal(calls[0], "version");
  assert.equal(calls.length, 2, calls.join("\n"));
  assert.ok(calls[1].startsWith(`ci ${app} --to check --commit ${made} --json`), calls[1]);
});

test("L91 L97 the preflight stage asks the gate for the check stage alone, and compile for build, never for packaging", t => {
  const dir = scratch(t);
  const app = path.join(dir, "app");
  fs.mkdirSync(app);
  gitIn(app, baseEnv(dir))("init", "-q");
  const gate = tripwireGate(dir);
  const asked = (args) => {
    const before = gate.calls().length;
    const r = door(dir, gate, [...args, "--repo", app]);
    assert.equal(r.status, 0, r.err);
    return gate.calls().slice(before).filter(line => !line.startsWith("version"));
  };
  const [preflightCall] = asked(["--to", "preflight"]);
  assert.match(preflightCall, /^ci \S+ --to check( |$)/);
  assert.doesNotMatch(preflightCall, /--to (build|package|ci)\b|package/);
  const [compileCall] = asked(["--to", "compile"]);
  assert.match(compileCall, /--to build( |$)/);
  assert.doesNotMatch(compileCall, /package/);
  const only = door(dir, gate, ["--to", "package", "--repo", app]);
  assert.equal(only.status, 2);
  assert.match(only.err, /unsupported stage --to package; use --to preflight, --to compile, --to ci, or --to ci-only/);
  assert.equal(gate.calls().filter(line => /package/.test(line)).length, 0, "no call named packaging");
});

function appFixture(t) {
  const dir = scratch(t);
  const env = baseEnv(dir);
  write(dir, "Cargo.toml", '[package]\nname = "demo"\nversion = "0.1.0"\nedition = "2021"\n');
  write(dir, "Cargo.lock", '# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 3\n\n[[package]]\nname = "demo"\nversion = "0.1.0"\n');
  write(dir, "src/lib.rs", "pub fn f() {}\n");
  write(dir, "right-release.config.mjs", "export default {};\n");
  const git = gitIn(dir, env);
  git("init", "-q", "-b", "main");
  git("add", "-A");
  git("commit", "-q", "-m", "fixture");
  // A compiler that writes down that it was started: the sync must never start one.
  const trip = path.join(dir, "..", path.basename(dir) + "-tools");
  fs.mkdirSync(trip);
  t.after(() => fs.rmSync(trip, { recursive: true, force: true }));
  const log = path.join(trip, "calls.log");
  for (const tool of ["cargo", "rustc", "pnpm"]) fs.writeFileSync(path.join(trip, tool), `#!/bin/sh\necho "${tool} $@" >> '${log}'\nexit 1\n`, { mode: 0o755 });
  return { dir, git, env: { ...env, PATH: trip + path.delimiter + env.PATH }, started: () => (fs.existsSync(log) ? fs.readFileSync(log, "utf8") : "") };
}

test("L6 a generated gate.json that is stale or missing its standard check is refused by sync --check, and no compiler is started", t => {
  const app = appFixture(t);
  const run = (...args) => spawnSync(process.execPath, [syncCommand, ...args, "--repo", app.dir], { cwd: app.dir, env: app.env, encoding: "utf8", timeout: 60000 });
  const stale = run("--check");
  assert.equal(stale.status, 1, stale.stdout + stale.stderr);
  assert.match(stale.stdout, /\[create\] gate\.json/);
  assert.match(stale.stdout, /status: \d+ managed drift item\(s\)/);
  const synced = run();
  assert.equal(synced.status, 0, synced.stderr);
  const clean = run("--check");
  assert.equal(clean.status, 0, clean.stdout);
  assert.match(clean.stdout, /status: clean/);
  // Drift of the generated plan: the standard check is taken out.
  const file = path.join(app.dir, "gate.json");
  const plan = JSON.parse(fs.readFileSync(file, "utf8"));
  assert.equal(plan.checks[0].standard, true);
  plan.checks = plan.checks.filter(check => !check.standard);
  fs.writeFileSync(file, JSON.stringify(plan, null, 2) + "\n");
  const drifted = run("--check");
  assert.equal(drifted.status, 1, drifted.stdout);
  assert.match(drifted.stdout, /\[update\] gate\.json/);
  assert.equal(app.started(), "", "a compiler or package manager was started by the sync");
});

test("L93 the citation check judges the pending range of a branch, not the trunk commits already judged, and names a bad citation", t => {
  const dir = scratch(t);
  const env = baseEnv(dir);
  const git = gitIn(dir, env);
  git("init", "-q", "-b", "main");
  write(dir, "docs/CONTRACT.md", "# Contract\n\n## C1\n");
  const commit = (file, body, message) => { write(dir, file, body); git("add", "-A"); git("commit", "-q", "-m", message); return git("rev-parse", "HEAD"); };
  commit("a.mjs", "export const a = 0;\n", "start (#1)\n\nContract: docs/CONTRACT.md#C1");
  git("checkout", "-q", "-b", "topic");
  const before = commit("b.mjs", "export const b = 0;\n", "branch work (#2)\n\nContract: docs/CONTRACT.md#C1");
  git("checkout", "-q", "main");
  const landed = commit("a.mjs", "export const a = 1;\n", "a trunk commit with no citation");
  git("update-ref", "refs/remotes/origin/main", landed);
  git("checkout", "-q", "topic");
  git("merge", "-q", "--no-edit", "main");
  const run = (head) => spawnSync(process.execPath, [preflight, "--repo", dir, "--commit", head, "--only", "commit-citations"], { cwd: dir, env: { ...env, RK_PUSH_BEFORE: before }, encoding: "utf8", timeout: 60000 });
  // Good arm: the branch's own commit is cited; the trunk's uncited commit came in with the merge and is not judged.
  const cited = commit("b.mjs", "export const b = 1;\n", "branch work again (#2)\n\nContract: docs/CONTRACT.md#C1");
  const ok = run(cited);
  assert.equal(ok.status, 0, ok.stdout + ok.stderr);
  assert.doesNotMatch(ok.stdout + ok.stderr, new RegExp(landed.slice(0, 12)));
  // Defect arms, each its own commit: no Contract line; a clause that does not exist; no issue.
  const noLine = commit("b.mjs", "export const b = 2;\n", "branch work with no contract line (#2)");
  let r = run(noLine);
  assert.equal(r.status, 1, r.stdout);
  assert.match(r.stdout, new RegExp(`commit ${noLine.slice(0, 12)} .*has no \`Contract: <file>#<section>\` line`));
  assert.doesNotMatch(r.stdout, new RegExp(landed.slice(0, 12)), "the trunk commit the merge brought in was judged");
  const noClause = commit("b.mjs", "export const b = 3;\n", "branch work citing a clause that is not there (#2)\n\nContract: docs/CONTRACT.md#C9");
  r = run(noClause);
  assert.equal(r.status, 1, r.stdout);
  assert.match(r.stdout, new RegExp(`commit ${noClause.slice(0, 12)} .*has no clause \\[C9\\]`));
  const noIssue = commit("b.mjs", "export const b = 4;\n", "branch work with no issue\n\nContract: docs/CONTRACT.md#C1");
  r = run(noIssue);
  assert.equal(r.status, 1, r.stdout);
  assert.match(r.stdout, new RegExp(`commit ${noIssue.slice(0, 12)} .*no issue`));
});

test("L83 a version already sealed from another commit is refused by the compile-tier preflight before any build tool starts", t => {
  const app = appFixture(t);
  const config = (version) => `export default {\n  app: "demo",\n  version: "${version}",\n};\n`;
  const manifest = (version, commit) => JSON.stringify({ schema: 1, releaseId: `demo-${version}-${commit.slice(0, 8)}`, app: "demo", version, commit });
  const other = "a".repeat(40);
  const run = (...extra) => spawnSync(process.execPath, [preflight, "--repo", app.dir, "--commit", app.git("rev-parse", "HEAD"), ...extra], { cwd: app.dir, env: app.env, encoding: "utf8", timeout: 120000 });
  // Good arm: the sealed set is of another version.
  write(app.dir, "right-release.config.mjs", config("1.2.3"));
  write(app.dir, `.right-release/sealed/demo-1.2.2-${other.slice(0, 8)}/win/release-manifest.json`, manifest("1.2.2", other));
  app.git("add", "-A");
  app.git("commit", "-q", "-m", "a release config and an older sealed set");
  let r = run("--only", "version-already-sealed");
  assert.equal(r.status, 0, r.stdout + r.stderr);
  // Defect arm: the version being built is already sealed from another commit.
  write(app.dir, `.right-release/sealed/demo-1.2.3-${other.slice(0, 8)}/win/release-manifest.json`, manifest("1.2.3", other));
  app.git("add", "-A");
  app.git("commit", "-q", "-m", "the same version sealed from another commit");
  r = run("--only", "version-already-sealed");
  assert.equal(r.status, 1, r.stdout + r.stderr);
  assert.match(r.stdout, new RegExp(`FAIL version-already-sealed \\(EC-01\\): right-release\\.config\\.mjs: demo version 1\\.2\\.3 is already sealed from commit ${other}`));
  assert.match(r.stdout, /fix: .*bump the version/);
  // It is a compile-tier rule: the default preflight refuses the same commit, with no rule named, and starts no builder.
  r = run();
  assert.equal(r.status, 1, r.stdout + r.stderr);
  assert.match(r.stdout, /FAIL version-already-sealed \(EC-01\)/);
  assert.equal(app.started(), "", "a compiler or package manager was started by the preflight");
  const listed = spawnSync(process.execPath, [preflight, "--list"], { cwd: root, env: app.env, encoding: "utf8" });
  assert.match(listed.stdout, /^version-already-sealed \(EC-01\) compile$/m);
});
