import assert from "node:assert/strict";
import os from "node:os";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { managedInputs, selectedRange, sourceRepositoryName } from "./gate-preflight.mjs";
import { parseYaml } from "./workflow-yaml.mjs";
import { RULES } from "../preflight.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (file) => fs.readFileSync(path.join(root, file), "utf8");
const jobs = new Map([["ci.yml", { jobs: { plan: {}, summary: {} } }]]);

function parseTomlChecks(src) {
  return src.split(/^\[\[check\]\]\s*$/m).slice(1).map((raw) => {
    const block = raw.split(/^\[/m)[0];
    const str = (k) => new RegExp(`^${k}\\s*=\\s*"((?:\\\\.|[^"\\\\])*)"`, "m").exec(block)?.[1]?.replace(/\\"/g, '"') ?? null;
    const bool = (k) => new RegExp(`^${k}\\s*=\\s*(true|false)\\b`, "m").exec(block)?.[1] === "true";
    const listRaw = /^reads\s*=\s*\[([\s\S]*?)\]/m.exec(block)?.[1] ?? "";
    const reads = [...listRaw.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
    return { id: str("id"), cmd: str("cmd"), reads_commit: bool("reads_commit"), reads };
  });
}

test("the managed gate requires the full repository rules and declared CI inputs", () => {
  const checks = parseTomlChecks(read(".gate.toml"));
  const steps = checks.filter((step) => step.id === "repository-preflight");
  assert.equal(steps.length, 1);
  assert.equal(steps[0].reads_commit, true);
  assert.equal(steps[0].cmd, "node scripts/ci/gate-preflight.mjs");
  for (const input of [".github", "scripts", "packages", "crates", "docs", ".gate.toml", "ci", "Cargo.lock", "pnpm-lock.yaml"]) {
    assert.ok(steps[0].reads.includes(input), `missing input ${input}`);
  }
});

function history(t) {
  const dir = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "rk-preflight-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", args, { cwd: dir, encoding: "utf8" }).trim();
  git("init", "-q");
  for (const message of ["parent", "selected"]) {
    git("-c", "user.name=Preflight", "-c", "user.email=preflight@example.invalid", "-c", "commit.gpgsign=false",
      "commit", "--allow-empty", "-qm", message);
  }
  return { dir, git, commit: git("rev-parse", "HEAD"), parent: git("rev-parse", "HEAD^1") };
}


test("a selected check compares its own first parent and refuses a foreign or missing head", (t) => {
  const { dir, commit, parent } = history(t);
  assert.deepEqual(selectedRange(dir, commit), { commit, parent });
  assert.throws(() => selectedRange(dir, parent), /GATE_COMMIT/);
  assert.throws(() => selectedRange(dir, ""), /GATE_COMMIT/);
});

test("Windows path checks resolve the source origin when the managed copy has no remote", (t) => {
  const { dir, git } = history(t);
  const release = path.join(dir, "packages", "release");
  assert.throws(() => sourceRepositoryName(release), /GitHub source origin/);
  git("remote", "add", "origin", "https://github.com/bogusyogi/rightkit.git");
  assert.equal(sourceRepositoryName(release), "rightkit");
});

test("the managed executable resolves the source parser and rejects a tree-only cache before running checks", (t) => {
  const { dir: copy, commit, parent } = history(t);
  const link = ".git/objects/info/alternates";
  const objects = fs.existsSync(path.join(root, link)) ? read(link).trim() : path.join(root, ".git", "objects");
  fs.mkdirSync(path.join(copy, ".git", "refs"), { recursive: true });
  fs.mkdirSync(path.dirname(path.join(copy, link)), { recursive: true });
  fs.writeFileSync(path.join(copy, ".git", "HEAD"), commit + "\n");
  fs.writeFileSync(path.join(copy, link), objects + "\n");
  const env = { ...process.env, GATE_COMMIT: commit, GATE_LANE: "check" };
  // A depth-one checkout cannot support a committed diff. At depth two
  // Git can answer the same HEAD^ and merge-base queries as pushRange.
  const boundary = path.join(copy, ".git", "shallow");
  fs.writeFileSync(boundary, commit + "\n");
  assert.throws(() => managedInputs(copy, env), /first parent/);
  fs.writeFileSync(boundary, parent + "\n");
  execFileSync("git", ["merge-base", "--is-ancestor", parent, commit], { cwd: copy });
  assert.deepEqual(managedInputs(copy, env), { commit, parent, release: path.resolve(objects, "../../packages/release") });
  for (const dir of ["scripts", "packages/release"]) {
    fs.cpSync(path.join(root, dir), path.join(copy, dir), {
      recursive: true,
      filter: (file) => !file.split(path.sep).includes("node_modules") && !file.endsWith(".test.mjs") &&
        (fs.statSync(file).isDirectory() || /\.(mjs|json|toml)$/.test(file)),
    });
  }
  delete env.NODE_TEST_CONTEXT; // A new test runner must execute its own tests, not defer to the parent.
  const unbound = read(".gate.toml").replace("reads_commit = true\n", "");
  fs.writeFileSync(path.join(copy, ".gate.toml"), unbound);
  const invoke = (lane) => spawnSync(process.execPath, ["scripts/ci/gate-preflight.mjs"], {
    env: { ...env, GATE_LANE: lane, RK_RELEASE_PACKAGE_ROOT: copy }, cwd: copy, encoding: "utf8",
  });
  const wrong = invoke("build");
  assert.equal(wrong.status, 1, wrong.stderr);
  assert.match(wrong.stderr, /run through the managed gate/);
  const managed = invoke("check");
  assert.equal(managed.status, 1, managed.stderr);
  assert.match(managed.stderr, /bound to the selected commit/);
  assert.equal(fs.readFileSync(path.join(copy, ".git", "HEAD"), "utf8"), commit + "\n");
  assert.equal(fs.existsSync(path.join(copy, "packages/release/node_modules")), false);
  fs.writeFileSync(path.join(copy, link), objects + "\n" + objects + "\n");
  assert.throws(() => managedInputs(copy, env), /source Git object directory/);
});

// End to end: the real preflight step on a scratch clone of this repository, as the gate runs it for a build that names a workspace.
test("a named build's preflight refuses a private key planted in the named folder, and passes without it", { timeout: 600_000 }, (t) => {
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
  const objects = path.resolve(root, git(root, "rev-parse", "--git-common-dir"), "objects");
  if (fs.existsSync(path.join(path.dirname(objects), "shallow"))) return t.skip("a shallow checkout has no parent commit to compare");
  const copy = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "planted-key-"));
  t.after(() => fs.rmSync(copy, { recursive: true, force: true }));
  // An empty repository that borrows this one's objects: the files of HEAD, no second copy of the history.
  git(copy, "init", "-q");
  fs.writeFileSync(path.join(copy, ".git/objects/info/alternates"), objects + "\n");
  git(copy, "reset", "-q", "--hard", git(root, "rev-parse", "HEAD"));
  const preflight = () => {
    const env = { ...process.env, GATE_LANE: "check", GATE_COMMIT: git(copy, "rev-parse", "HEAD"), GATE_WORKSPACES: "ax-go" };
    delete env.NODE_TEST_CONTEXT;
    return spawnSync(process.execPath, ["scripts/ci/gate-preflight.mjs"], { cwd: copy, encoding: "utf8", env });
  };
  const clean = preflight();
  assert.equal(clean.status, 0, clean.stdout + clean.stderr);
  assert.match(clean.stdout, /no CI plan for a build that names its workspaces; 1 named directories scanned/);
  const body = Buffer.from("made-up key, not a secret ".repeat(6)).toString("base64");
  fs.writeFileSync(path.join(copy, "ax/signing.pem"), `-----BEGIN PRIVATE KEY-----\n${body}\n-----END PRIVATE KEY-----\n`);
  git(copy, "add", "ax/signing.pem");
  git(copy, "-c", "user.name=preflight test", "-c", "user.email=test@example.invalid", "-c", "core.hooksPath=", "commit", "-q", "-m", "a made-up key in a named folder");
  const planted = preflight();
  assert.equal(planted.status, 1, planted.stdout + planted.stderr);
  assert.match(planted.stdout + planted.stderr, /secret scan refused ax\/signing\.pem/);
});
