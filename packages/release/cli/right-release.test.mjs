// right-release runs the app check (../app-check.mjs) in-process before any command that compiles, packages, signs, ships or inspects a release starts a
// child. These tests run the real CLI as a process with a spy loaded in front of it: every child spawn is recorded and replaced by a
// no-op. Not run by `pnpm test` (its glob is the package root only); run it with: node --import ./test-support/broker-guard.mjs --test cli/right-release.test.mjs
import assert from "node:assert/strict";
import { withoutGit } from "../test-support/fixture-git.mjs";
import { execFileSync, spawnSync } from "../background-process.mjs";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { CHECKED_COMMANDS, RULES, addDays } from "../app-check.mjs";

const CLI = fileURLToPath(new URL("./right-release.mjs", import.meta.url));
const PACKAGE = path.resolve(path.dirname(CLI), "..");

// background-process.mjs is the one module every release child is launched through (the hidden-launch policy test enforces it), so the
// spy stands in for its spawn there: the stub re-exports the real module (loaded under a query string, which the hook does not match)
// and replaces spawn with a recorder that starts a no-op child instead of the command.
const REAL_BACKGROUND = pathToFileURL(fileURLToPath(new URL("../background-process.mjs", import.meta.url))).href;
const BACKGROUND_STUB = `export * from ${JSON.stringify(REAL_BACKGROUND + "?real")};
import { spawn as realSpawn } from ${JSON.stringify(REAL_BACKGROUND + "?real")};
import { appendFileSync } from "node:fs";
export function spawn(command, args, options) {
  appendFileSync(process.env.RK_CLI_SPY_LOG, JSON.stringify({ spawn: [command, ...(Array.isArray(args) ? args : [])], cwd: options?.cwd, appCheck: options?.env?.RK_APP_CHECK_FINDINGS }) + "\\n");
  return realSpawn(process.execPath, ["-e", "process.exit(0)"], { stdio: "ignore" });
}`;
const PRELOAD = `
import { registerHooks } from "node:module";
registerHooks({
  resolve(specifier, context, nextResolve) {
    if (/(^|\\/)background-process\\.mjs$/.test(specifier)) return { url: "data:text/javascript," + encodeURIComponent(${JSON.stringify(BACKGROUND_STUB)}), shortCircuit: true };
    return nextResolve(specifier, context);
  },
});
`;

const tmpDir = (t, prefix) => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
};
const git = (cwd, ...args) => withoutGit(cwd, args) ? "" : execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });

/** An app repository: green by default, red (a package.json script that runs right-release --skip-checks, G17) when asked. */
function app(t, { red = false } = {}) {
  const repo = tmpDir(t, "rk-cli-app-");
  fs.cpSync(apps[red] ??= makeApp(red), repo, { recursive: true, preserveTimestamps: true });
  return repo;
}
const apps = {};
/** Made once; every case gets a copy of its own. */
function makeApp(red) {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-cli-made-")));
  process.once("exit", () => fs.rmSync(repo, { recursive: true, force: true }));
  git(repo, "init", "-q");
  for (const [k, v] of [["user.email", "t@example.test"], ["user.name", "t"]]) git(repo, "config", k, v);
  fs.mkdirSync(path.join(repo, "sub"));
  fs.writeFileSync(path.join(repo, "sub", "right-release.config.mjs"), "export default {};\n");
  fs.writeFileSync(path.join(repo, "sub", "switches.json"), JSON.stringify({ schema: 1, app: "fixture", switches: [] })); // G20: a release config needs its switches inventory
  fs.mkdirSync(path.join(repo, "docs"));
  fs.writeFileSync(path.join(repo, "docs", "C.md"), "# app\n"); // G28: the contract section every fixture commit cites
  // A valid package (licence, lockfile): `check` runs class A too, and that is green here, so the app check alone decides.
  fs.writeFileSync(path.join(repo, "pnpm-lock.yaml"), "lockfileVersion: '9.0'\n\nsettings:\n  autoInstallPeers: true\n  excludeLinksFromLockfile: false\n\nimporters:\n\n  .: {}\n");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT", scripts: { ship: red ? "right-release build --skip-checks" : "right-release build" } }));
  // G28/G30 compare with the trunk: an empty first commit is origin/main, the app is the commit on top of it.
  git(repo, "commit", "-q", "--allow-empty", "-m", "base");
  git(repo, "update-ref", "refs/remotes/origin/main", "HEAD");
  commit(repo, "app");
  return repo;
}
function commit(repo, subject) {
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", `${subject} (#1)\n\nContract: docs/C.md#app`);
}
const makeRed = (repo) => { fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT", scripts: { ship: "right-release build --skip-checks" } })); };
const makeGreen = (repo) => { fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT", scripts: { ship: "right-release build" } })); };

let preload;
function runCli(t, cwd, args, { spy = true, env = {} } = {}) {
  if (!preload) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-cli-spy-"));
    process.on("exit", () => fs.rmSync(dir, { recursive: true, force: true }));
    preload = path.join(dir, "spy.mjs");
    fs.writeFileSync(preload, PRELOAD);
  }
  const log = path.join(tmpDir(t, "rk-cli-log-"), "calls.log");
  const inherited = { ...process.env };
  delete inherited.RK_APP_CHECK_FINDINGS;
  const result = spawnSync(process.execPath, [...(spy ? ["--import", pathToFileURL(preload).href] : []), CLI, ...args], { cwd, encoding: "utf8", env: { ...inherited, RK_CLI_SPY_LOG: log, ...env } });
  const calls = fs.existsSync(log) ? fs.readFileSync(log, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : [];
  return { status: result.status, stdout: result.stdout, stderr: result.stderr, spawns: calls.filter((c) => c.spawn).map((c) => c.spawn), findings: calls.map((c) => c.appCheck).filter(Boolean).flatMap((v) => JSON.parse(v)), calls };
}
const script = (name) => path.join(PACKAGE, name);

// Every command the check guards, with how it is invoked and what it starts when the check is green. A new entry in CHECKED_COMMANDS
// fails the coverage test below until it has a row here.
const GUARDED = [
  ["release", ["release", "--platform", "win"], { spawn: ["build-release.mjs", "--platform", "win"] }],
  ["build", ["build", "--platform", "win"], { spawn: ["build-release.mjs", "--platform", "win"] }],
  ["package", ["package", "--platform", "win"], { refused: /^right-release package: refused at entry: /m }],
  ["build-app", ["build-app", "--platform", "win"], { spawn: ["build-release.mjs", "--build-app", "--platform", "win"] }],
  ["journeys-build", ["journeys-build", "--dry-run"], { spawn: ["qa-journeys-build.mjs", "--dry-run"] }],
  ["windows-identity", ["windows-identity", "--dry-run"], { spawn: ["windows-identity.mjs", "--dry-run"] }],
  ["stage-xcframework", ["stage-xcframework", "--crate", "c", "--targets", "t", "--out", "x"], { spawn: ["stage-xcframework.mjs", "--crate", "c", "--targets", "t", "--out", "x"] }],
  ["sign-mac-files", ["sign-mac-files", "--dry-run"], { spawn: ["sign-mac-files.mjs", "--dry-run"] }],
  ["direct-release finalize", ["direct-release", "finalize", "--dry-run"], { spawn: ["direct-release-command.mjs", "finalize", "--dry-run"] }],
  ["qa", ["qa", "--stage", "source", "--platform", "win"], { spawn: ["release-qa-command.mjs", "--stage", "source", "--platform", "win"] }],
  // Host uploads are retired (d31df74a9, 59d9402fe) and package needs the gate's stored result (b582d3371): refused at entry.
  ["upload", ["upload", "--release", "r1", "--platform", "win", "--tier", "patch"], { refused: /^right-release: use ship --no-upload/m }],
  ["publish", ["publish", "--release", "r1", "--platform", "win", "--tier", "patch"], { refused: /^right-release publish: host uploads are retired/m }],
  ["publish-update", ["publish-update", "--release", "r1", "--platform", "win", "--tier", "patch"], { refused: /^right-release: use ship --no-upload/m }],
  ["github", ["github", "--release", "r1", "--tier", "patch", "--platform", "win", "--dry-run"], { spawn: ["github-release.mjs", "--release", "r1", "--tier", "patch", "--platform", "win", "--dry-run"] }],
  ["doctor", ["doctor", "--platform", "win"], { spawn: ["release.mjs", "--doctor", "--platform", "win"] }],
  ["sign-windows", ["sign-windows", "--platform", "win"], { spawn: ["sign-windows.mjs", "--platform", "win"] }],
  ["sign-updater", ["sign-updater", "--platform", "win"], { spawn: ["sign-updater.mjs", "--platform", "win"] }],
  ["create-mac-updater", ["create-mac-updater", "--platform", "mac"], { spawn: ["create-mac-updater.mjs", "--platform", "mac"] }],
  // The compile, package and signing commands the first version of the check left out (docs/PIPELINE-ARCHITECTURE.md P1).
  ["test", ["test", "--runner", "vitest", "--", "run"], { spawn: ["test-command.mjs", "--runner", "vitest", "--", "run"] }],
  ["web-build", ["web-build", "--dry-run"], { spawn: ["web-build.mjs", "--dry-run"] }],
  ["swift-package", ["swift-package", "mac-app", "--config", "swift-package.json"], { spawn: ["swift-package-command.mjs", "mac-app", "--config", "swift-package.json"] }],
  ["recipe-build", ["recipe-build", "--plan-file", "plan.json"], { spawn: ["recipe-build.mjs", "--plan-file", "plan.json"] }],
  ["assemble-app", ["assemble-app", "--platform", "mac", "--verify-staged"], { spawn: ["assemble-app-command.mjs", "--platform", "mac", "--verify-staged"] }],
  ["stage-sidecar", ["stage-sidecar", "--config", "right-release.config.mjs"], { spawn: ["stage-sidecar-command.mjs", "--config", "right-release.config.mjs"] }],
  ["sign-candidate", ["sign-candidate", "--platform", "win", "--artifact", "a", "--candidate-receipt", "r.json", "--out", "b.json"], { spawn: ["sign-candidate.mjs", "--platform", "win", "--artifact", "a", "--candidate-receipt", "r.json", "--out", "b.json"] }],
  // The add-on build runs target.build.cmd over HEAD.
  ["addon build", ["addon", "build", "--config", "sub/right-release.config.mjs", "--platform", "win"], { spawn: ["addon-command.mjs", "build", "--config", "sub/right-release.config.mjs", "--platform", "win"] }],
];

test("every command the check guards has a case below", () => {
  assert.deepEqual(GUARDED.map(([name]) => name).sort(), [...CHECKED_COMMANDS.keys()].sort());
});

// doctor does not stop on a red check: the findings travel to the doctor child, which prints them with its own and fails once (21a10a829).
function assertRed(name, result) {
  if (name === "doctor") {
    assert.equal(result.spawns.length, 1, result.stderr);
    assert.ok(result.findings.some((line) => line.startsWith("FAIL skip-checks (G17)")), `doctor's child gets the findings: ${result.findings}`);
    return;
  }
  assert.equal(result.status, 1, `${name}: ${result.stdout}${result.stderr}`);
  assert.deepEqual(result.calls, [], `${name}: no child was spawned`);
}
function assertGreen(name, expected, result) {
  if (expected.unknown) {
    assert.equal(result.status, 2, result.stderr);
    assert.ok(result.stderr.includes(`right-release: unknown command: ${expected.unknown}`), result.stderr);
    assert.deepEqual(result.calls, []);
    return;
  }
  assert.equal(result.status, 0, `${name}: ${result.stdout}${result.stderr}`);
  assert.equal(result.stderr, "", "a green check prints nothing");
  assert.deepEqual(result.findings, [], name);
  const [file, ...rest] = expected.spawn;
  assert.deepEqual(result.spawns, [[process.execPath, script(file), ...rest]]);
}

for (const [name, args, expected] of GUARDED) {
  if (expected.refused) {
    test(`${name}: refused at entry with exit 2, red or green, and starts nothing`, (t) => {
      for (const red of [true, false]) {
        const result = runCli(t, app(t, { red }), args);
        assert.equal(result.status, 2, result.stdout + result.stderr);
        assert.match(result.stderr, expected.refused);
        assert.deepEqual(result.calls, [], "nothing ran");
      }
    });
    continue;
  }
  test(`${name}: a red check starts nothing (doctor hands the findings to its child); a green one runs the command exactly as before`, (t) => {
    const red = runCli(t, app(t, { red: true }), args);
    assertRed(name, red);
    if (name !== "doctor") {
      assert.match(red.stderr, /^FAIL skip-checks \(G17\): package\.json:1 script "ship" runs right-release with --skip-checks$/m);
      assert.match(red.stderr, /^     fix: drop --skip-checks/m);
      assert.match(red.stderr, new RegExp(`^right-release ${name}: the app check found problems in .*; nothing was started\\.`, "m"));
      assert.equal(red.stdout, "", "stdout stays clean for the commands that print JSON");
    }
    assertGreen(name, expected, runCli(t, app(t), args));
  });
}

test("direct flags run build, so they are checked too; build --web is the build", (t) => {
  const direct = ["--platform", "win", "--tier", "patch"];
  const red = runCli(t, app(t, { red: true }), direct);
  assert.equal(red.status, 1);
  assert.deepEqual(red.calls, []);
  assert.match(red.stderr, /^right-release build: the app check found problems/m);
  assert.deepEqual(runCli(t, app(t), direct).spawns, [[process.execPath, script("build-release.mjs"), ...direct]]);
  const web = runCli(t, app(t, { red: true }), ["build", "--web", "--dry-run"]);
  assert.equal(web.status, 1);
  assert.deepEqual(web.calls, []);
  assert.deepEqual(runCli(t, app(t), ["build", "--web", "--dry-run"]).spawns, [[process.execPath, script("web-build.mjs"), "--dry-run"]]);
});

test("there is no flag that skips the check", (t) => {
  const repo = app(t, { red: true });
  for (const flag of ["--no-check", "--skip-check", "--skip-checks", "--check=false", "--force"]) {
    const result = runCli(t, repo, ["build", "--platform", "win", flag]);
    assert.equal(result.status, 1, flag);
    assert.deepEqual(result.calls, [], flag);
  }
  // asking for help starts at most the command's own script, which prints it and stops before acting; a version word after -- is no way past the check
  const own = (...args) => [[process.execPath, script("build-release.mjs"), ...args]];
  for (const [args, status, spawns] of [
    [["build", "--help"], 0, own("--help")],
    [["build", "--platform", "win", "--help"], 0, own("--platform", "win", "--help")],
    [["recipe-build", "--help"], 0, []],
    [["test", "--", "-v"], 1, []],
  ]) {
    const result = runCli(t, repo, args);
    assert.equal(result.status, status, args.join(" "));
    assert.deepEqual(result.spawns, spawns, args.join(" "));
  }
});

test("a baseline entry cannot excuse what the build refuses: switches-inventory fails build and doctor, and still passes right-release scan app-rules", (t) => {
  const repo = app(t);
  fs.rmSync(path.join(repo, "sub", "switches.json"));
  fs.mkdirSync(path.join(repo, ".rightkit"));
  // The CLI is a child process, so `now` cannot be injected: the entry is added today (UTC) and ends 30 days later, valid on any day it is run.
  const added = new Date().toISOString().slice(0, 10);
  fs.writeFileSync(path.join(repo, ".rightkit", "app-check-baseline.json"), JSON.stringify({ schema: 1, known: [{ id: "switches-inventory|sub/right-release.config.mjs|sub", issue: "app#9", added, sunset: addDays(added, 30) }] }));
  commit(repo, "baseline the missing inventory");
  git(repo, "update-ref", "refs/remotes/origin/main", "HEAD"); // an entry already on the trunk; a new one would need a person's approval
  // `check` is the gate's preflight now; `scan app-rules` is the app check itself (98ae420ec).
  const check = runCli(t, repo, ["scan", "app-rules"], { spy: false, env: { RK_RULE_TIER: "compile" } });
  assert.equal(check.status, 0, check.stdout + check.stderr);
  assert.match(check.stdout, /^KNOWN switches-inventory: /m);
  for (const args of [["build", "--platform", "win"], ["doctor", "--platform", "win"]]) {
    const result = runCli(t, repo, args);
    const refusal = /^FAIL switches-inventory \(G20\): .*\(the baseline lists it, but the build refuses it\)$/m;
    if (args[0] === "doctor") {
      assert.match(result.findings.join("\n"), refusal);
      continue;
    }
    assert.equal(result.status, 1, args[0]);
    assert.deepEqual(result.calls, [], args[0]);
    assert.match(result.stderr, refusal);
  }
});

test("build, packaging, addon build and the signing commands check HEAD; doctor, test, the staging commands and sign-mac-files check what a compile would see", (t) => {
  const worktree = (name) => CHECKED_COMMANDS.get(name) === "worktree";
  assert.deepEqual(GUARDED.map(([name]) => name).filter(worktree).sort(), ["doctor", "sign-mac-files", "stage-sidecar", "stage-xcframework", "test"]);
  const reached = GUARDED.filter(([, , expected]) => !expected.refused);
  // HEAD is red, the tree on disk is fixed and uncommitted: the commands that read HEAD refuse, the others go on.
  const headRed = app(t, { red: true });
  makeGreen(headRed);
  for (const [name, args, expected] of reached) {
    const result = runCli(t, headRed, args);
    if (worktree(name)) assertGreen(name, expected, result);
    else assertRed(name, result);
  }
  // The other way round: HEAD is green, the tree on disk has an uncommitted red edit.
  const treeRed = app(t);
  makeRed(treeRed);
  for (const [name, args, expected] of reached) {
    const result = runCli(t, treeRed, args);
    if (worktree(name)) assertRed(name, result);
    else assertGreen(name, expected, result);
  }
});

test("recipe-build checks the repository of --app-root, from any working directory; the flags of the other new commands make no difference", (t) => {
  const repo = app(t, { red: true });
  const elsewhere = tmpDir(t, "rk-cli-elsewhere-");
  const red = runCli(t, elsewhere, ["recipe-build", "--plan-file", "plan.json", "--app-root", repo]);
  assert.equal(red.status, 1);
  assert.deepEqual(red.calls, []);
  assert.match(red.stderr, /^FAIL skip-checks \(G17\)/m);
  assert.match(red.stderr, /^right-release recipe-build: the app check found problems in /m);
  makeGreen(repo);
  commit(repo, "green");
  const green = runCli(t, elsewhere, [`recipe-build`, "--app-root", repo, "--plan-file", "plan.json"]);
  assert.equal(green.status, 0, green.stderr);
  assert.deepEqual(green.spawns, [[process.execPath, script("recipe-build.mjs"), "--app-root", repo, "--plan-file", "plan.json"]]);
  // --check, --list and --dry-run only change what the command does after the check; none of them is a way past it
  makeRed(repo);
  commit(repo, "red again");
  for (const args of [["stage-sidecar", "--check"], ["test", "--list"], ["web-build", "--dry-run"], ["swift-package", "msix", "--dry-run", "--config", "swift-package.json"], ["sign-candidate", "--dry-run"]]) {
    const result = runCli(t, repo, args);
    assert.equal(result.status, 1, args.join(" "));
    assert.deepEqual(result.calls, [], args.join(" "));
  }
});

test("--config picks the repository: the git top-level of the config's folder, from any working directory", (t) => {
  const repo = app(t, { red: true });
  const elsewhere = tmpDir(t, "rk-cli-elsewhere-");
  const config = path.join(repo, "sub", "right-release.config.mjs");
  for (const args of [["doctor", "--config", config], ["doctor", `--config=${config}`]]) {
    assertRed("doctor", runCli(t, elsewhere, args));
  }
  // A relative --config resolves against the working directory.
  assertRed("doctor", runCli(t, repo, ["doctor", "--config", "sub/right-release.config.mjs"]));
  makeGreen(repo);
  commit(repo, "green");
  const green = runCli(t, elsewhere, ["doctor", "--config", config]);
  assert.equal(green.status, 0, green.stderr);
  assert.deepEqual(green.findings, []);
  assert.deepEqual(green.spawns, [[process.execPath, script("release.mjs"), "--doctor", "--config", config]]);
});

test("a guarded command outside any git repository exits 1 and starts nothing: the check cannot run", (t) => {
  const outside = tmpDir(t, "rk-cli-nogit-");
  const result = runCli(t, outside, ["build", "--platform", "win"]);
  assert.equal(result.status, 1);
  assert.deepEqual(result.calls, []);
  assert.match(result.stderr, /^right-release build: the app check needs a git repository and .* is not inside one; nothing was started$/m);
});

test("commands the check does not guard run on a red repository, and so do the report forms of guarded ones", (t) => {
  const repo = app(t, { red: true });
  const cases = [
    [["cache", "status"], ["cache-command.mjs", "status"]],
    [["deps", "--check"], ["deps.mjs", "--check"]],
    [["qa", "audit"], ["release-qa-command.mjs", "audit"]],
    // dmg takes --app/--out paths, compiles nothing and has no repository (app-check.mjs UNCHECKED_COMMANDS, proved in app-check.test.mjs)
    [["dmg", "build", "--app", "x.app", "--out", "x.dmg"], ["dmg-build.mjs", "build", "--app", "x.app", "--out", "x.dmg"]],
    // the other forms of addon compile nothing: only `addon build` is guarded
    [["addon", "doctor", "--config", "sub/right-release.config.mjs", "--platform", "win"], ["addon-command.mjs", "doctor", "--config", "sub/right-release.config.mjs", "--platform", "win"]],
    [["addon", "upload", "--config", "sub/right-release.config.mjs", "--platform", "win", "--tier", "patch", "--dry-run"], ["addon-command.mjs", "upload", "--config", "sub/right-release.config.mjs", "--platform", "win", "--tier", "patch", "--dry-run"]],
    [["addon", "adopt", "--lock", "addon.lock.json", "--output", "out", "--platform", "win"], ["addon-command.mjs", "adopt", "--lock", "addon.lock.json", "--output", "out", "--platform", "win"]],
    [["publish", "cargo", "--crate", "rightkit-x", "--dry-run"], ["publish-cargo.mjs", "--crate", "rightkit-x", "--dry-run"]],
    [["--version"], ["release.mjs", "--version"]],
  ];
  for (const [args, [file, ...rest]] of cases) {
    const result = runCli(t, repo, args);
    assert.equal(result.status, 0, `${args.join(" ")}: ${result.stderr}`);
    assert.deepEqual(result.spawns, [[process.execPath, script(file), ...rest]], args.join(" "));
  }
  const suite = runCli(t, repo, ["doctor", "--all"]);
  assert.equal(suite.status, 0, suite.stderr);
  assert.deepEqual(suite.spawns, [[process.execPath, script("release.mjs"), "--doctor", "--all"]], "doctor --all is the suite, not an app");
});

test("dmg build has no repository: it dispatches from a directory that is no git repository, which is why the check cannot guard it", (t) => {
  const outside = tmpDir(t, "rk-cli-nogit-");
  const args = ["dmg", "build", "--app", "x.app", "--out", "x.dmg", "--volname", "X"];
  const result = runCli(t, outside, args);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.spawns, [[process.execPath, script("dmg-build.mjs"), ...args.slice(1)]]);
  // the guarded commands, from the same directory, cannot run their check and start nothing
  for (const guarded of [["addon", "build", "--platform", "win"], ["sign-mac-files", "--dry-run"]]) {
    const refused = runCli(t, outside, guarded);
    assert.equal(refused.status, 1, guarded.join(" "));
    assert.deepEqual(refused.calls, [], guarded.join(" "));
    assert.match(refused.stderr, new RegExp(`^right-release ${guarded[0] === "addon" ? "addon build" : guarded[0]}: the app check needs a git repository`, "m"));
  }
});

test("scan app-rules: exit 1 red and 0 green on the committed HEAD; check --list names every app rule", (t) => {
  const repo = app(t, { red: true });
  // `right-release check` is the gate's preflight; `scan app-rules` is the app check it runs (98ae420ec). Real children, so no spawn spy.
  const scan = () => runCli(t, repo, ["scan", "app-rules"], { spy: false, env: { RK_RULE_TIER: "compile" } });
  const red = scan();
  assert.equal(red.status, 1, red.stdout + red.stderr);
  assert.match(red.stdout, /^FAIL skip-checks \(G17\): package\.json:1 /m);
  assert.match(red.stdout, /^check: 1 problem\(s\) in \w{12} \(\d+ rules, compile tier, /m);
  makeGreen(repo);
  assert.equal(scan().status, 1, "the committed HEAD is still red");
  commit(repo, "green");
  const green = scan();
  assert.equal(green.status, 0, green.stdout + green.stderr);
  const list = runCli(t, repo, ["check", "--list"], { spy: false });
  assert.equal(list.status, 0);
  assert.match(list.stdout, /^qa-platform \(G13\) compile$/m);
  assert.equal(list.stdout.trim().split("\n").length, RULES.length);
});

test("the help text for doctor names --inspect and --strict as release.mjs defines them, and that --admission does nothing", (t) => {
  const help = runCli(t, tmpDir(t, "rk-cli-help-"), ["--help"]).stdout;
  const doctor = /^  doctor \[--platform mac\|win\][^\n]*\n(?:\s{20,}[^\n]*\n)+/m.exec(help)?.[0] ?? "";
  assert.match(doctor, /^  doctor \[--platform mac\|win\] \[--gates\] \[--inspect\] \[--strict\]$/m);
  assert.match(doctor, /--gates also runs the build's pre-build source gates/);
  assert.match(doctor, /--inspect lists admission findings \(newer RightKit versions\) as information instead of refusing them/);
  assert.match(doctor, /--strict makes a row that could not run on this host \(NOT RUN\) a blocking problem/);
  assert.match(doctor, /--admission is still accepted and does nothing \(admission is the default\); it cannot be combined with --inspect/);
  // what the help says is what release.mjs does: the flags exist there, and --inspect with --admission is a usage error
  const release = fs.readFileSync(path.join(PACKAGE, "release.mjs"), "utf8");
  for (const flag of ["--inspect", "--strict", "--admission"]) assert.ok(release.includes(`arg === "${flag}"`), `${flag} is a release.mjs flag`);
  assert.match(release, /--inspect and --admission contradict each other/);
});
