// One test per failure an app or a publisher reported against RightKit's own checks on 22 December 2026
// (ids: RUSTRIGHT-GATE-ARCHITECTURE-SSOT.md section 2).
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { parse as parseToml } from "smol-toml";
import { checkForeignSymbols, declaredForeign, missingSymbols } from "./foreign-symbols.mjs";
import { managedInputs, selectedRange } from "./gate-preflight.mjs";
import { repeatedGateTables } from "./gate-tables.mjs";
import { parseCfg, unrunTests } from "./unrun-tests.mjs";
import { parseYaml } from "./workflow-yaml.mjs";
import { planningWorkflow } from "./shards.mjs";

// The runner's `shell: bash` is Git's. On Windows a plain "bash" is WSL's, which gets none of the step's variables.
const BASH = process.platform === "win32" ? "C:\\Program Files\\Git\\bin\\bash.exe" : "bash";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const nativeJobs = () => planningWorkflow(...["ci.yml", "ci-closure.yml"].map((name) => parseYaml(fs.readFileSync(path.join(root, ".github/workflows", name), "utf8"))));
const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
function folder(files = {}) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-ci-reported-")));
  made.push(dir);
  for (const [rel, text] of Object.entries(files)) { fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true }); fs.writeFileSync(path.join(dir, rel), text); }
  return dir;
}

test("L254: a merge of main into a branch is compared with main, so what main changed is not called this branch's change", () => {
  const dir = folder();
  const git = (...args) => execFileSync("git", ["-C", dir, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", ...args], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  const commit = (m) => { git("commit", "--allow-empty", "-qm", m); return git("rev-parse", "HEAD"); };
  git("init", "-q", "-b", "main");
  commit("base");
  git("checkout", "-qb", "branch");
  const branch = commit("the branch's work");
  git("checkout", "-q", "main");
  const main = commit("main's work");
  git("update-ref", "refs/remotes/origin/main", main);
  git("checkout", "-q", "branch");
  git("merge", "-q", "--no-ff", "-m", "main into the branch", "main");
  const merged = git("rev-parse", "HEAD");
  assert.deepEqual(selectedRange(dir, merged), { commit: merged, parent: main });
  const copy = folder();
  execFileSync("git", ["init", "-q", copy], { stdio: "ignore" });
  fs.writeFileSync(path.join(copy, ".git", "objects", "info", "alternates"), `${path.join(dir, ".git", "objects")}\n`);
  execFileSync("git", ["-C", copy, "update-ref", "--no-deref", "HEAD", merged]);
  assert.deepEqual(selectedRange(copy, merged), { commit: merged, parent: main }, "the gate's copy, which has no remotes");
  git("checkout", "-q", "main");
  git("merge", "-q", "--no-ff", "-m", "the branch into main", branch);
  const landed = git("rev-parse", "HEAD");
  assert.deepEqual(selectedRange(dir, landed), { commit: landed, parent: main }, "a pull request merge keeps its first parent");
});

test("L255: tests behind a feature the gate leaves off are named; turning the feature on, a live feature and an ignored test are not", () => {
  const files = {
    "crates/a/Cargo.toml": "[package]\nname = \"a\"\n[features]\nhost = []\nall = [\"host\"]\nmail-live = []\n",
    "crates/a/src/lib.rs": "#[cfg(feature = \"host\")]\npub mod host;\n#[cfg(feature = \"mail-live\")]\nmod mail;\n",
    "crates/a/src/host.rs": "#[test]\nfn works() {}\n",
    "crates/a/src/mail.rs": "#[test]\nfn sends() {}\n",
    "crates/a/tests/by_hand.rs": "#![cfg(feature = \"host\")]\n#[ignore]\n#[test]\nfn hand() {}\n",
  };
  const judged = (gate) => { const dir = folder({ ...files, ".gate.toml": gate }); return unrunTests({ root: dir, files: Object.keys(files), parseToml }); };
  assert.equal(judged("").length, 1);
  assert.match(judged("")[0], /^a: the gate never runs the tests behind host \(src\/host\.rs\)/);
  assert.deepEqual(judged("[workspace.a]\nfeatures = \"all\"\n"), []);
  const built = (flag) => judged(`[workspace.a]\nextra_build = ["cargo test -p a --features host${flag}"]\n`);
  assert.deepEqual(built(""), [], "a build step that runs the test counts");
  assert.equal(built(" --no-run").length, 1, "one that only builds it does not");
});

test("L255: a feature anywhere on the way to a test counts: a module below lib.rs, a module written in the file, a cfg inside it, the test itself", () => {
  const manifest = "[package]\nname = \"a\"\n[features]\ndefault = [\"std\"]\nstd = []\nhost = []\ndeep = []\ninner = []\nown = []\nmail-live = []\n";
  const judged = (files, gate = "") => unrunTests({ root: folder({ "crates/a/Cargo.toml": manifest, ...files, ".gate.toml": gate }), files: ["crates/a/Cargo.toml", ...Object.keys(files)], parseToml });
  const TEST = "#[test]\nfn works() {}\n";
  // A module declared in a module of src, not in lib.rs.
  const below = { "crates/a/src/lib.rs": "pub mod net;\n", "crates/a/src/net.rs": "#[cfg(feature = \"host\")]\nmod wire;\n", "crates/a/src/net/wire.rs": TEST };
  assert.match(judged(below)[0], /behind host \(src\/net\/wire\.rs\)/);
  assert.deepEqual(judged(below, "[workspace.a]\nfeatures = \"host\"\n"), []);
  // A module written in the file, two deep, the inner one guarded.
  const nested = { "crates/a/src/lib.rs": "mod outer {\n    #[cfg(feature = \"deep\")]\n    mod tests {\n        #[test]\n        fn works() {}\n    }\n}\n" };
  assert.match(judged(nested)[0], /behind deep \(src\/lib\.rs\)/);
  // The same with the cfg written inside the module, and a file-level one in a module's own file.
  const inside = { "crates/a/src/lib.rs": "#[cfg(test)]\nmod tests {\n    #![cfg(feature = \"inner\")]\n    #[test]\n    fn works() {}\n}\nmod other;\n", "crates/a/src/other.rs": `#![cfg(feature = "host")]\n${TEST}` };
  assert.match(judged(inside)[0], /behind inner \(src\/lib\.rs\), host \(src\/other\.rs\)/);
  // On the test itself, on a test file of tests/, and through a module of a test file.
  assert.match(judged({ "crates/a/src/lib.rs": "#[cfg(feature = \"own\")]\n#[tokio::test]\nasync fn works() {}\n" })[0], /behind own \(src\/lib\.rs\)/);
  assert.match(judged({ "crates/a/tests/it.rs": "#[cfg(feature = \"own\")]\nmod part;\n", "crates/a/tests/part.rs": TEST })[0], /behind own \(tests\/part\.rs\)/);
  // A guard on something that is not on the way to a test, a brace in a string, and an ignored test do not count.
  assert.deepEqual(judged({ "crates/a/src/lib.rs": `#[cfg(feature = "host")]\npub fn only_with_host() {\n    let _ = "}{";\n    let _ = '{';\n}\n${TEST}#[cfg(feature = "host")]\n#[test]\n#[ignore]\nfn by_hand() {}\n` }), []);
});

test("L255: all, any and not are worked out; a cfg the rule cannot read on the way to a test is a finding", () => {
  const manifest = "[package]\nname = \"a\"\n[features]\ndefault = [\"std\"]\nstd = []\nhost = []\nfast = []\nmail-live = []\n";
  const judged = (cfg, gate = "") => unrunTests({ root: folder({ "crates/a/Cargo.toml": manifest, "crates/a/src/lib.rs": `#[cfg(${cfg})]\nmod tests {\n    #[test]\n    fn works() {}\n}\n`, ".gate.toml": gate }), files: ["crates/a/Cargo.toml", "crates/a/src/lib.rs"], parseToml });
  assert.deepEqual(parseCfg('all(test, any(feature = "a", not(unix)))'), { op: "all", of: [{ other: "test" }, { op: "any", of: [{ feature: "a" }, { op: "not", of: [{ other: "unix" }] }] }] });
  assert.match(judged('all(test, feature = "host")')[0], /behind host \(src\/lib\.rs\)/);
  assert.match(judged('all(\n    test,\n    feature = "host",\n    feature = "fast"\n)')[0], /behind host \(src\/lib\.rs\), fast \(src\/lib\.rs\)/);
  assert.deepEqual(judged('all(test, feature = "host")', "[workspace.a]\nfeatures = \"host\"\n"), []);
  assert.deepEqual(judged('any(feature = "host", feature = "std")'), [], "one side of any() is on");
  assert.match(judged('any(feature = "host", feature = "fast")')[0], /behind host \(src\/lib\.rs\), fast/);
  assert.deepEqual(judged('any(feature = "host", unix)'), [], "a platform may decide it: not this rule's business");
  assert.deepEqual(judged('not(feature = "host")'), [], "off is what the gate builds");
  assert.match(judged('not(feature = "std")')[0], /^a: the gate never runs the tests that need std off \(src\/lib\.rs\)/, "a test that needs a default feature off never runs");
  assert.deepEqual(judged('all(test, not(feature = "host"), target_os = "macos")'), []);
  assert.deepEqual(judged('all(test, feature = "mail-live")'), [], "a feature that needs a person");
  assert.match(judged('all(test, feature = "mail-live", feature = "host")')[0], /behind host/);
  for (const unreadable of ['feature("host")', "feature", 'all(test, feature = host)', 'all(test, some(feature = "host"))', 'all(test', "accessible(std::x)"]) {
    const found = judged(unreadable);
    assert.equal(found.length, 1, unreadable);
    assert.match(found[0], /^a: a cfg on the way to a test cannot be read.*src\/lib\.rs:1 cfg\(/, unreadable);
  }
});

test("L255: no crate of this repository has tests the gate leaves out", () => {
  const files = execFileSync("git", ["ls-files", "-z", "crates"], { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 }).split("\0").filter((f) => f && fs.existsSync(path.join(root, f)));
  assert.deepEqual(unrunTests({ root, files, parseToml }), []);
});

test("L265: a crate that declares a system function which does not exist is refused; one its own C source defines is not", () => {
  const source = "#[link(name = \"CoreFoundation\", kind = \"framework\")]\nextern \"C\" {\n    fn CFDataCreateMutable();\n    fn CFMutableDataCreate();\n    fn own_helper();\n}\n";
  assert.deepEqual(declaredForeign("crates/a/src/mac.rs", source).map((d) => d.name), ["CFDataCreateMutable", "CFMutableDataCreate", "own_helper"]);
  const files = { "crates/a/src/mac.rs": source, "crates/a/native/helper.c": "void own_helper(void) {}\n" };
  const found = missingSymbols({ root: folder(files), crates: new Map([["crates/a", Object.keys(files)]]), known: new Set(["CFDataCreateMutable"]) });
  assert.equal(found.length, 1, found.join("\n"));
  assert.match(found[0], /crates\/a\/src\/mac\.rs:4: CFMutableDataCreate is in no macOS or iOS SDK library/);
});

test("L265: every system function this repository's document crate declares exists in Apple's SDK", () => {
  const answer = checkForeignSymbols({ root, only: ["rightkit-document-workspace"] });
  assert.deepEqual(answer.problems ?? [], []);
  assert.equal(Boolean(answer.notRun), process.platform !== "darwin" || answer.notRun === "no Apple SDK is installed");
});

test("L278: every CI job stores the folder the gate compiles into, never its live lock, and a Rust job without a store of its own takes another Rust job's", () => {
  const ci = nativeJobs();
  const stores = Object.entries(ci.jobs).flatMap(([job, { steps }]) => (steps ?? []).map((s) => ({ ...s, job }))).filter((s) => /gate and its build store/.test(s.name ?? ""));
  const jobs = ["shards-windows", "shards-macos", "closure-windows", "closure-macos"];
  assert.equal(stores.length, jobs.length * 2, "one restore and one save per native job");
  for (const job of jobs) {
    const pair = stores.filter((step) => step.job === job);
    assert.equal(pair.length, 2, job);
    const restore = pair.find((step) => /^Restore/.test(step.name));
    const save = pair.find((step) => /^Save/.test(step.name));
    assert.ok(restore && save, job);
    assert.equal(restore.with.path, save.with.path, `${job}: save and restore cover the same paths`);
    assert.equal(restore.with.key, save.with.key, `${job}: save and restore use the same key`);
  }
  for (const step of stores) {
    const paths = step.with.path.split("\n").map((l) => l.trim()).filter(Boolean);
    for (const dir of ["${{ runner.temp }}/gate-cache", "~/.cache/RustRight", "D:/RustRightGate/cache"]) {
      assert.ok(paths.includes(`${dir}/*`) && !paths.includes(dir), `${step.job}: cache entries, never the bare directory`);
      for (const name of ["*.lock", "active-users"]) assert.ok(paths.includes(`!${dir}/${name}`), `${step.job}: ${name} stays out of ${dir}`);
    }
    const gateHome = "${{ runner.temp }}/gate-home";
    assert.ok(!paths.includes(gateHome), `${step.job}: never archive the entire proof store`);
    for (const name of ["cache", "jobs", "logs", "runs"]) {
      assert.ok(paths.includes(`!${gateHome}/${name}`), `${step.job}: ${name} is not restored from a cache`);
      assert.ok(!paths.some((p) => p === `${gateHome}/${name}` || p.startsWith(`${gateHome}/${name}/`)), `${step.job}: never explicitly add ${name}`);
    }
    if (!/^Restore/.test(step.name)) continue;
    // The gate compiles every crate into one folder, so any Rust store of the host helps. An npm job (empty cacheKey) must match none.
    const [own, any, ...rest] = String(step.with["restore-keys"]).split("\n").map((l) => l.trim()).filter(Boolean);
    assert.deepEqual(rest, []);
    const prefix = step.with.key.slice(0, step.with.key.indexOf("${{ matrix.cacheKey }}"));
    assert.ok(prefix.includes("${{ runner.os }}") && prefix.includes("hashFiles('rust-toolchain.toml')"), `${step.name}: per host and toolchain`);
    assert.equal(own, `${prefix}\${{ matrix.cacheKey }}-`);
    // A closure job runs plain `cargo check` into target/, so another job's gate store is of no use to it.
    assert.equal(any, /^closure-/.test(step.job) ? undefined : `${prefix}\${{ matrix.rust && 'rk-' || 'no-rust' }}`, step.job);
  }
});

test("a closure job caches the repository's target/ once when it checks a root-workspace crate", () => {
  const ci = nativeJobs();
  const manifests = { "Cargo.toml": "[workspace]\n", "crates/a/Cargo.toml": "[package]\n", "crates/b/Cargo.toml": "[package]\n", "crates/own/Cargo.toml": "[workspace]\n" };
  for (const job of ["closure-windows", "closure-macos"]) {
    const { run } = ci.jobs[job].steps.find((s) => s.id === "crate-workspaces");
    const named = (tokens) => {
      const cwd = folder(manifests);
      const done = spawnSync(BASH, ["-c", run], { cwd, encoding: "utf8", env: { ...process.env, GATE_TOKENS: tokens, GITHUB_OUTPUT: "out.txt" } });
      assert.equal(done.status, 0, done.stderr);
      return fs.readFileSync(path.join(cwd, "out.txt"), "utf8").trim().split("\n").slice(1, -1);
    };
    assert.deepEqual(named("rust-check:a rust-check:b rust-check:own"), ["crates/own -> target", ". -> target"], job);
    assert.deepEqual(named("rust-check:own"), ["crates/own -> target"], job);
  }
});
test("L283: the repository preflight finds its parser in the folder it runs in, with no copy's link file", () => {
  const dir = folder({ "node_modules/smol-toml/package.json": fs.readFileSync(path.join(root, "node_modules/smol-toml/package.json"), "utf8") });
  const git = (...args) => execFileSync("git", ["-C", dir, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", ...args], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  git("init", "-q");
  git("commit", "--allow-empty", "-qm", "one");
  const parent = git("rev-parse", "HEAD");
  git("update-ref", "refs/remotes/origin/main", parent);
  git("commit", "--allow-empty", "-qm", "two");
  const commit = git("rev-parse", "HEAD");
  assert.deepEqual(managedInputs(dir, { GATE_COMMIT: commit, GATE_LANE: "check" }), { commit, parent, source: dir });
});

test("a .gate.toml with the same table twice is refused with both lines; arrays, strings and this repository's own file are not", () => {
  const twice = '[workspace.a]\ndir = "."\n\n[workspace.b]\ntests = [\n  "x",\n]\n\n[ workspace . a ] # again\nkind = "node"\n';
  assert.deepEqual(repeatedGateTables(twice), [".gate.toml:9: [workspace.a] is written a second time (first at line 1); the steps of one of the two never run"]);
  const fine = '[workspace.a]\nnote = """\n[workspace.a]\n"""\nreads = [\n  ["x"],\n]\n[[step]]\nn = 1\n[[step]]\nn = 2\n[workspace.b]\n';
  assert.deepEqual(repeatedGateTables(fine), []);
  assert.deepEqual(repeatedGateTables(fs.readFileSync(path.join(root, ".gate.toml"), "utf8")), []);
});

test("the owner pass stays retired: no live prompt or document tells anyone to make one (29 December 2026)", () => {
  const retired = [/right-ctl-pass/, /opens only (?:for|with) (?:an|a valid) owner pass/i, /mint(?:s|ed)? (?:the|an|a) owner pass/i];
  const history = /^(docs\/(audits|archive|plans)\/|docs\/design\/ADR-0005|docs\/design\/SUITE-QA-ARCHITECTURE\.md$|ci\/consumers\/|scripts\/ci\/reported-failures\.test\.mjs$)|CHANGELOG\.md$/;
  const told = (text) => retired.some((pattern) => pattern.test(text));
  assert.ok(told("run `right-ctl-pass mint --app pulse --days 7`") && told("The door opens only with a valid owner pass"));
  const files = execFileSync("git", ["-C", root, "ls-files", "-z", "*.md", "*.rs", "*.go", "*.toml", "*.swift", "*.mjs"], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }).split("\0").filter((file) => file && !history.test(file) && fs.existsSync(path.join(root, file)));
  assert.deepEqual(files.filter((file) => told(fs.readFileSync(path.join(root, file), "utf8"))), []);
});
