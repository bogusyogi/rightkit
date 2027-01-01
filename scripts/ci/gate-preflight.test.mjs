import assert from "node:assert/strict";
import os from "node:os";
import retired from "./retired-qa.json" with { type: "json" };
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { absentFolders, filesOfUnits, managedInputs, planBase, selectedRange } from "./gate-preflight.mjs";
import { checkForeignSymbols } from "./foreign-symbols.mjs";
import { parseYaml } from "./workflow-yaml.mjs";
import { RULES, sourceRulesFor } from "../preflight.mjs";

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

test("the manifest suite skips only immediate source directories and the named preflight still reads them", () => {
  const checks = parseTomlChecks(read(".gate.toml"));
  const { reads } = checks.find((check) => check.id === "repository-manifest-contracts");
  const source = checks.find((check) => check.id === "repository-preflight").reads;
  for (const files of [reads, source]) assert.ok(files.includes("crates"));
  assert.deepEqual(reads.filter((name) => name.startsWith("!")), ["!crates/*/src"]);
  assert.ok(!source.some((name) => name.startsWith("!crates/")));
});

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
  const commit = git("rev-parse", "HEAD");
  git("update-ref", "refs/remotes/origin/main", commit);
  return { dir, git, commit, parent: git("rev-parse", "HEAD^1") };
}


test("a selected check compares its own first parent and refuses a foreign or missing head", (t) => {
  const { dir, git, commit, parent } = history(t);
  assert.deepEqual(selectedRange(dir, commit), { commit, parent });
  assert.throws(() => selectedRange(dir, parent), /GATE_COMMIT/);
  assert.throws(() => selectedRange(dir, ""), /GATE_COMMIT/);
  git("update-ref", "-d", "refs/remotes/origin/main");
  assert.throws(() => selectedRange(dir, commit), /needs origin\/main/);
});

test("uncommitted files are checked as their exact tree without creating a commit or modifying the index", (t) => {
  const { dir, git, commit } = history(t);
  const write = (name, text) => fs.writeFileSync(path.join(dir, name), text);
  const treeOf = (...names) => {
    git("add", "--", ...names);
    const tree = git("write-tree");
    git("reset", "-q");
    return tree;
  };
  write("note.txt", "on disk\n");
  write("second.txt", "new\n");
  const partial = treeOf("note.txt");
  const tree = treeOf("note.txt", "second.txt");
  const commits = () => git("cat-file", "--batch-all-objects", "--batch-check=%(objectname) %(objecttype)").split("\n").filter((line) => line.endsWith(" commit"));
  const before = commits();
  const index = fs.readFileSync(path.join(dir, ".git", "index"));
  const range = selectedRange(dir, tree);
  assert.deepEqual(range, { commit: tree, parent: commit });
  assert.equal(git("cat-file", "-t", range.commit), "tree");
  assert.deepEqual(commits(), before, "including unreachable commits");
  assert.deepEqual(fs.readFileSync(path.join(dir, ".git", "index")), index);
  assert.equal(git("diff", "--name-only", commit, range.commit), "note.txt\nsecond.txt");
  assert.equal(git("status", "--porcelain"), "?? note.txt\n?? second.txt");
  for (const other of [partial, git("rev-parse", "HEAD^{tree}")]) assert.throws(() => selectedRange(dir, other), /GATE_COMMIT/);
  write("note.txt", "edited since\n");
  assert.throws(() => selectedRange(dir, tree), /GATE_COMMIT/);
});
test("uncommitted files on a merge that main already has are compared with that merge", (t) => {
  const { dir, git, commit, parent } = history(t);
  const make = (...args) => git("-c", "user.name=Preflight", "-c", "user.email=preflight@example.invalid", "commit-tree", `${commit}^{tree}`, ...args);
  const side = make("-p", parent, "-m", "side");
  const merge = make("-p", commit, "-p", side, "-m", "merge");
  git("reset", "-q", "--hard", merge);
  git("update-ref", "refs/remotes/origin/main", merge);
  fs.writeFileSync(path.join(dir, "note.txt"), "on disk\n");
  git("add", "note.txt");
  const range = selectedRange(dir, git("write-tree"));
  assert.equal(range.parent, merge);
  assert.equal(git("diff", "--name-only", range.parent, range.commit), "note.txt");
});

test("a dirty source check keeps frozen contents, manifest and waiver guards", (t) => {
  const { dir, git } = history(t);
  const write = (name, text) => { const file = path.join(dir, name); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, text); };
  const manifest = '[package]\nname = "probe"\nversion = "0.1.0"\ninclude = ["src/**"]\n[dependencies]\nrightkit-fs = "0.4"\n';
  write("crates/probe/Cargo.toml", manifest);
  write("crates/probe/src/lib.rs", "pub fn value() -> u32 { 1 }\n");
  write("ci/published-versions.json", '{"registry":{"cargo":{"probe":"0.1.0"}}}\n');
  git("add", ".");
  git("-c", "user.name=Preflight", "-c", "user.email=preflight@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "base");
  const base = git("rev-parse", "HEAD");
  write("crates/probe/Cargo.toml", manifest.replace('0.4', '0.5'));
  write("crates/probe/src/lib.rs", "#[allow(dead_code)]\npub fn value() -> u32 { 2 }\n");
  git("add", ".");
  const tree = git("write-tree");
  git("reset", "-q");
  const args = { root: dir, repo: dir, commit: tree, files: ["crates/probe/Cargo.toml", "crates/probe/src/lib.rs"] };
  const local = sourceRulesFor(base);
  for (const id of ["published-manifest-frozen", "published-contents-frozen", "lint-waiver-added"]) {
    assert.ok(local.find((r) => r.id === id).run(args).length, `dirty tree must still fail ${id}`);
  }
});

test("a crate split carries the waivers of the crate its code came from, and no others", (t) => {
  const { dir, git } = history(t);
  const write = (name, text) => { const file = path.join(dir, name); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, text); };
  const code = Array.from({ length: 30 }, (_, i) => `pub fn step_${i}() -> u32 { ${i} }\n`).join("");
  write("crates/old/Cargo.toml", '[package]\nname = "old"\n');
  write("crates/old/src/lib.rs", "#![allow(\n    clippy::too_many_arguments,\n    clippy::type_complexity\n)]\npub mod part;\npub mod kept;\n");
  write("crates/old/src/part.rs", code);
  write("crates/old/src/kept.rs", code.replaceAll("step", "kept"));
  write("crates/other/Cargo.toml", '[package]\nname = "other"\n');
  write("crates/other/src/lib.rs", "pub fn other() {}\n");
  git("add", ".");
  git("-c", "user.name=Preflight", "-c", "user.email=preflight@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "base");
  const base = git("rev-parse", "HEAD");
  fs.rmSync(path.join(dir, "crates/old/src/part.rs"));
  write("crates/new/Cargo.toml", '[package]\nname = "new"\n');
  const problems = (root, part, other = "pub fn other() {}\n") => {
    write("crates/new/src/lib.rs", root); write("crates/new/src/part.rs", part); write("crates/other/src/lib.rs", other);
    git("add", "-A");
    const tree = git("write-tree");
    const files = git("ls-files").split("\n");
    return sourceRulesFor(base).find((r) => r.id === "lint-waiver-added").run({ root: dir, repo: dir, commit: tree, files }).map((p) => p.file);
  };
  assert.deepEqual(problems("#![allow(clippy::type_complexity)]\npub mod part;\n", code), [], "the crate root carries a lint its source crate waived");
  assert.deepEqual(problems("pub mod part;\n", code + '#[allow(clippy::too_many_arguments, reason = "public signature")]\npub fn wide() {}\n'), [], "one item carries it");
  assert.deepEqual(problems("#![allow(clippy::type_complexity, clippy::unwrap_used)]\npub mod part;\n", code), ["crates/new/src/lib.rs"], "a lint the source crate never waived");
  assert.deepEqual(problems("pub mod part;\n", code, "#[allow(clippy::type_complexity)]\npub fn other() {}\n"), ["crates/other/src/lib.rs"], "a crate that already existed");
});

test("a copied crate keeps only the upstream waivers its record names", (t) => {
  const { dir, git } = history(t);
  const write = (name, text) => { const file = path.join(dir, name); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, text); };
  write("crates/other/Cargo.toml", '[package]\nname = "other"\n');
  write("crates/other/src/lib.rs", "pub fn other() {}\n");
  git("add", ".");
  git("-c", "user.name=Preflight", "-c", "user.email=preflight@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "base");
  const base = git("rev-parse", "HEAD");
  write("crates/copy/Cargo.toml", '[package]\nname = "copy"\n');
  const ffi = "#[allow(non_snake_case)]\npub fn windowDidResize() {}\n";
  const entry = (over = {}) => ({ file: "src/lib.rs", lints: ["non_snake_case"], count: 1, reason: "an Objective-C selector keeps its spelling", ...over });
  const record = (waivers, upstream = { name: "lib", version: "1.2.3" }) => JSON.stringify({ upstream, waivers });
  const problems = (source, recorded, other = "pub fn other() {}\n") => {
    write("crates/copy/src/lib.rs", source); write("crates/other/src/lib.rs", other);
    if (recorded === null) fs.rmSync(path.join(dir, "crates/copy/upstream-waivers.json"), { force: true }); else write("crates/copy/upstream-waivers.json", recorded);
    git("add", "-A");
    const tree = git("write-tree");
    const files = git("ls-files").split("\n");
    return sourceRulesFor(base).find((r) => r.id === "lint-waiver-added").run({ root: dir, repo: dir, commit: tree, files }).map((p) => p.file);
  };
  assert.deepEqual(problems(ffi, record([entry()])), [], "the recorded waiver stays");
  assert.deepEqual(problems(ffi, null), ["crates/copy/src/lib.rs"], "no record, no waiver");
  assert.deepEqual(problems(ffi + "#[allow(dead_code)]\nfn unused() {}\n", record([entry()])), ["crates/copy/src/lib.rs"], "a lint the record does not name");
  assert.deepEqual(problems(ffi + ffi.replace("Resize", "Move"), record([entry()])), ["crates/copy/src/lib.rs"], "one more than recorded");
  assert.deepEqual(problems("#[allow(non_snake_case, dead_code)]\npub fn windowDidResize() {}\n", record([entry()])), ["crates/copy/upstream-waivers.json", "crates/copy/src/lib.rs"], "a widened waiver is not the recorded one");
  assert.deepEqual(problems("pub fn window_did_resize() {}\n", record([entry()])), ["crates/copy/upstream-waivers.json"], "a stale entry");
  assert.deepEqual(problems(ffi, record([entry({ reason: "" })])), ["crates/copy/upstream-waivers.json", "crates/copy/src/lib.rs"], "an entry without a reason excuses nothing");
  assert.deepEqual(problems(ffi, record([entry()], { name: "lib" })), ["crates/copy/upstream-waivers.json"], "a record without the upstream version");
  assert.deepEqual(problems(ffi, record([entry()]), "#[allow(non_snake_case)]\npub fn otherThing() {}\n"), ["crates/other/src/lib.rs"], "another crate is not covered");
});

test("committing an unrelated edit cannot hide an earlier frozen-package violation", (t) => {
  const { dir, git } = history(t);
  const write = (name, text) => { const file = path.join(dir, name); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, text); };
  const stage = (name) => {
    git("add", ".");
    git("-c", "user.name=Preflight", "-c", "user.email=preflight@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", name);
    return git("rev-parse", "HEAD");
  };
  const manifest = '[package]\nname = "probe"\nversion = "0.1.0"\ninclude = ["src/**"]\n[dependencies]\nrightkit-fs = "0.4"\n';
  write("crates/probe/Cargo.toml", manifest);
  write("crates/probe/src/lib.rs", "pub fn answer() -> u32 { 1 }\n");
  write("ci/published-versions.json", '{"registry":{"cargo":{"probe":"0.1.0"}}}\n');
  const base = stage("published baseline");
  git("update-ref", "refs/remotes/origin/main", base);
  write("crates/probe/Cargo.toml", manifest.replace('0.4', '0.5'));
  write("crates/probe/src/lib.rs", "pub fn answer() -> u32 { 2 }\n");
  stage("changed published package");
  write("README.md", "unrelated committed work\n");
  const head = stage("unrelated commit");
  write("another.md", "unrelated uncommitted work\n");
  git("add", ".");
  const tree = git("write-tree");
  git("reset", "-q");
  for (const selected of [head, tree]) {
    const range = selectedRange(dir, selected);
    assert.deepEqual(range, { commit: selected, parent: base });
    const input = { root: dir, repo: dir, commit: selected, files: [] };
    for (const id of ["published-manifest-frozen", "published-contents-frozen"]) {
      assert.equal(sourceRulesFor(range.parent).find((r) => r.id === id).run(input).length, 1, `${id}: ${selected}`);
    }
  }
});

test("the rules read the whole branch, while the CI plan covers only the last commit", (t) => {
  const { dir, git, commit: main } = history(t);
  const save = (...args) => git("-c", "user.name=Preflight", "-c", "user.email=preflight@example.invalid", "-c", "commit.gpgsign=false", ...args);
  git("checkout", "-qb", "branch");
  save("commit", "--allow-empty", "-qm", "one");
  const one = git("rev-parse", "HEAD");
  save("commit", "--allow-empty", "-qm", "two");
  const two = git("rev-parse", "HEAD");
  assert.equal(selectedRange(dir, two).parent, main);
  assert.equal(planBase(dir), one);
  // What main changed is not this branch's change.
  git("checkout", "-q", "--detach", main);
  save("commit", "--allow-empty", "-qm", "main moved");
  const moved = git("rev-parse", "HEAD");
  git("update-ref", "refs/remotes/origin/main", moved);
  git("checkout", "-q", "branch");
  save("merge", "-q", "--no-ff", "-m", "main into the branch", moved);
  assert.equal(planBase(dir), moved);
});

test("G34 freezes packaged non-Rust bytes without needing to read them as source", (t) => {
  const { dir, git } = history(t);
  const write = (name, bytes) => { const file = path.join(dir, name); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, bytes); };
  write("crates/probe/Cargo.toml", '[package]\nname = "probe"\nversion = "0.1.0"\ninclude = ["src/**"]\n');
  write("crates/probe/src/lib.rs", "pub fn value() -> u32 { 1 }\n");
  write("crates/probe/src/logo.bin", Buffer.from([0, 0xff]));
  write("crates/probe/unshipped.bin", Buffer.from([0, 1]));
  write("ci/published-versions.json", '{"registry":{"cargo":{"probe":"0.1.0"}}}\n');
  git("add", ".");
  git("-c", "user.name=Preflight", "-c", "user.email=preflight@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "base");
  const base = git("rev-parse", "HEAD");
  write("crates/probe/src/logo.bin", Buffer.from([0, 0xfe]));
  write("crates/probe/unshipped.bin", Buffer.from([0, 2]));
  git("add", ".");
  const commit = git("write-tree");
  const found = sourceRulesFor(base).find((r) => r.id === "published-contents-frozen").run({ root: dir, repo: dir, commit });
  assert.equal(found.length, 1);
  assert.match(found[0].problem, /src\/logo\.bin/);
  assert.doesNotMatch(found[0].problem, /unshipped/);
});

test("the system function check reads the files it is given, one git does not know yet too", { skip: process.platform !== "darwin" }, (t) => {
  const { dir } = history(t);
  const file = "crates/probe/src/macos.rs";
  fs.mkdirSync(path.join(dir, path.dirname(file)), { recursive: true });
  fs.writeFileSync(path.join(dir, file), 'extern "C" {\n    fn zz_not_a_system_function();\n}\n');
  assert.match(checkForeignSymbols({ root: dir, files: [file, "README.md"] }).problems.join(), /zz_not_a_system_function/);
});

test("a build that names crates has only their files judged, whole crates, and one that names none has all", () => {
  const files = ["crates/a/Cargo.toml", "crates/a/fuzz/Cargo.toml", "crates/ab/Cargo.toml", "packages/a/package.json", "README.md"];
  assert.deepEqual(filesOfUnits(files, ["crates/a"]), files.slice(0, 2));
  assert.deepEqual(filesOfUnits(files, ["crates/a/fuzz", "packages/a"]), [...files.slice(0, 2), files[3]]);
  assert.equal(filesOfUnits(files, null), files);
});

test("the SDK's symbol lists are read only when a crate declares a system function", { skip: process.platform !== "darwin" }, (t) => {
  const { dir } = history(t);
  const [plain, asks] = ["crates/probe/src/plain.rs", "crates/probe/src/macos.rs"];
  fs.mkdirSync(path.join(dir, "crates/probe/src"), { recursive: true });
  fs.writeFileSync(path.join(dir, plain), "pub fn plain() {}\n");
  fs.writeFileSync(path.join(dir, asks), 'extern "C" {\n    fn zz_not_a_system_function();\n}\n');
  let reads = 0;
  const symbols = () => { reads += 1; return new Set(); };
  assert.deepEqual(checkForeignSymbols({ root: dir, files: [plain], symbols }).problems, []);
  assert.equal(reads, 0);
  assert.equal(checkForeignSymbols({ root: dir, files: [plain, asks], symbols }).problems.length, 1);
  assert.equal(reads, 1);
});

test("the managed executable resolves the source parser and rejects a tree-only cache before running checks", (t) => {
  const { dir: copy, commit, parent } = history(t);
  const link = ".git/objects/info/alternates";
  const objects = fs.existsSync(path.join(root, link)) ? read(link).trim() : path.join(root, ".git", "objects");
  fs.mkdirSync(path.join(copy, ".git", "refs"), { recursive: true });
  fs.mkdirSync(path.dirname(path.join(copy, link)), { recursive: true });
  fs.writeFileSync(path.join(copy, ".git", "HEAD"), commit + "\n");
  fs.mkdirSync(path.join(copy, ".git", "refs", "remotes", "origin"), { recursive: true });
  fs.writeFileSync(path.join(copy, ".git", "refs", "remotes", "origin", "main"), commit + "\n");
  fs.writeFileSync(path.join(copy, link), objects + "\n");
  const env = { ...process.env, GATE_COMMIT: commit, GATE_LANE: "check" };
  // A depth-one checkout cannot support a committed diff. At depth two
  // Git can answer the same HEAD^ and merge-base queries as pushRange.
  const boundary = path.join(copy, ".git", "shallow");
  fs.writeFileSync(boundary, commit + "\n");
  assert.throws(() => managedInputs(copy, env), /first parent|complete merge base/);
  fs.writeFileSync(boundary, parent + "\n");
  execFileSync("git", ["merge-base", "--is-ancestor", parent, commit], { cwd: copy });
  assert.deepEqual(managedInputs(copy, env), { commit, parent, source: path.resolve(objects, "../..") });
  for (const dir of ["scripts", "packages/build-control-policy"]) {
    fs.cpSync(path.join(root, dir), path.join(copy, dir), {
      recursive: true,
      filter: (file) => !file.split(path.sep).includes("node_modules") && !file.endsWith(".test.mjs") &&
        (fs.statSync(file).isDirectory() || /\.(mjs|json|toml)$/.test(file)),
    });
  }
  fs.copyFileSync(path.join(root, "package.json"), path.join(copy, "package.json"));
  delete env.NODE_TEST_CONTEXT; // A new test runner must execute its own tests, not defer to the parent.
  const unbound = read(".gate.toml").replace("reads_commit = true\n", "");
  fs.writeFileSync(path.join(copy, ".gate.toml"), unbound);
  const invoke = (lane) => spawnSync(process.execPath, ["scripts/ci/gate-preflight.mjs"], {
    env: { ...env, GATE_LANE: lane, RK_TOML_PACKAGE_ROOT: copy }, cwd: copy, encoding: "utf8",
  });
  const wrong = invoke("build");
  assert.equal(wrong.status, 1, wrong.stderr);
  assert.match(wrong.stderr, /run through the managed gate/);
  const managed = invoke("check");
  assert.equal(managed.status, 1, managed.stderr);
  assert.match(managed.stderr, /bound to the selected commit/);
  assert.equal(fs.readFileSync(path.join(copy, ".git", "HEAD"), "utf8"), commit + "\n");
  assert.equal(fs.existsSync(path.join(copy, "node_modules")), false);
  fs.writeFileSync(path.join(copy, link), objects + "\n" + objects + "\n");
  assert.throws(() => managedInputs(copy, env), /source Git object directory/);
});

test("preflight refuses new legacy QA routes in a selected tree, even behind an alias", (t) => {
  const { dir, git } = history(t);
  const tree = (file, content) => {
    git("read-tree", "HEAD");
    for (const old of fs.readdirSync(dir)) if (old !== ".git") fs.rmSync(path.join(dir, old), { recursive: true });
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), content);
    git("add", "--", file);
    return git("write-tree");
  };
  for (const [file, source] of [
    ["crates/rightkit-control-extra/tests/bypass.rs", "use rightkit_control::serve_commands;"],
    ["crates/rightkit-qa/src/bin/other.rs", "rightkit_qa::snapshot::recover_all(&root);"],
    ["crates/rightkit-qa/src/bin/rightkit-recover-journal.rs", "rightkit_qa::suite::run_suite();"],
    ["other/crates/rightkit-control/src/main.rs", "use rightkit_control::serve_commands;"],
    ["crates/rightkit-qa-host-extra/Cargo.toml", '[dependencies]\nnew = {package="rightkit-control",version="1"}'],
    ["crates/rightkit-control/tests/negative.rs", "use rightkit_qa::Session;"],
    ["crates/rightkit-qa-host/src/negative.rs", "use rightkit_control::Command; use rightkit_qa::Session;"],
    ["crates/rightkit-qa-host/Cargo.toml", '[dependencies]\nold = {package="rightkit-qa",version="1"}'],
    ["crates/rightkit-control/examples/client/Cargo.toml", '[dependencies]\nclient = {package="rightkit-control",version="1"}'],
    ["crates/rightkit-control/other/scripts/legacy.rs", "use rightkit_control::Command;"],
    ["crates/rightkit-qa-host/src/start.sh", 'echo "rightkit_control::serve_commands"'],
    ["crates/rightkit-control/tests/pass.rs", 'run("' + retired.ownerPassCommand + '");'],
    ["new/Cargo.toml", '[target.\'cfg(windows)\'.build-dependencies]\nold = { package = "rightkit-qa", version = "1" }'],
    ["new/Cargo.toml", '[workspace.dependencies]\nrightkit-control = "0.6"'],
    ["new/Cargo.toml", '[features]\nqa-native = []'],
    ["packages/new/package.json", '{"devDependencies":{"alias":"npm:@rightkit/qa@1.0.0"}}'],
    ["packages/new/package.json", '{"scripts":{"run":"pnpm exec rightkit-qa journeys run"}}'],
    ["new/.gate.toml", '[[check]]\nid = "old"\ncmd = "' + retired.ownerPassCommand + ' issue"'],
    ["new/journeys.toml", '[[journey]]\nid = "old"\nrunner = "scenario"'],
    ["new/rightkit-qa.toml", 'app = "revived"'],
    ["new/Cargo.lock", '[[package]]\nname = "rightkit-qa"\nversion = "1.0.0"'],
    ["pnpm-lock.yaml", "packages:\n  '@rightkit/qa@0.1.0': {}"],
    ["tools/launch.mjs", 'import { run } from "@rightkit/qa/journeys";'],
    ["build.yml", 'run: rightkit-qa journeys run'],
    ["new/owner.go", '  // Retired rightkit-qa\n  run("rightkit-qa")\n'],
    ["new/launch.mjs", '  // Retired rightkit-qa\n  import { run } from "@rightkit/qa/journeys";\n'],
    ["new/launch.sh", '# Retired rightkit-qa\n  exec "rightkit-qa"\n'],
    ["new/launch.py", '# Retired rightkit-qa\nrun("rightkit-qa")\n'],
    ["new/build.yml", '# Retired rightkit-qa\n  run: "rightkit-qa journeys run"\n'],
    ["new/inline.go", 'run("rightkit-qa") // retired\n'],
    ["new/quoted.sh", 'exec "#" "rightkit-qa"\n'],
  ]) {
    const selected = tree(file, source);
    assert.throws(() => selectedRange(dir, selected), /retired QA/, file);
  }
  for (const [file, source] of [
    ["crates/rightkit-qa/src/bin/rightkit-recover-journal.rs", "let root = rightkit_qa::storage::managed_root(None); rightkit_qa::snapshot::recover_all(&root);"],
    ["crates/rightkit-control/tests/service.rs", "use rightkit_control::serve_commands;"],
    ["crates/rightkit-qa-host/src/fixtures.rs", "use rightkit_control::Command;"],
    ["crates/rightkit-qa-host/Cargo.toml", '[dependencies]\nservice = {package="rightkit-control",version="1"}'],
    ["new/Cargo.toml", '[dependencies]\nrightkit-qa-host = "0.1"'],
    ["new/package.json", '{"dependencies":{"@rightkit/qa-chrome":"1.2.3"}}'],
    ["new/tool.test.mjs", 'assert.throws(() => parse("' + retired.ownerPassCommand + '"));'],
    ["new/history.md", "Retired rightkit-qa journeys run."],
    ["new/owner.go", '// Snapshot uses rightkit-qa for recovery.\n  // See @rightkit/qa.\npackage owner\n'],
    ["new/launch.mjs", '// Retired rightkit-qa\nexport const value = 1;\n'],
    ["new/launch.sh", '#!/bin/sh\n  # Retired rightkit-qa\necho ok\n'],
    ["new/launch.py", '# Retired rightkit-qa\nprint("ok")\n'],
    ["new/build.yml", '# Retired rightkit-qa\nrun: echo ok\n'],
  ]) {
    const selected = tree(file, source);
    assert.equal(selectedRange(dir, selected).commit, selected);
  }
});

test("an existing legacy dependency can disappear but cannot move or return", (t) => {
  const { dir, git } = history(t);
  const packagePath = path.join(dir, "package.json");
  const save = content => {
    fs.writeFileSync(packagePath, JSON.stringify(content));
    git("add", "package.json");
    return git("write-tree");
  };
  const pin = { "@rightkit/qa": "1.0.0" };
  save({ devDependencies: pin });
  const advance = () => {
    git("-c", "user.name=Preflight", "-c", "user.email=preflight@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "accepted tree");
    git("update-ref", "refs/remotes/origin/main", "HEAD");
  };
  advance();
  const same = save({ version: "2.0.0", devDependencies: pin });
  assert.equal(selectedRange(dir, same).commit, same);
  const moved = save({ dependencies: pin });
  assert.throws(() => selectedRange(dir, moved), /retired QA/);
  const removed = save({ dependencies: {} });
  assert.equal(selectedRange(dir, removed).commit, removed);
  advance();
  const revived = save({ devDependencies: pin });
  assert.throws(() => selectedRange(dir, revived), /retired QA/);
});

test("a legacy QA check cannot become a retired run under the same key", (t) => {
  for (const [file, before, after] of [
    ["package.json", '{"scripts":{"qa":"pnpm exec rightkit-qa journeys check"}}',
      '{"scripts":{"qa":"pnpm exec rightkit-qa journeys run"}}'],
    ["package.json", '{"scripts":{"qa":"rightkit-qa help"}}',
      '{"scripts":{"qa":"rightkit-qa run-tests"}}'],
    [".gate.toml", '[[check]]\nid = "qa"\ncmd = "rightkit-qa journeys check"\n',
      '[[check]]\nid = "qa"\ncmd = "rightkit-qa journeys run"\n'],
    ["tools/tasks.toml", '[scripts]\nqa = "rightkit-qa help"\n',
      '[scripts]\nqa = "rightkit-qa run-tests"\n'],
    ["tools/run.sh", 'rightkit-qa journeys check\n', 'rightkit-qa journeys run\n'],
    ["Cargo.toml", '[package.metadata.scripts]\nqa = "rightkit-qa help"\n',
      '[package.metadata.scripts]\nqa = "rightkit-qa run-tests"\n'],
  ]) {
    const { dir, git } = history(t);
    const target = path.join(dir, file);
    const save = text => {
      fs.mkdirSync(path.dirname(target), { recursive: true });
      fs.writeFileSync(target, text);
      git("add", "--", file);
      return git("write-tree");
    };
    save(before);
    git("-c", "user.name=Preflight", "-c", "user.email=preflight@example.invalid",
      "-c", "commit.gpgsign=false", "commit", "-qm", "existing check");
    git("update-ref", "refs/remotes/origin/main", "HEAD");
    const candidate = save(after);
    assert.throws(() => selectedRange(dir, candidate), /retired QA/, file);
  }
});

test("a named folder the commit does not have is reported, never counted as scanned", () => {
  assert.deepEqual(absentFolders(root, ["scripts/ci", "crates/no-such-crate"]), ["crates/no-such-crate"]);
  assert.match(read("scripts/ci/gate-preflight.mjs"), /if \(absent\.length\) \{.*return 1; \}/);
});
