// Linux producer. Failures of the CI boundary (dispatch, workflow shape, planner, hosted conclusion), each driven through the
// real command as a process: `right-git install|sync|drift`, `scripts/ci/ci-plan.mjs`, `scripts/ci/ci-summary.mjs`,
// `scripts/ci/gate.mjs --plan`, `scripts/ci/workflow-contract.mjs`, and the door `packages/release/bin/rightkit-gate.mjs`.
// `gh` is a stand-in program (no GitHub is called). No network, no global git config, no cargo or pnpm.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { fileURLToPath } from "node:url";
import { parseYaml } from "../workflow-yaml.mjs";
import { TEST_COMMAND } from "../test-results.mjs";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const rightGit = path.join(root, "packages/ci/cli/right-git.mjs");
const door = path.join(root, "packages/release/bin/rightkit-gate.mjs");
const bareEnv = (dir, extra = {}) => ({ PATH: `${path.join(dir, "bin")}${path.delimiter}${path.dirname(process.execPath)}${path.delimiter}/usr/bin${path.delimiter}/bin`, HOME: dir, TMPDIR: dir,
  GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: os.devNull, ...extra });
const temp = (t, label) => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), `rk-ssot-${label}-`)));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.mkdirSync(path.join(dir, "bin"));
  return dir;
};
const script = (file, body) => { fs.writeFileSync(file, `#!/bin/sh\n${body}\n`); fs.chmodSync(file, 0o755); };
const run = (program, args, { cwd, env, input } = {}) => {
  const r = spawnSync(program, args, { cwd, env, input, encoding: "utf8", timeout: 120000, maxBuffer: 64 * 1024 * 1024 });
  assert.ifError(r.error);
  return { status: r.status, stdout: r.stdout, stderr: r.stderr, text: r.stdout + r.stderr };
};
const onKeys = (text) => { const on = parseYaml(text).on ?? {}; return typeof on === "string" ? [on] : Array.isArray(on) ? on : Object.keys(on); };

// ---- a repository the CLI may write workflows into (a stand-in `gh` says it is public; nothing is sent anywhere) ----------
function appRepo(t, label) {
  const dir = temp(t, label);
  script(path.join(dir, "bin/gh"), 'echo \'{"visibility":"PUBLIC"}\'');
  const repo = path.join(dir, "repo");
  fs.mkdirSync(repo);
  const env = bareEnv(dir);
  const git = (...args) => execFileSync("git", args, { cwd: repo, env, encoding: "utf8" }).trim();
  git("init", "-q");
  git("remote", "add", "origin", "https://github.com/o/r.git");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ name: "fixture", devDependencies: { "@rightkit/release": "0.6.102" } }));
  return { dir, repo, env, git, cli: (...args) => run(process.execPath, [rightGit, ...args], { cwd: repo, env }) };
}
const workflowsOf = (repo) => fs.readdirSync(path.join(repo, ".github/workflows")).sort().map((name) => ({ name, text: fs.readFileSync(path.join(repo, ".github/workflows", name), "utf8") }));

const HYBRID = { schemaVersion: 1, compile: "github-actions-only", profile: "rust-hybrid", lanes: ["ci"], matrix: { os: ["macos-15", "windows-2025"], node: ["26.15.0"] },
  packageManager: "pnpm@12.29.0", templateVersion: "1.0.0", gate: { path: "tools/gate" }, ciIncremental: true, rustCache: { workspaces: ["engine", "."] } };
const CUSTOM = (on) => ({ kind: "custom", on, runsOn: "ubuntu-24.04", steps: [{ name: "Build", shell: "bash", run: "echo build" }], artifact: { name: "out-{sha}", path: "dist/**" } });

test("L182 L198 right-git writes only workflow_dispatch for every lane, profile and workflows entry, and drift refuses a push trigger added to a committed workflow", (t) => {
  const node = appRepo(t, "node");
  const installed = node.cli("install", ".", "--lanes", "ci,qualification,package-smoke,release-candidate");
  assert.equal(installed.status, 0, installed.text);
  const hybrid = appRepo(t, "hybrid");
  fs.writeFileSync(path.join(hybrid.repo, ".rightgit.json"), JSON.stringify({ ...HYBRID,
    workflows: { custom: CUSTOM({ push: { branches: ["main"] }, pull_request: true, workflow_dispatch: true }), pushonly: CUSTOM({ push: true }), pr: { kind: "swift-host", on: { pull_request: true }, os: ["macos-15"], packages: ["packages/a"] } } }));
  const synced = hybrid.cli("sync", ".");
  assert.equal(synced.status, 0, synced.text);
  const files = [...workflowsOf(node.repo), ...workflowsOf(hybrid.repo)];
  assert.ok(files.length >= 8, `installed ${files.map((f) => f.name)}`);
  for (const { name, text } of files) {
    assert.ok(onKeys(text).length > 0, `${name} declares a trigger`);
    for (const key of ["push", "pull_request", "pull_request_target", "schedule"]) assert.ok(!onKeys(text).includes(key), `${name} must not have ${key}: ${onKeys(text)}`);
    assert.ok(onKeys(text).includes("workflow_dispatch"), `${name} is started by dispatch`);
  }
  for (const repo of [node, hybrid]) {
    const clean = repo.cli("drift", ".");
    assert.equal(clean.status, 0, clean.text);
    assert.match(clean.stdout, /drift=false/);
  }
  // The defect, as it stood on main: a push trigger written into a committed workflow.
  const target = path.join(node.repo, ".github/workflows/ci.yml");
  const before = fs.readFileSync(target, "utf8");
  const pushed = before.replace(/^on:\n/m, "on:\n  push:\n    branches: [main]\n");
  assert.notEqual(pushed, before);
  fs.writeFileSync(target, pushed);
  assert.ok(onKeys(pushed).includes("push"), "the broken file really has the trigger");
  const drift = node.cli("drift", ".");
  assert.equal(drift.status, 1, drift.text);
  assert.match(drift.stdout, /drift=true/);
  assert.match(drift.stdout, /mismatch: ci\.yml/);
  const repaired = node.cli("sync", ".");
  assert.equal(repaired.status, 0, repaired.text);
  assert.ok(!onKeys(fs.readFileSync(target, "utf8")).includes("push"), "sync writes the dispatch-only workflow back");
});

test("L182 L198 the committed publish workflow passes its contract and a push trigger in it is refused by name", (t) => {
  const dir = temp(t, "contract");
  const env = bareEnv(dir);
  const committed = path.join(root, ".github/workflows/publish.yml");
  const good = run(process.execPath, [path.join(root, "scripts/ci/workflow-contract.mjs"), committed], { cwd: root, env });
  assert.equal(good.status, 0, good.text);
  assert.match(good.stdout, /publish contract holds/);
  const text = fs.readFileSync(committed, "utf8");
  for (const [label, trigger] of [["push", "  push:\n    branches: [main]\n"], ["pull_request", "  pull_request:\n"]]) {
    const broken = path.join(dir, `publish-${label}.yml`);
    const edited = text.replace(/^on:\n/m, `on:\n${trigger}`);
    assert.notEqual(edited, text);
    fs.writeFileSync(broken, edited);
    const bad = run(process.execPath, [path.join(root, "scripts/ci/workflow-contract.mjs"), broken], { cwd: root, env });
    assert.equal(bad.status, 1, `${label}: ${bad.text}`);
    assert.match(bad.stderr, /violates the publish contract/);
    assert.match(bad.stderr, /must be triggered by workflow_dispatch only/);
  }
});

// ---- the planner, in a scratch repository made of the tracked CI files ------------------------------------------------------
const scratchRoots = [];
after(() => { for (const dir of scratchRoots) fs.rmSync(dir, { recursive: true, force: true }); });
let scratchMemo = null;
function scratch() {
  if (scratchMemo) return scratchMemo;
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-ssot-plan-")));
  scratchRoots.push(dir);
  const env = { PATH: `${path.dirname(process.execPath)}${path.delimiter}/usr/bin${path.delimiter}/bin`, HOME: dir, TMPDIR: dir, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: os.devNull };
  const git = (...args) => execFileSync("git", args, { cwd: dir, env, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }).trim();
  const tracked = execFileSync("git", ["ls-files", "-z", "--", ".github", "scripts", "ci", "packages", "crates", "Cargo.toml", "Cargo.lock", "package.json", "pnpm-workspace.yaml", "rust-toolchain.toml", "gate.json", "deny.toml", "swift"],
    { cwd: root, env, maxBuffer: 256 * 1024 * 1024 }).toString("utf8").split("\0").filter(Boolean);
  for (const file of tracked) {
    if (!fs.existsSync(path.join(root, file))) continue;
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.copyFileSync(path.join(root, file), path.join(dir, file));
  }
  git("init", "-q");
  git("add", "-A");
  const commit = (message) => { git("-c", "user.name=Gate", "-c", "user.email=gate@example.invalid", "commit", "-qm", message); return git("rev-parse", "HEAD"); };
  const base = commit("base");
  fs.appendFileSync(path.join(dir, "scripts/ci/ci-plan.mjs"), "\n// a planner edit\n");
  git("add", "-A");
  const planner = commit("planner edit");
  fs.appendFileSync(path.join(dir, "scripts/ci/gate.mjs"), "\n// a global input edit\n");
  git("add", "-A");
  const global = commit("planner and global edit");
  git("checkout", "-q", planner);
  scratchMemo = { dir, env, git, base, planner, global, at: (sha) => git("checkout", "-q", sha) };
  return scratchMemo;
}
const dispatchEnv = (s) => ({ ...s.env, GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REPOSITORY: "bogusyogi/rightkit", GITHUB_SHA: s.git("rev-parse", "HEAD"), RK_EXPECTED_SHA: s.git("rev-parse", "HEAD"), RK_EXPECTED_TREE: s.git("rev-parse", "HEAD^{tree}") });

test("L185 an edit to a planner file selects its qualifying units, and one beside a global input is refused with the reason, never planned empty", () => {
  const s = scratch();
  s.at(s.planner);
  const plan = run(process.execPath, ["scripts/ci/gate.mjs", "--plan", "--host", "linux", "--base", s.base], { cwd: s.dir, env: s.env });
  assert.equal(plan.status, 0, plan.text);
  const selection = JSON.parse(plan.stdout);
  assert.equal(selection.changedPaths, 1);
  assert.deepEqual(selection.rust.test, ["rightkit-chat-bridge"], "the planner edit selects the proof of its own crate");
  assert.ok(selection.rust.check.length > 0 && selection.npm.test.includes("packages/ci"), JSON.stringify(selection));
  assert.equal(selection.rust.all, false);
  // The same edit with a global input beside it: no plan, a reason, and nothing on stdout.
  s.at(s.global);
  const refused = run(process.execPath, ["scripts/ci/gate.mjs", "--plan", "--host", "linux", "--base", s.base], { cwd: s.dir, env: s.env });
  assert.equal(refused.status, 1, refused.text);
  assert.match(refused.stderr, /Rust global input\(s\) changed: scripts\/ci\/gate\.mjs; define reviewed coverage for the shared input before dispatch\. CI cannot expand a diff to every unit/);
  assert.equal(refused.stdout, "", "no empty plan is printed");
  // The whole planner (ci-plan.mjs) says the same for a gate start on that commit.
  const gateStart = run(process.execPath, ["scripts/ci/ci-plan.mjs"], { cwd: s.dir, env: dispatchEnv(s) });
  assert.equal(gateStart.status, 1, gateStart.text);
  assert.match(gateStart.stderr, /^ci-plan: gate --plan --host windows failed:[\s\S]*Rust global input\(s\) changed: scripts\/ci\/gate\.mjs/);
  assert.equal(gateStart.stdout, "");
  s.at(s.planner);
  const ok = run(process.execPath, ["scripts/ci/ci-plan.mjs"], { cwd: s.dir, env: dispatchEnv(s) });
  assert.equal(ok.status, 0, ok.text);
  assert.match(ok.stdout, /\| windows-2025 \| gate start \(diff from the parent commit\) [0-9a-f]{10} \| 1 \| /);
});

test("L182 the planner admits only a workflow dispatch: a push or pull request event is refused and plans nothing", () => {
  const s = scratch();
  s.at(s.planner);
  for (const event of ["push", "pull_request", "schedule"]) {
    const r = run(process.execPath, ["scripts/ci/ci-plan.mjs"], { cwd: s.dir, env: { ...dispatchEnv(s), GITHUB_EVENT_NAME: event } });
    assert.equal(r.status, 1, `${event}: ${r.text}`);
    assert.match(r.stderr, /ci-plan: CI admission requires a workflow dispatch/, event);
    assert.equal(r.stdout, "", `${event}: nothing is planned`);
  }
});

test("L184 the plan freezes each runner's own profile and target, and the summary refuses a plan frozen without them", (t) => {
  const s = scratch();
  s.at(s.planner);
  const out = temp(t, "summary");
  const evidenceFile = path.join(out, "evidence.json");
  const planned = run(process.execPath, ["scripts/ci/ci-plan.mjs", "--evidence-out", evidenceFile, "--out", path.join(out, "plan.json")], { cwd: s.dir, env: dispatchEnv(s) });
  assert.equal(planned.status, 0, planned.text);
  const evidence = JSON.parse(fs.readFileSync(evidenceFile, "utf8"));
  const outputs = JSON.parse(fs.readFileSync(path.join(out, "plan.json"), "utf8"));
  const target = { windows: "x86_64-pc-windows-msvc", macos: "aarch64-apple-darwin" };
  for (const host of ["windows", "macos"]) {
    const cargo = evidence.filter((job) => job.host === host).flatMap((job) => job.commands).filter((row) => row.command.startsWith("cargo "));
    assert.ok(cargo.length >= 5, `${host} plans cargo commands`);
    for (const row of cargo) assert.ok(row.command.includes(`--profile release --target ${target[host]}`), `${host}: ${row.command}`);
  }
  const sha = s.git("rev-parse", "HEAD");
  const verdict = (plan, label) => {
    const dir = path.join(out, label);
    fs.mkdirSync(dir);
    const planFile = path.join(dir, "plan.json");
    fs.writeFileSync(planFile, JSON.stringify(plan));
    // What each shard ran is the committed plan's own commands, with the runner's profile and target.
    for (const job of evidence) {
      const results = job.commands.map(({ unit, command }) => ({ unit, command, ok: true, code: 0, timedOut: false, seconds: 1, isTest: TEST_COMMAND.test(command), executed: 1, failed: 0, ignored: 0, skipped: 0, binaries: 1 }));
      fs.mkdirSync(path.join(dir, "ci-evidence", job.artifact), { recursive: true });
      fs.writeFileSync(path.join(dir, "ci-evidence", job.artifact, "summary.json"), JSON.stringify({ sha, host: job.host, selection: job.tokens, steps: job.steps, results,
        rows: [...new Set(results.map((r) => r.unit))].map((id) => ({ id, ok: true, known: false, failed: [], seconds: results.filter((r) => r.unit === id).length, skipped: 0 })) }));
    }
    const ok = { result: "success" };
    const needs = { "private-repo-guard": ok, plan: { result: "success", outputs: { windows_shard_count: outputs.windows_shard_count, windows_closure_count: outputs.windows_closure_count, macos_shard_count: outputs.macos_shard_count, macos_closure_count: outputs.macos_closure_count } },
      hygiene: ok, ownership: ok, "shards-windows": ok, "closure-windows": ok, "shards-macos": ok, "closure-macos": ok };
    return run(process.execPath, [path.join(s.dir, "scripts/ci/ci-summary.mjs")], { cwd: dir, env: { ...s.env, NEEDS: JSON.stringify(needs), EVIDENCE_PLAN: planFile, EVIDENCE_DIR: path.join(dir, "ci-evidence"), GITHUB_SHA: sha } });
  };
  const good = verdict(evidence, "good");
  assert.equal(good.status, 0, good.text);
  assert.match(good.stdout, /every required job passed; \d+ shard reports match this plan/);
  const strip = (pattern) => evidence.map((job) => ({ ...job, commands: job.commands.map((row) => ({ ...row, command: row.command.replace(pattern, "") })) }));
  // The runner still runs --profile release --target <host>; a plan frozen without the profile, or without the target, differs.
  for (const [label, plan] of [["no profile and target", strip(/ --profile release --target \S+/)], ["no target", strip(/ --target \S+/)], ["no profile", strip(/ --profile release/)]]) {
    const dir = path.join(out, label.replaceAll(" ", "-"));
    fs.mkdirSync(dir);
    const planFile = path.join(dir, "plan.json");
    fs.writeFileSync(planFile, JSON.stringify(plan));
    const reports = path.join(out, "good", "ci-evidence");
    const ok = { result: "success" };
    const needs = { "private-repo-guard": ok, plan: { result: "success", outputs: { windows_shard_count: outputs.windows_shard_count, windows_closure_count: outputs.windows_closure_count, macos_shard_count: outputs.macos_shard_count, macos_closure_count: outputs.macos_closure_count } },
      hygiene: ok, ownership: ok, "shards-windows": ok, "closure-windows": ok, "shards-macos": ok, "closure-macos": ok };
    const bad = run(process.execPath, [path.join(s.dir, "scripts/ci/ci-summary.mjs")], { cwd: dir, env: { ...s.env, NEEDS: JSON.stringify(needs), EVIDENCE_PLAN: planFile, EVIDENCE_DIR: reports, GITHUB_SHA: sha } });
    assert.equal(bad.status, 1, `${label}: ${bad.text}`);
    assert.match(bad.stderr, /ci-summary: .*command coverage differs from plan/, label);
  }
});

test("L145 the workflow limits keep the critical path inside 60 minutes: a missing limit or a 61 fails the route's own limits test", (t) => {
  const s = scratch();
  s.at(s.planner);
  const estimate = /G16 estimate \(job limits; queue time not counted\): .* = (\d+) minutes/.exec(run(process.execPath, ["scripts/ci/ci-plan.mjs"], { cwd: s.dir, env: dispatchEnv(s) }).stdout);
  assert.ok(estimate && Number(estimate[1]) <= 60, `the planner's own estimate: ${estimate?.[0]}`);
  const limits = () => run(process.execPath, ["--test", "scripts/ci/workflow-job-limits.test.mjs"], { cwd: s.dir, env: s.env });
  const good = limits();
  assert.equal(good.status, 0, good.text);
  const file = path.join(s.dir, ".github/workflows/ci.yml");
  const original = fs.readFileSync(file, "utf8");
  t.after(() => fs.writeFileSync(file, original));
  for (const [label, edit, message] of [
    ["a limit of 61", original.replace(/^( {4}timeout-minutes: )\d+$/m, "$161"), /above 60 and not on the list/],
    ["no limit", original.replace(/^ {4}timeout-minutes: \d+\n/m, ""), /no timeout-minutes/],
  ]) {
    assert.notEqual(edit, original, label);
    fs.writeFileSync(file, edit);
    const bad = limits();
    assert.notEqual(bad.status, 0, `${label}: ${bad.text}`);
    assert.match(bad.text, message, label);
  }
});

// ---- the door ---------------------------------------------------------------------------------------------------------------
test("L141 the retired JS controller's stages are gone from the entry", () => {
  for (const old of ["--class-a", "--full-a", "--unit"]) {
    const r = run(process.execPath, [door, old], { cwd: root, env: bareEnv(os.tmpdir()) });
    assert.equal(r.status, 2, old);
    assert.match(r.stderr, /is not a command of the door; nothing ran/, old);
  }
});


// ---- the installed incremental workflow: when it saves the gate's home, and under what key ------------------------------------
test("L135 L136 L142 L189 the installed ci workflow saves a newer snapshot only when the reported units changed, under a key of its own each run", (t) => {
  const app = appRepo(t, "cache");
  fs.writeFileSync(path.join(app.repo, ".rightgit.json"), JSON.stringify(HYBRID));
  const synced = app.cli("sync", ".");
  assert.equal(synced.status, 0, synced.text);
  const content = fs.readFileSync(path.join(app.repo, ".github/workflows/ci.yml"), "utf8");
  const step = (name) => {
    const at = content.indexOf(`      - name: ${name}`);
    assert.ok(at >= 0, `step "${name}" is installed`);
    const next = content.indexOf("\n      - ", at + 1);
    return content.slice(at, next < 0 ? undefined : next);
  };
  // A snapshot of every run: a key that names the run and attempt, restored through the prefix of its OS, gate and toolchain.
  const save = step("Save the gate's home for the next run");
  const key = /\n          key: (.+)/.exec(save)[1];
  assert.match(key, /-\$\{\{ github\.run_id \}\}-\$\{\{ github\.run_attempt \}\}$/, "an exact hit on an old key is never the only snapshot");
  assert.ok(step("Restore the gate's home of the newest default-branch run").endsWith(`          restore-keys: |\n            ${key.replace("-${{ github.run_id }}-${{ github.run_attempt }}", "")}-`));
  // The restore and the save name every path the gate reports, including the shared unit folder (not the retired layout).
  for (const field of ["cache_dir", "artifacts_dir", "builds_dir", "build_dir", "local_identities_file", "unit_use_dir"]) assert.ok(save.includes(`steps.gate-paths.outputs.${field}`), field);
  assert.doesNotMatch(save, /gate-home\/cargo-build|builds\/\*\/target/);
  const decision = step("Did the gate compile anything this run");
  const code = decision.split("node --input-type=commonjs <<'GATE_CHANGED'\n")[1].split("\n          GATE_CHANGED")[0].replace(/^ {10}/gm, "");
  const work = temp(t, "decision");
  const home = path.join(work, "home"), shared = path.join(work, "shared");
  const paths = { cache_dir: path.join(home, "cache"), artifacts_dir: path.join(home, "artifacts"), builds_dir: path.join(home, "builds"), build_dir: path.join(shared, "units"),
    local_identities_file: path.join(shared, "identities.json"), unit_use_dir: path.join(shared, "unit use") };
  fs.writeFileSync(path.join(work, "gate-cache-paths.json"), JSON.stringify(paths));
  const output = path.join(work, "github-output");
  const mark = (file, seconds) => { fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, "data"); fs.utimesSync(file, seconds, seconds); };
  const changed = () => {
    fs.writeFileSync(output, "");
    const r = run(process.execPath, ["--input-type=commonjs"], { input: code, env: { PATH: path.dirname(process.execPath), RUNNER_TEMP: work, GITHUB_OUTPUT: output } });
    assert.equal(r.status, 0, r.text);
    return fs.readFileSync(output, "utf8").trim();
  };
  const marker = path.join(work, "gate-home-restored");
  mark(marker, 100); // runner restored snapshot A at time 100
  mark(path.join(home, "builds/repo/src/lib.rs"), 110);
  mark(path.join(work, "gate-home/cargo-build/retired-layout-unit"), 120);
  assert.equal(changed(), "changed=false", "a restore that brought no compiled unit, and work in the retired layout, saves nothing: it is not warm");
  mark(path.join(paths.build_dir, "release/build/crate/unit"), 130);
  assert.equal(changed(), "changed=true", "the run produced B: a unit in the reported shared folder is saved under a new key");
  mark(marker, 140); // the next runner restores B
  for (const name of [".rustc_info.json", ".cargo-lock", ".cargo-build-lock"]) mark(path.join(paths.build_dir, name), 150);
  assert.equal(changed(), "changed=false", "a warm repeat of B writes only tool metadata and does not replace B");
  fs.rmSync(marker);
  mark(path.join(paths.build_dir, "release/build/crate/unit2"), 160);
  assert.equal(changed(), "changed=false", "no snapshot is decided without a completed restore");
});
