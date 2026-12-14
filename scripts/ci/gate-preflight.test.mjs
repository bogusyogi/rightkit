import assert from "node:assert/strict";
import os from "node:os";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { checkPins, ciContract, compareJobs } from "./gate-preflight-contract.mjs";
import { managedInputs, selectedRange } from "./gate-preflight.mjs";
import { parseYaml } from "./workflow-yaml.mjs";
import { RULES } from "../preflight.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (file) => fs.readFileSync(path.join(root, file), "utf8");
const jobs = new Map([["ci.yml", { jobs: { plan: {}, summary: {} } }]]);
const row = "| ci.yml | plan, summary | checks | hosted |";

test("the managed gate requires the full repository rules and declared CI inputs", () => {
  const gate = JSON.parse(read("gate.json"));
  const steps = gate.checks.filter((step) => step.id === "repository-preflight");
  assert.equal(steps.length, 1);
  assert.equal(steps[0].reads_commit, true);
  assert.equal(steps[0].cmd, "node scripts/ci/gate-preflight.mjs");
  for (const input of [".github", "scripts", "packages", "crates", "docs", "gate.json", "ci", "Cargo.lock", "pnpm-lock.yaml"]) {
    assert.ok(steps[0].reads.includes(input), `missing input ${input}`);
  }
  assert.ok(RULES.some((rule) => rule.run === ciContract));
});

test("every workflow job has exactly one documented disposition", () => {
  const files = ["scripts/preflight.mjs", ...fs.readdirSync(path.join(root, ".github/workflows")).map((name) => ".github/workflows/" + name)];
  assert.deepEqual(ciContract({ root, files }), []);
  assert.deepEqual(compareJobs(row, jobs), []);
  assert.deepEqual(compareJobs(row.replace(", summary", ""), jobs), ["unclassified job ci.yml/summary"]);
  assert.deepEqual(compareJobs(row.replace(", summary", ", summary, old"), jobs), ["obsolete job ci.yml/old"]);
  assert.ok(compareJobs(row + "\n" + row, jobs).every((line) => line.startsWith("duplicate disposition")));
  assert.match(compareJobs(row.replace("checks", ""), jobs)[0], /incomplete/);
});

test("generated workflow, launcher, producer, compiled binaries and consumers share one pin", () => {
  const launcher = read("packages/release/gate/gate-pin.mjs");
  const generator = read("packages/ci/manifest.mjs");
  const proof = parseYaml(read(".github/workflows/r22-qualification-proof.yml"));
  const pin = proof.jobs["candidate-admission"].env.RUSTRIGHT;
  const other = pin === "a".repeat(40) ? "b".repeat(40) : "a".repeat(40);
  assert.deepEqual(checkPins(launcher, generator, proof), []);
  assert.match(checkPins(launcher, generator.replaceAll(pin, other), proof)[0], /generator/);
  assert.match(checkPins("", generator, proof)[0], /missing/);
  for (const id of ["candidate-admission", "packaged-launcher", "qualified"]) {
    const changed = structuredClone(proof);
    changed.jobs[id].env.RUSTRIGHT = other;
    assert.match(checkPins(launcher, generator, changed)[0], new RegExp(id));
  }
  const altered = read(".github/workflows/r22-qualification-proof.yml").replace(`-X main.commit=${pin}`, `-X main.commit=${other}`);
  assert.match(checkPins(launcher, generator, parseYaml(altered))[0], /embeds/);
});

test("a selected check compares its own first parent and refuses a foreign or missing head", () => {
  const git = (arg) => execFileSync("git", ["rev-parse", arg], { cwd: root, encoding: "utf8" }).trim();
  const commit = git("HEAD");
  assert.deepEqual(selectedRange(root, commit), { commit, parent: git("HEAD^1") });
  assert.throws(() => selectedRange(root, git("HEAD^1")), /GATE_COMMIT/);
  assert.throws(() => selectedRange(root, ""), /GATE_COMMIT/);
});

test("the managed executable resolves the source parser and rejects a tree-only cache before running checks", (t) => {
  // Reproduce linkGit's detached metadata and module layout. No checkout,
  // package install, fabricated revision or second repository scan is needed.
  const copy = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "rk-preflight-"));
  t.after(() => fs.rmSync(copy, { recursive: true, force: true }));
  const git = (name) => execFileSync("git", ["rev-parse", name], { cwd: root, encoding: "utf8" }).trim();
  const commit = git("HEAD");
  const link = ".git/objects/info/alternates";
  const objects = fs.existsSync(path.join(root, link)) ? read(link).trim() : path.join(root, ".git", "objects");
  fs.mkdirSync(path.join(copy, ".git", "refs"), { recursive: true });
  fs.mkdirSync(path.dirname(path.join(copy, link)), { recursive: true });
  fs.writeFileSync(path.join(copy, ".git", "HEAD"), commit + "\n");
  fs.writeFileSync(path.join(copy, link), objects + "\n");
  const env = { ...process.env, GATE_COMMIT: commit, GATE_LANE: "check" };
  const parent = git("HEAD^1");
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
        (fs.statSync(file).isDirectory() || /\.(mjs|json)$/.test(file)),
    });
  }
  const plan = JSON.parse(read("gate.json"));
  delete plan.checks.find((check) => check.id === "repository-preflight").reads_commit;
  fs.writeFileSync(path.join(copy, "gate.json"), JSON.stringify(plan));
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
