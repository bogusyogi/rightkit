// Item 9 (docs/GATE-CONTRACT.md:32): commit and push run no gate and no local hook checks. RightKit writes no git hook; the
// code that installed and retired them was deleted (923c8c415). What stays: the tree carries no hook, the manual ownership
// scan, the protected policy bundle, the local-build grant and the refusal of the old push flag.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { localBuildGranted } from "./execution-policy.mjs";
import { POLICY_BUNDLE_ENTRYPOINTS, computePolicyBundle, scannerSourceFiles } from "./ownership-policy-bundle.mjs";
import { main as stagedMain, scanStaged } from "./ownership-staged.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(here, "..", "..");
const GATE = path.join(here, "bin", "rightkit-gate.mjs");
const RIGHT_RELEASE = path.join(here, "cli", "right-release.mjs");

// ---- scratch repositories ------------------------------------------------------------------------------------------

const roots = [];
test.after(() => { for (const dir of roots) { try { fs.rmSync(dir, { recursive: true, force: true }); } catch { /* best effort */ } } });
const scratch = (label) => { const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), `rk-item9-${label}-`))); roots.push(dir); return dir; };

/** git and node see no user, system or global configuration: a developer's own core.hooksPath cannot change a result. */
function isolatedEnv(home, extra = {}) {
  const globalConfig = path.join(home, "global.gitconfig");
  if (!fs.existsSync(globalConfig)) fs.writeFileSync(globalConfig, "[maintenance]\n\tauto = false\n");
  const inherited = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^(?:GIT_|RK_GATE_RUN$)/i.test(key)));
  return { ...inherited, HOME: home, USERPROFILE: home, GIT_CONFIG_GLOBAL: globalConfig, GIT_CONFIG_NOSYSTEM: "1", GIT_TERMINAL_PROMPT: "0", CI: "", GITHUB_ACTIONS: "", ...extra };
}

function makeRepo(t, label = "repo") {
  const home = scratch(`${label}-home`);
  const dir = scratch(label);
  const env = isolatedEnv(home);
  const git = (...args) => spawnSync("git", args, { cwd: dir, encoding: "utf8", env });
  assert.equal(git("init", "-q", "-b", "main").status, 0);
  for (const [key, value] of [["user.email", "t@example.test"], ["user.name", "t"], ["core.autocrlf", "false"]]) git("config", key, value);
  fs.writeFileSync(path.join(dir, "README.md"), "# app\n");
  git("add", "-A");
  assert.equal(git("commit", "-q", "-m", "base").status, 0);
  const write = (name, body, mode = 0o755) => { const file = path.join(dir, name); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, body); try { fs.chmodSync(file, mode); } catch { /* no modes here */ } return file; };
  const read = (name) => fs.readFileSync(path.join(dir, name), "utf8");
  const exists = (name) => fs.existsSync(path.join(dir, name));
  return { dir, home, env, git, write };
}

test("9.1 the RightKit tree has no .githooks/pre-push, no scripts/local-gate.mjs and its template commits no git hook", () => {
  for (const file of [".githooks/pre-push", "scripts/local-gate.mjs", "desktop-app-template/.githooks/pre-push"]) assert.equal(fs.existsSync(path.join(REPO, file)), false, `${file} must not exist`);
  assert.equal(fs.existsSync(path.join(REPO, ".githooks")), false, "RightKit commits no .githooks directory");
  assert.equal(fs.existsSync(path.join(REPO, "desktop-app-template", ".githooks")), false);
});

test("9.3 `right-release ownership --staged` stays as a manual command: it blocks a staged finding by hand", (t) => {
  const r = makeRepo(t, "staged");
  // A block-tier finding in the index, the scanner of the command with an injected catalog (the real one needs this host's trust roots).
  r.write("src/b.rs", "fn main() { fakeaudio::open(); }\n", 0o644);
  r.git("add", "src/b.rs");
  const manifest = { schema: 1, version: "t", internalOwners: [], capabilities: [{ package: "rightkit-audio", capability: "audio", fingerprints: [{ id: "audio.src.fake", type: "source", pattern: "fakeaudio::", codeOnly: true, extensions: [".rs"], tier: "block", usageContext: "test", tierReason: "test", policy: "test" }] }] };
  const lines = [];
  const code = stagedMain(["--app", r.dir], { print: (line) => lines.push(line), scanner: (root) => scanStaged(root, { manifest, trust: { trust: null, enrolled: false, pending: true } }) });
  assert.equal(code, 1, lines.join("\n"));
  assert.match(lines.join("\n"), /BLOCK audio\.src\.fake/);
  // The command is still wired into right-release.
  const help = spawnSync(process.execPath, [RIGHT_RELEASE, "--help"], { cwd: r.dir, encoding: "utf8", env: r.env });
  assert.match(help.stdout, /ownership --staged \[--app <dir>\] \[--json\]/);
});

test("9.3 the protected policy bundle still computes: every entry point exists, the retired hook step is not one, and computing it does not throw", () => {
  for (const entry of POLICY_BUNDLE_ENTRYPOINTS) assert.ok(fs.existsSync(path.join(here, entry)), `${entry} is listed in the protected bundle and must exist`);
  assert.ok(!POLICY_BUNDLE_ENTRYPOINTS.includes("ownership-hooks.mjs"), "the retired hook step carries no enforcement decision");
  const closure = scannerSourceFiles().map((f) => f.path);
  assert.ok(closure.includes("ownership-staged.mjs") && !closure.includes("ownership-hooks.mjs") && !closure.includes("hook-retirement.mjs"));
  const bundle = computePolicyBundle({ scannerVersion: "1" });
  assert.match(bundle.digest, /^[a-f0-9]{64}$/);
  assert.ok(bundle.files.length > 5);
});

test("9.5 .rightkit-local-build.json: the build/test/publish grant claims no pre-push authorization and admits this repository and no other", () => {
  const file = path.join(REPO, ".rightkit-local-build.json");
  const grant = JSON.parse(fs.readFileSync(file, "utf8"));
  assert.deepEqual(Object.keys(grant), ["repository", "allow", "queue", "approvedBy", "approved", "reason"]);
  assert.equal(grant.repository, "bogusyogi/rightkit");
  assert.equal(grant.allow, "build-test-publish");
  assert.equal(grant.queue, "when-free", "OD-35 as corrected: local builds when the machine is free");
  assert.equal(grant.approvedBy, "Adrian D'souza");
  assert.equal(grant.approved, "2026-10-14", "the grant date of AGENTS.md Commands and execution-policy.mjs, not the date of the disputed pre-push wording");
  assert.doesNotMatch(grant.reason, /pre-push|before push|2026-10-22|#911|static class A|focused scripts\/ci|generated-doc|mandatory/i, "no pre-push claim survives");
  // The consumers read only `repository` and `allow`: this gate's own reader.
  const clone = (name, origin, body) => {
    const dir = scratch(name);
    fs.mkdirSync(path.join(dir, ".git"));
    fs.writeFileSync(path.join(dir, ".git", "config"), `[remote "origin"]\n\turl = ${origin}\n`);
    fs.writeFileSync(path.join(dir, ".rightkit-local-build.json"), body);
    return dir;
  };
  assert.equal(localBuildGranted(clone("granted", "https://github.com/bogusyogi/rightkit.git", fs.readFileSync(file, "utf8"))), true, "the committed bytes still grant");
  assert.equal(localBuildGranted(clone("other-origin", "https://github.com/bogusyogi/pulse.git", fs.readFileSync(file, "utf8"))), false, "a different repository is granted nothing");
  assert.equal(localBuildGranted(clone("other-name", "https://github.com/bogusyogi/rightkit.git", JSON.stringify({ ...grant, repository: "bogusyogi/pulse" }))), false, "a grant naming another repository grants nothing");
  assert.equal(localBuildGranted(clone("other-allow", "https://github.com/bogusyogi/rightkit.git", JSON.stringify({ ...grant, allow: "build" }))), false);
  // The wording is irrelevant to the grant: no reader depends on `reason` or `approved`.
  assert.equal(localBuildGranted(clone("reworded", "https://github.com/bogusyogi/rightkit.git", JSON.stringify({ ...grant, reason: "x", approved: "1999-01-01" }))), true);
});

test("9.8 `rightkit-gate --pre-push` exits 2 as no command of the door, with the usage, and runs nothing", (t) => {
  const r = makeRepo(t);
  for (const args of [["--pre-push"], ["--pre-push", "--plan"], ["--plan", "--pre-push", "--base", "origin/main"]]) {
    const run = spawnSync(process.execPath, [GATE, ...args], { cwd: r.dir, encoding: "utf8", env: r.env });
    assert.equal(run.status, 2, args.join(" "));
    assert.ok(run.stderr.includes(`${JSON.stringify(args[0])} is not a command of the door; nothing ran`), run.stderr);
    assert.match(run.stderr, /usage: rightkit-gate/);
    assert.doesNotMatch(run.stdout, /plan:|scan\(s\)/);
  }
  const help = spawnSync(process.execPath, [GATE, "--help"], { encoding: "utf8" });
  assert.equal(help.status, 0);
  assert.doesNotMatch(help.stdout, /--pre-push/, "the usage no longer offers it");
});
