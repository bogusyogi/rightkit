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

test("a build that names its workspaces is stopped by their units and by repository rules, not by another unit's records (OD-31)", async () => {
  const { namedFolders, ofAnotherUnit } = await import("../preflight.mjs");
  const toml = '[workspace.host-tools]\ndir = "."\n\n[workspace.ax-go]\ndir = "ax"\nkind = "go"\n\n[workspace.rightkit-qa]\nfeatures = "x"\n\n[workspace.vault-ui]\ndir = "packages/vault-ui"\n';
  assert.equal(namedFolders("", toml), null);
  assert.equal(namedFolders(undefined, toml), null);
  assert.equal(namedFolders("host-tools", toml), null, "a workspace at the root is the whole repository");
  assert.throws(() => namedFolders("ax-go missing", toml), /build named missing, which is neither/, "an unknown name is an error, never everything");
  const manifests = { "crates/rightkit-sys/Cargo.toml": "rightkit-sys", "packages/theme/package.json": "@rightkit/theme", "crates/renamed/Cargo.toml": "other-name" };
  const nameOf = (file) => manifests[file] ?? null;
  assert.deepEqual(namedFolders("rightkit-sys", toml, nameOf), ["crates/rightkit-sys"], "a crate Gate discovered, with no entry");
  assert.deepEqual(namedFolders("ax-go rightkit-sys theme", toml, nameOf), ["ax", "crates/rightkit-sys", "packages/theme"], "discovered next to declared");
  assert.throws(() => namedFolders("renamed", toml, nameOf), /neither/, "a folder whose manifest carries another name is not that unit");
  assert.equal(namedFolders("rightkit-sys host-tools", toml, nameOf), null, "the root workspace beside others is the whole repository");
  assert.deepEqual(namedFolders("ax-go rightkit-qa vault-ui", toml), ["ax", "crates/rightkit-qa", "packages/vault-ui"]);
  const surface = { problem: "@rightkit/agent-ui-core: packed export surface differs from reviewed npm.@rightkit/agent-ui-core surface" };
  const recipe = { problem: "@rightkit/agent-ui-approvals: recipe file differs from reviewed inventory: ci/consumers/npm/agent-ui-approvals/package.json" };
  const crate = { file: "crates/rightkit-mesh/Cargo.toml", problem: "feature circle-keys is not named" };
  const docs = { problem: "INDEX.md differs from what scripts/generate-index.mjs writes" };
  for (const failure of [surface, recipe, crate]) assert.equal(ofAnotherUnit(failure, ["ax"]), true);
  assert.equal(ofAnotherUnit(docs, ["ax"]), false, "a problem about no unit stops every build");
  assert.equal(ofAnotherUnit(crate, ["crates/rightkit-mesh"]), false);
  assert.equal(ofAnotherUnit({ problem: "@rightkit/vault-ui: pins @rightkit/logs 0.1.0" }, ["packages/vault-ui"]), false, "its own unit, even when another is named beside it");
  assert.equal(ofAnotherUnit({ file: "packages/vault-ui/src/a.ts", problem: "x" }, ["packages/vault-ui"]), false);
});

test("a shared-input range stops a CI dispatch, not a build that named its workspaces (OD-31)", async () => {
  const { ciOnlyRefusal } = await import("./gate-preflight.mjs");
  const refusal = Object.assign(new Error("Command failed: node scripts/ci/gate.mjs --plan"), { stderr: "Error: npm global input(s) changed: package.json, pnpm-lock.yaml; define reviewed coverage" });
  assert.equal(ciOnlyRefusal(["ax"], refusal), true);
  assert.equal(ciOnlyRefusal(null, refusal), false, "no names: push, CI and publish still refuse");
  assert.equal(ciOnlyRefusal([], refusal), false);
  assert.equal(ciOnlyRefusal(["ax"], new Error("expected plan for windows, got macos")), false, "any other planning failure stops every build");
  assert.equal(ciOnlyRefusal(["ax"], Object.assign(new Error("x"), { stderr: "secret found in crates/a/src/lib.rs" })), false);
});

test("the folders a build named are scanned for secrets even when no CI plan is made", async (t) => {
  const { scanFolders } = await import("./gate-preflight.mjs");
  const dir = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "named-scan-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.mkdirSync(path.join(dir, "ax", "internal"), { recursive: true });
  fs.writeFileSync(path.join(dir, "ax", "internal", "clean.go"), "package internal\n");
  assert.equal(await scanFolders(dir, ["ax"]), 1);
  fs.writeFileSync(path.join(dir, "ax", "internal", "signing.pem"), "not a real key\n");
  await assert.rejects(scanFolders(dir, ["ax"]), /secret scan refused ax\/internal\/signing\.pem/);
});

test("a manifest's package name is read from Cargo.toml and package.json, and an absent file has none", async (t) => {
  const { manifestName } = await import("./gate-preflight.mjs");
  const dir = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "manifest-name-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.mkdirSync(path.join(dir, "crates/a"), { recursive: true });
  fs.writeFileSync(path.join(dir, "crates/a/Cargo.toml"), '[package]\nedition = "2024"\nname = "rightkit-a"\n\n[dependencies]\nname = "decoy"\n');
  fs.writeFileSync(path.join(dir, "package.json"), '{"name":"@rightkit/x"}');
  assert.equal(manifestName(dir, "crates/a/Cargo.toml"), "rightkit-a");
  assert.equal(manifestName(dir, "package.json"), "@rightkit/x");
  assert.equal(manifestName(dir, "crates/missing/Cargo.toml"), null);
});

test("a named build does not execute a rule about another kind of unit, and a build without names executes it (OD-31)", async () => {
  const { rulesFor } = await import("../preflight.mjs");
  const ran = [];
  const seen = {};
  const rules = [
    { id: "npm-surface", run: () => { ran.push("npm-surface"); return []; } },
    { id: "consumer-recipe", run: () => { ran.push("consumer-recipe"); return []; } },
    { id: "retired-alias", run: ({ files }) => { seen.scanner = files; return []; } },
    { id: "undeclared", run: ({ files }) => { seen.undeclared = files; return []; } },
  ];
  const files = ["ax/main.go", "README.md", "ci/consumer-recipes.json", "crates/rightkit-sys/src/lib.rs", "crates/rightkit-env/src/lib.rs", "packages/theme/src/a.ts"];
  const run = (selected) => { for (const rule of selected.rules) rule.run({ root: "/x", files }); };

  let selected = rulesFor(rules, ["ax"]);
  run(selected);
  assert.deepEqual(ran, [], "neither record rule ran for a Go workspace");
  assert.deepEqual(selected.skipped, ["npm-surface", "consumer-recipe"]);
  assert.deepEqual(seen.scanner, ["ax/main.go", "README.md", "ci/consumer-recipes.json"], "a scanner reads the named folder and files of no unit");
  assert.deepEqual(seen.undeclared, files, "a rule with no declaration still reads everything");

  selected = rulesFor(rules, ["crates/rightkit-sys"]);
  run(selected);
  assert.deepEqual(ran, ["consumer-recipe"], "a named crate runs the crate record rule, not the npm one");
  assert.deepEqual(seen.scanner, ["ax/main.go", "README.md", "ci/consumer-recipes.json", "crates/rightkit-sys/src/lib.rs"]);

  ran.length = 0;
  selected = rulesFor(rules, null);
  run(selected);
  assert.deepEqual(ran, ["npm-surface", "consumer-recipe"], "no names: every rule runs");
  assert.deepEqual(seen.scanner, files);
  assert.deepEqual(selected.skipped, []);
});
