import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { readObjects } from "./ci/source-tree.mjs";
import { regressionProblems } from "./ci/regressions-hold.mjs";
import { PENDING_TEST_BACKFILL, unitTestsPresentProblems } from "./ci/unit-tests-present.mjs";
import { cargoPackage, lockPathPackages, looksBinary, main, RULES, runRules, SHARED_BEHAVIOR } from "./preflight.mjs";

const tree = (t, files) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preflight-test-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  for (const [file, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), text);
  }
  return { root, files: Object.keys(files) };
};
const run = (only, t, files) => runRules({ ...tree(t, files), only: [only] }).failures;

test("cargoPackage reads [package] only, never a dependency's version", () => {
  const pkg = cargoPackage('[package]\nname = "rightkit-a"\nversion = "0.2.0"\npublish = false\n\n[dependencies]\nrightkit-b = { version = "=9.9.9" }\nversion = "1.0.0"\n');
  assert.deepEqual(pkg, { name: "rightkit-a", version: "0.2.0", publish: false });
  assert.equal(cargoPackage('[package]\nname = "x"\nversion = "1.0.0"\n').publish, true);
});

test("lockPathPackages keeps path packages and drops registry ones", () => {
  const lock = 'version = 4\n\n[[package]]\nname = "rightkit-a"\nversion = "0.6.0"\ndependencies = [\n "serde",\n]\n\n[[package]]\nname = "serde"\nversion = "1.0.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n';
  assert.deepEqual(lockPathPackages(lock), [{ name: "rightkit-a", version: "0.6.0", source: false }]);
});

test("consumer-locks refuses every tracked lock behind its path crate, spikes included", (t) => {
  const crate = '[package]\nname = "rightkit-a"\nversion = "0.6.1"\n';
  const stale = '[[package]]\nname = "rightkit-a"\nversion = "0.6.0"\n';
  const failures = run("consumer-locks", t, { "crates/rightkit-a/Cargo.toml": crate, "ci/consumers/wv2/Cargo.lock": stale, "spikes/old/Cargo.lock": stale, "desktop-app-template/Cargo.lock": stale });
  assert.deepEqual(failures.map((f) => f.problem.split(" lists ")[0]).sort(), ["ci/consumers/wv2/Cargo.lock", "desktop-app-template/Cargo.lock", "spikes/old/Cargo.lock"], "every tracked lock is checked");
  for (const f of failures) assert.match(f.problem, / lists rightkit-a 0\.6\.0 but crates\/rightkit-a\/Cargo\.toml is 0\.6\.1/);
  assert.match(failures[0].fix, /version = "0\.6\.1"/);
});

test("consumer-locks: a sibling version bump that leaves a dependent crate's own lock stale fails, naming that lock", (t) => {
  const manifest = (name, version) => `[package]\nname = "${name}"\nversion = "${version}"\n`;
  const lock = (...entries) => `version = 4\n${entries.map(([name, version]) => `\n[[package]]\nname = "${name}"\nversion = "${version}"\n`).join("")}`;
  const files = {
    "crates/rightkit-a/Cargo.toml": manifest("rightkit-a", "0.6.1"),
    "crates/rightkit-a/Cargo.lock": lock(["rightkit-a", "0.6.1"]),
    "crates/rightkit-b/Cargo.toml": manifest("rightkit-b", "0.2.0"),
    // b path-depends on a and was last locked at a 0.6.0: stale after a's bump to 0.6.1.
    "crates/rightkit-b/Cargo.lock": lock(["rightkit-b", "0.2.0"], ["rightkit-a", "0.6.0"]),
    "crates/rightkit-c/Cargo.toml": manifest("rightkit-c", "0.3.0"),
    "crates/rightkit-c/Cargo.lock": lock(["rightkit-c", "0.3.0"], ["rightkit-a", "0.6.1"]),
    "crates/rightkit-d/Cargo.toml": manifest("rightkit-d", "0.4.1"),
    "crates/rightkit-d/Cargo.lock": lock(["rightkit-d", "0.4.0"], ["rightkit-a", "0.6.0"]),
  };
  const failures = run("consumer-locks", t, files);
  assert.deepEqual(failures.map((f) => f.problem.split(" lists ")[0]), ["crates/rightkit-b/Cargo.lock", "crates/rightkit-d/Cargo.lock", "crates/rightkit-d/Cargo.lock"]);
  assert.match(failures[0].problem, /^crates\/rightkit-b\/Cargo\.lock lists rightkit-a 0\.6\.0 but crates\/rightkit-a\/Cargo\.toml is 0\.6\.1/);
  assert.match(failures[0].fix, /crates\/rightkit-b/);
  assert.match(failures[1].problem, /rightkit-d 0\.4\.0 but crates\/rightkit-d\/Cargo\.toml is 0\.4\.1/, "a crate's own entry in its own lock is checked too");
  assert.deepEqual(run("consumer-locks", t, { ...files, "crates/rightkit-b/Cargo.lock": files["crates/rightkit-c/Cargo.lock"].replace("rightkit-c", "rightkit-b").replace("0.3.0", "0.2.0"), "crates/rightkit-d/Cargo.lock": lock(["rightkit-d", "0.4.1"], ["rightkit-a", "0.6.1"]) }), []);
  assert.deepEqual(run("consumer-locks", t, { ...files, "Cargo.lock": lock(["rightkit-a", "0.1.0"]) }).map((f) => f.problem.split(" lists ")[0]).filter((p) => p === "Cargo.lock"), ["Cargo.lock"], "the root lock is checked too");
});

test("consumer-locks refuses a lock whose path crate lacks a dependency the crate always needs", (t) => {
  const manifest = `[package]
name = "rightkit-a"
version = "0.6.1"

[dependencies]
serde = "1"
renamed = { package = "real-name", version = "1" }
extra = { version = "1", optional = true }

[target.'cfg(windows)'.dependencies]
windows-sys = "0.61"

[target.'cfg(unix)'.build-dependencies]
cc = "1"

[dev-dependencies]
tempfile = "3"
`;
  const lock = (...deps) => `version = 4\n\n[[package]]\nname = "rightkit-a"\nversion = "0.6.1"\ndependencies = [\n${deps.map((dep) => ` "${dep}",\n`).join("")}]\n`;
  const check = (...deps) => run("consumer-locks", t, { "crates/rightkit-a/Cargo.toml": manifest, "ci/consumers/wv2/Cargo.lock": lock(...deps) }).map((f) => f.problem);
  assert.deepEqual(check("cc", "real-name", "serde", "windows-sys 0.61.2"), []);
  const [problem, ...others] = check("serde");
  assert.deepEqual(others, []);
  assert.match(problem, /^ci\/consumers\/wv2\/Cargo\.lock lists rightkit-a without cc, real-name, windows-sys, which crates\/rightkit-a\/Cargo\.toml requires/);
});

test("a rule that throws is a FAIL, never a pass", (t) => {
  const { root, files } = tree(t, RIGHTKIT);
  const { failures } = runRules({ root, files, repo: path.join(root, "missing"), only: ["eol-pinned"] });
  assert.equal(failures.length, 1);
  assert.match(failures[0].problem, /^the rule itself failed/);
});

test("every rule names its scan-gap family or the invariant it enforces", () => {
  for (const rule of RULES) assert.match(rule.gap, /^(G\d{2}|P\d+|SC-R\d+|EC-\d{2}|EN2–EN7|GC-A\d{2}|C3-\d{2}|SF-\d{2}|OW-\d{2}|CA-\d{2}|LG-\d{2})$/, rule.id);
});

// ---- P2 of docs/PIPELINE-ARCHITECTURE.md; the rest of P2 and P9 is in preflight-offline.test.mjs -------------------------------------------------------------------------
const PREFLIGHT = fileURLToPath(new URL("./preflight.mjs", import.meta.url));
const git = (cwd, ...args) => execFileSync("git", args, { cwd, encoding: "utf8" });
test("P2: --repo checks another repository's committed files, not its working tree", (t) => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preflight-repo-"));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  git(repo, "init", "-q");
  for (const [k, v] of [["user.email", "t@example.test"], ["user.name", "t"], ["core.autocrlf", "false"]]) git(repo, "config", k, v);
  fs.mkdirSync(path.join(repo, "scripts"));
  fs.writeFileSync(path.join(repo, "scripts/preflight.mjs"), "// the file that makes this tree RightKit's\n");
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", "no pinned line endings");
  const run = (...args) => spawnSync(process.execPath, [PREFLIGHT, "--repo", repo, "--only", "eol-pinned", ...args], { encoding: "utf8" });
  const red = run();
  assert.equal(red.status, 1, red.stdout + red.stderr);
  assert.match(red.stdout, /FAIL eol-pinned \(G25\): 1 tracked text file/);
  fs.writeFileSync(path.join(repo, ".gitattributes"), "* text=auto eol=lf\n");
  assert.equal(run().status, 1, "an uncommitted fix is not what is pushed");
  assert.equal(run("--worktree").status, 0, "the working tree a compile would see is clean");
  git(repo, "add", ".gitattributes");
  git(repo, "commit", "-q", "-m", "pinned");
  const green = run();
  assert.equal(green.status, 0, green.stdout + green.stderr);
});

// ---- G25 and G26: what only a Windows or a macOS runner showed ---------------------------------------------------------------------
// Both police RightKit's own tree: they switch on scripts/preflight.mjs being committed, so an app checked from here stays quiet.
const RIGHTKIT = { "scripts/preflight.mjs": "// the file that makes this tree RightKit's\n" };
// The Right Suite API projections as .gitattributes pinned them when rightkit#1175 added the Swift one: three of four.
const SUITE_PINS = ["/contracts/right-suite-api.v1.json", "/crates/rightkit-license/src/suite_api_generated.rs", "/packages/app-update/src/suite-api.generated.ts"].map((f) => `${f} text eol=lf\n`).join("");
const SWIFT_PROJECTION = "swift/RightKitSwift/Sources/RightKitLicense/RightSuiteAPI.generated.swift";
test("G25: a text file whose line ending is left to the host is refused (the Swift Right Suite API projection of rightkit#1175); one default pin removes the class", (t) => {
  const suite = { ...RIGHTKIT, "contracts/right-suite-api.v1.json": "{}\n", "crates/rightkit-license/src/suite_api_generated.rs": "pub const A: u32 = 1;\n", "packages/app-update/src/suite-api.generated.ts": "export const A = 1;\n", [SWIFT_PROJECTION]: "// generated\npublic enum RightSuiteAPI {}\n" };
  // These two lines pin the files the fixture itself needs, so the Swift projection is the only text file left to the host.
  const historical = tree(t, { ...suite, ".gitattributes": `${SUITE_PINS}/.gitattributes text eol=lf\n/scripts/preflight.mjs text eol=lf\n` });
  const red = runRules({ ...historical, only: ["eol-pinned"] }).failures;
  assert.equal(red.length, 1);
  assert.match(red[0].problem, new RegExp(`^1 tracked text file\\(s\\) have no pinned line ending: .*\\(${SWIFT_PROJECTION.replaceAll(".", "\\.")}\\)$`));
  assert.match(red[0].fix, /make `\* text=auto eol=lf` the first line of \.gitattributes/);
  // The repository's answer: one default for every text file, so the next generated file needs no line of its own.
  const fixed = tree(t, { ...suite, ".gitattributes": `* text=auto eol=lf\n${SUITE_PINS}` });
  assert.deepEqual(runRules({ ...fixed, only: ["eol-pinned"] }).failures, []);
});

test("G25: -text, eol=crlf, binary files and files without a line break do not depend on the host; text-set, vendored and unpinned files do", (t) => {
  const { root, files } = tree(t, {
    ...RIGHTKIT,
    ".gitattributes": "/.gitattributes text eol=lf\n/scripts/preflight.mjs text eol=lf\n/kept.txt -text\n/run.cmd text eol=crlf\n/notes.md text\n",
    "kept.txt": "bytes\r\nkept\r\n", // -text: git converts nothing, on any host
    "run.cmd": "@echo off\r\n", // eol=crlf: the same conversion on every host
    "image.bin": "\0\0\u0089PNG\r\n\0", // binary by content
    "one-line.json": '{"a":1}', // no line break, so nothing to convert
    "empty.txt": "",
    "notes.md": "text is set, eol is not\n", // the host decides
    "vendor/lib/a.txt": "vendored bytes are the ones that get hashed\n",
    "node_modules/x/b.txt": "installed, not tracked\n",
  });
  const [failure, ...rest] = runRules({ root, files, only: ["eol-pinned"] }).failures;
  assert.equal(rest.length, 0);
  assert.match(failure.problem, /^2 tracked text file\(s\) have no pinned line ending: .*\(notes\.md, vendor\/lib\/a\.txt\)$/);
});

test("G25 and G26 stay quiet on a repository that is not RightKit's; looksBinary is git's own test", (t) => {
  const { root, files } = tree(t, { "src/a.txt": "no attributes at all\n", "src/a.test.mjs": "const app = tempDir(t);\nassert.equal(f(), path.join(app, 'x'));\nrealpathSync(app);\n" });
  assert.deepEqual(runRules({ root, files, only: ["eol-pinned", "tmpdir-realpath"] }).failures, []);
  assert.equal(looksBinary(Buffer.from("plain\r\ntext\n")), false);
  assert.equal(looksBinary(Buffer.from("tab\tand é as utf-8\n")), false);
  assert.equal(looksBinary(Buffer.from("a\0b")), true, "a NUL");
  assert.equal(looksBinary(Buffer.from("a\rb")), true, "a lone CR");
  assert.equal(looksBinary(Buffer.alloc(300, 1)), true, "mostly non-printable bytes");
});

const OUTDATED_TEST = "packages/outdated/outdated-command.test.mjs";
// packages/outdated/outdated-command.test.mjs at 8e14bf6d (before #1187), its first test verbatim but for how `app` is bound. Every fixture
// line starts with "|", stripped here, so none of them reads as a test( of this file.
const outdatedTest = (bind) => `
|import assert from "node:assert/strict";
|import { realpathSync } from "node:fs";
|import path from "node:path";
|import test from "node:test";
|import { findOutdatedPackage, resolveOutdatedBin } from "./outdated-command.mjs";
|
|test("npm-flat layout: the updater installed beside @rightkit/release is found and run with the caller's arguments and cwd", (t) => {
|  const app = ${bind};
|  installRelease(path.join(app, "node_modules", "@rightkit", "release"));
|  installOutdated(path.join(app, "node_modules", "@rightkit", "outdated"));
|  const releaseDir = path.join(app, "node_modules", "@rightkit", "release");
|  assert.equal(findOutdatedPackage(releaseDir), path.join(app, "node_modules", "@rightkit", "outdated"));
|  assert.equal(resolveOutdatedBin(releaseDir), path.join(app, "node_modules", "@rightkit", "outdated", "dist", "bin.js"));
|  const ok = runCli(releaseDir, ["update", "run", "--repo", "r with space", "--dry-run"], app);
|  assert.equal(ok.status, 0, ok.stderr);
|  assert.deepEqual(JSON.parse(ok.stdout), { args: ["run", "--repo", "r with space", "--dry-run"], cwd: realpathSync(app) });
|});
`.replace(/^\|/gm, "");

test("G26: a temp directory passed to realpath and also compared unresolved is refused (outdated-command.test.mjs before #1187); resolving it where it is made passes", (t) => {
  const source = outdatedTest("tempDir(t)");
  const line = source.split("\n").findIndex((l) => l.includes("assert.equal(findOutdatedPackage")) + 1;
  const red = run("tmpdir-realpath", t, { ...RIGHTKIT, [OUTDATED_TEST]: source });
  assert.equal(red.length, 1);
  assert.match(red[0].problem, new RegExp(`^${OUTDATED_TEST.replaceAll(".", "\\.")}:${line} compares app, a temp directory this test keeps unresolved, although the same test passes app to realpath`));
  assert.match(red[0].fix, /bind app to realpathSync\(\.\.\.\) where the test creates it/);
  // #1187's fix, and the same thing spelled the other ways it can be spelled.
  for (const bind of ["realpathSync(tempDir(t))", "fs.realpathSync(mkdtempSync(path.join(os.tmpdir(), 'x-')))", "await realpath(tmp())"]) {
    assert.deepEqual(run("tmpdir-realpath", t, { ...RIGHTKIT, [OUTDATED_TEST]: outdatedTest(bind) }), [], bind);
  }
});

test("G26 reports only the contradiction: a nested call, a derived path, a test that never resolves it and another test's directory are not it", (t) => {
  const block = (name, ...lines) => [`test("${name}", (t) => {`, ...lines.map((l) => `  ${l}`), "});"].join("\n");
  const subjects = (...tests) => run("tmpdir-realpath", t, { ...RIGHTKIT, "a.test.mjs": tests.join("\n") }).map((f) => f.subject);
  // disk-command.test.mjs: the directory is inside existsSync(...), not an operand of the assertion.
  assert.deepEqual(subjects(block("nested", "const mount = tempDir(t);", "const real = realpathSync(mount);", 'assert.equal(existsSync(path.join(mount, "x")), false);')), []);
  // disk-command.test.mjs: `target` comes from another call, so it is not known to be an unresolved temp root.
  assert.deepEqual(subjects(block("derived", "const base = tempDir(t);", "const target = installedPackage(base);", "realpathSync(target);", "assert.equal(resolveInstalledCli(base), target);")), []);
  // The assertion resolves the expected side too.
  assert.deepEqual(subjects(block("both sides", "const app = tempDir(t);", 'assert.equal(realpathSync(find(app)), realpathSync(path.join(app, "x")));')), []);
  // One test resolves its directory; another, with its own binding, compares without resolving.
  assert.deepEqual(subjects(block("resolves", "const app = tempDir(t);", "realpathSync(app);"), block("echoes", "const app = tempDir(t);", 'assert.equal(echo(app), path.join(app, "x"));')), []);
  // The contradiction itself, with let, a qualified realpath, a bare operand and an object operand.
  assert.deepEqual(subjects(block("let", "let dir = tmpDir();", "fs.realpathSync(dir);", "assert.equal(found.dir, dir);")), ["dir"]);
  assert.deepEqual(subjects(block("object", "const app = mkdtempSync(path.join(os.tmpdir(), 'x-'));", "realpathSync.native(app);", 'assert.deepEqual(result, { dir: path.resolve(app, "y") });')), ["app"]);
});

// git quotes a non-ASCII path unless the listing is NUL-split; a quoted path matched no crate folder and was never judged.
test("published-contents-frozen judges a changed file whose path git would quote", (t) => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preflight-frozen-"));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const save = (file, text) => { fs.mkdirSync(path.dirname(path.join(repo, file)), { recursive: true }); fs.writeFileSync(path.join(repo, file), text); };
  const commit = (message) => { git(repo, "add", "-A"); git(repo, "-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", message); };
  git(repo, "init", "-q", "-b", "main");
  save("Cargo.toml", '[workspace]\nmembers = ["crates/*"]\n');
  save("ci/published-versions.json", '{"registry":{"cargo":{"rightkit-a":"0.1.0"}}}\n');
  save("crates/rightkit-a/Cargo.toml", '[package]\nname = "rightkit-a"\nversion = "0.1.0"\n');
  save("crates/rightkit-a/src/é.rs", "pub fn one() {}\n");
  commit("start");
  git(repo, "update-ref", "refs/remotes/origin/main", "HEAD");
  git(repo, "checkout", "-q", "--detach");
  save("crates/rightkit-a/src/é.rs", "pub fn two() {}\n");
  commit("change");
  const saved = process.env.RK_PUSH_BEFORE;
  t.after(() => { if (saved === undefined) delete process.env.RK_PUSH_BEFORE; else process.env.RK_PUSH_BEFORE = saved; });
  delete process.env.RK_PUSH_BEFORE;
  const rule = RULES.find((r) => r.id === "published-contents-frozen");
  assert.deepEqual(rule.run({ repo, commit: "HEAD" }).map((f) => f.subject), ["rightkit-a"]);
  if (process.platform === "win32") return; // NTFS has no line breaks in names
  save("crates/rightkit-a/src/a\nb.rs", "\n");
  commit("line break in a name");
  assert.throws(() => rule.run({ repo, commit: "HEAD" }), /line break/);
});

test("registry-record-fresh asks for a refresh only when an old record could hide a published version", (t) => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preflight-record-"));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const save = (file, text) => { fs.mkdirSync(path.dirname(path.join(repo, file)), { recursive: true }); fs.writeFileSync(path.join(repo, file), text); };
  const commit = (message) => { git(repo, "add", "-A"); git(repo, "-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", message); };
  const record = (hoursAgo, version) => save("ci/published-versions.json", JSON.stringify({ registry: { cargo: { "rightkit-a": version } }, refreshedAt: new Date(Date.now() - hoursAgo * 3_600_000).toISOString() }));
  const manifest = (version) => save("crates/rightkit-a/Cargo.toml", `[package]\nname = "rightkit-a"\nversion = "${version}"\n`);
  const saved = process.env.RK_PUSH_BEFORE;
  t.after(() => { if (saved === undefined) delete process.env.RK_PUSH_BEFORE; else process.env.RK_PUSH_BEFORE = saved; });
  delete process.env.RK_PUSH_BEFORE;
  const ci = { head: process.env.GITHUB_HEAD_REF, ref: process.env.GITHUB_REF_NAME };
  t.after(() => { if (ci.head !== undefined) process.env.GITHUB_HEAD_REF = ci.head; if (ci.ref !== undefined) process.env.GITHUB_REF_NAME = ci.ref; });
  delete process.env.GITHUB_HEAD_REF; delete process.env.GITHUB_REF_NAME;
  const found = () => RULES.find((r) => r.id === "registry-record-fresh").run({ repo, commit: "HEAD" });
  git(repo, "init", "-q", "-b", "main");
  save("Cargo.toml", '[workspace]\nmembers = ["crates/*"]\n');
  manifest("0.2.0"); record(48, "0.1.0"); save("crates/rightkit-a/src/lib.rs", "pub fn one() {}\n");
  commit("start");
  git(repo, "update-ref", "refs/remotes/origin/main", "HEAD");
  git(repo, "checkout", "-q", "--detach");
  save("docs/a.md", "a\n"); commit("no crate changed");
  assert.deepEqual(found(), []);
  save("crates/rightkit-a/src/lib.rs", "pub fn two() {}\n"); commit("0.2.0 changed, and the record is two days old");
  assert.equal(found().length, 1);
  assert.match(found()[0].problem, /rightkit-a/);
  assert.match(found()[0].fix, /refresh-registry-record\.mjs/);
  assert.equal(found()[0].note, true, "a note where no batch or main branch points at the commit");
  const rules = RULES.filter((r) => r.id === "registry-record-fresh");
  const counts = () => { const { failures, notes } = runRules({ repo, commit: "HEAD", rules }); return [failures.length, notes.length]; };
  assert.deepEqual(counts(), [0, 1]);
  git(repo, "branch", "batch/next-1");
  assert.deepEqual(counts(), [1, 0], "a failure on a batch branch");
  git(repo, "branch", "-D", "batch/next-1");
  record(48, "0.2.0"); commit("the record lists 0.2.0: published-contents-frozen refuses it instead");
  assert.deepEqual(found(), []);
  record(1, "0.1.0"); commit("a fresh record says 0.2.0 is not live");
  assert.deepEqual(found(), []);
  record(48, "0.1.0"); manifest("0.2.1"); commit("a new version");
  assert.deepEqual(found(), []);
});

// The batched readers must answer what one git process per name answered: a lost object or path is a finding lost.
test("batched git reads: names with spaces, non-ASCII, a folder, a missing or outside path", (t) => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preflight-batch-"));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const as = ["-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false"];
  git(repo, "init", "-q", "-b", "main");
  fs.mkdirSync(path.join(repo, "docs"));
  fs.writeFileSync(path.join(repo, "docs", "é c.md"), "# C\n\n## One\n");
  fs.writeFileSync(path.join(repo, "docs", "C.md"), "# C\n\n## One\n");
  git(repo, "add", "-A");
  git(repo, ...as, "commit", "-q", "-m", "start (#1)");
  git(repo, "update-ref", "refs/remotes/origin/main", "HEAD");
  git(repo, "checkout", "-q", "--detach");
  const specs = ["HEAD:docs/é c.md", "HEAD:docs", "HEAD:docs/none.md", "HEAD:../none.md", "HEAD:./docs/C.md"];
  const read = readObjects(repo, specs, { batchBytes: 1 });
  assert.deepEqual(specs.map((spec) => read.get(spec)?.type), ["blob", "tree", undefined, undefined, "blob"]);
  assert.equal(read.get("HEAD:docs/é c.md").bytes.toString("utf8"), "# C\n\n## One\n");
});

test("G34 batches moved crates' Git reads independent of crate count and keeps package policy", (t) => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-moved-crates-"));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const save = (file, text) => {
    fs.mkdirSync(path.dirname(path.join(repo, file)), { recursive: true });
    fs.writeFileSync(path.join(repo, file), text);
  };
  const commit = (message) => {
    git(repo, "add", "-A");
    git(repo, "-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", message);
  };
  const count = 30;
  const pkg = (i) => `rightkit-${String(i).padStart(2, "0")}`;
  const old = (i) => `crates/old-${pkg(i)}`;
  const moved = (i) => `crates/new-${pkg(i)}`;
  const version = "0.1.0";
  const original = "#[cfg(test)]\nmod tests {\n    // old tests\n}\n";
  git(repo, "init", "-q", "-b", "main");
  save("Cargo.toml", '[workspace]\nmembers = ["crates/*"]\n');
  save("ci/published-versions.json", JSON.stringify({ registry: { cargo: Object.fromEntries(Array.from({ length: count }, (_, i) => [pkg(i), version])) } }));
  for (let i = 0; i < count; i++) {
    save(`${old(i)}/Cargo.toml`, `[package]\nname = "${pkg(i)}"\nversion = "${version}"\ninclude = ["src/**", "tests/**"]\n`);
    save(`${old(i)}/src/quoted é.rs`, original);
    save(`${old(i)}/tests/case.rs`, "// before\n");
    save(`${old(i)}/notes.md`, "before\n");
    if (i === 1) save(`${old(i)}/src/lib.rs`, 'include_str!("../tests/case.rs");\n');
    if (i === 2) save(`${old(i)}/src/removed.rs`, "pub fn removed() {}\n");
  }
  commit("baseline");
  git(repo, "update-ref", "refs/remotes/origin/main", "HEAD");
  git(repo, "checkout", "-q", "--detach");

  const move = (i) => {
    fs.renameSync(path.join(repo, old(i)), path.join(repo, moved(i)));
    // A pure move, excluded-file changes and Rust tests alone need no bump.
    save(`${moved(i)}/notes.md`, "after\n");
    save(`${moved(i)}/src/quoted é.rs`, i === 0 ? `pub fn new() {}\n${original}` : original.replace("old tests", "new tests"));
    save(`${moved(i)}/tests/case.rs`, "// after\n");
    if (i === 2) {
      fs.rmSync(path.join(repo, moved(i), "src/removed.rs"));
      save(`${moved(i)}/src/added.rs`, "pub fn added() {}\n");
    }
  };
  const runTraced = (name) => {
    const trace = path.join(repo, ".git", `trace-${name}.jsonl`);
    const saved = { before: process.env.RK_PUSH_BEFORE, trace: process.env.GIT_TRACE2_EVENT };
    delete process.env.RK_PUSH_BEFORE;
    process.env.GIT_TRACE2_EVENT = trace;
    let findings;
    try {
      findings = RULES.find((r) => r.id === "published-contents-frozen").run({ repo, commit: "HEAD" });
    } finally {
      if (saved.before === undefined) delete process.env.RK_PUSH_BEFORE; else process.env.RK_PUSH_BEFORE = saved.before;
      if (saved.trace === undefined) delete process.env.GIT_TRACE2_EVENT; else process.env.GIT_TRACE2_EVENT = saved.trace;
    }
    const commands = fs.readFileSync(trace, "utf8").trim().split("\n").map(JSON.parse).filter((row) => row.event === "start");
    return { findings, starts: commands.length };
  };

  move(0);
  commit("one move");
  const one = runTraced("one");
  for (let i = 1; i < count; i++) move(i);
  commit("thirty moves");
  const many = runTraced("many");
  assert.deepEqual(one.findings.map((p) => p.subject), [pkg(0)]);
  assert.match(one.findings[0].problem, /\(src\/quoted é\.rs\)/);
  assert.deepEqual(many.findings.map((p) => p.subject).sort(), [pkg(0), pkg(1), pkg(2)]);
  assert.match(many.findings.find((p) => p.subject === pkg(1)).problem, /\(tests\/case\.rs\)/);
  assert.match(many.findings.find((p) => p.subject === pkg(2)).problem, /\(src\/added\.rs, src\/removed\.rs\)/);
  assert.equal(many.starts, one.starts, `1 moved crate started ${one.starts} Git processes; ${count} moved crates started ${many.starts}`);
  t.diagnostic(`G34 Git starts: 1 moved crate = ${one.starts}; ${count} moved crates = ${many.starts}`);
});

const VALID_REGRESSIONS_JSON = JSON.stringify({
  schema: 1,
  project: "rightkit",
  version: "1",
  frozen: `1 ${"a".repeat(64)}`,
  cases: [{
    id: "R1",
    cause: "example mistake",
    platform: "any",
    trigger: "example trigger",
    expected: "example expected",
    observed: "example observed",
    entry: "scripts/example.mjs",
    broken: "0".repeat(40),
    fixed: "1".repeat(40),
    impact: "high",
    recurrence: 1,
    sources: ["commit 1111111"],
  }],
});

const EMPTY_BACKFILL = { rust: new Set(), npm: new Set(), swift: new Set() };

test("G46: unit-tests-present refuses untested Rust crates, NPM packages, and non-C Swift library targets", (t) => {
  const pkgSwift = `let package = Package(
    name: "RightKitSwift",
    products: [
        .library(name: "RightKitAlpha", targets: ["RightKitAlpha"]),
        .library(name: "RightKitBeta", targets: ["RightKitBeta"]),
        .library(name: "RightKitPillCABI", targets: ["RightKitPillCABI"]),
    ],
    targets: [
        .target(name: "RightKitAlpha"),
        .testTarget(name: "RightKitAlphaTests", dependencies: ["RightKitAlpha"]),
        .target(name: "RightKitBeta"),
        .target(name: "RightKitPillCABI"),
        .target(name: "CRightKitEngine"),
    ]
)\n`;
  const { root, files } = tree(t, {
    ...RIGHTKIT,
    "regressions.json": VALID_REGRESSIONS_JSON,
    "crates/rightkit-ok-inline/Cargo.toml": '[package]\nname = "rightkit-ok-inline"\nversion = "0.1.0"\n',
    "crates/rightkit-ok-inline/src/lib.rs": "#[tokio::test]\nasync fn works() {}\n",
    "crates/rightkit-ok-dir/Cargo.toml": '[package]\nname = "rightkit-ok-dir"\nversion = "0.1.0"\n',
    "crates/rightkit-ok-dir/src/lib.rs": "pub fn ok() {}\n",
    "crates/rightkit-ok-dir/tests/smoke.rs": "#[test]\nfn smoke() {}\n",
    "crates/rightkit-untested/Cargo.toml": '[package]\nname = "rightkit-untested"\nversion = "0.1.0"\n',
    "crates/rightkit-untested/src/lib.rs": "pub fn no_tests() {}\n",
    "packages/ok-file/package.json": '{"name":"@rightkit/ok-file","version":"0.1.0"}\n',
    "packages/ok-file/src/index.test.ts": "test('ok', () => {});\n",
    "packages/ok-script/package.json": '{"name":"@rightkit/ok-script","version":"0.1.0","private":true,"scripts":{"test":"node score.mjs --self-test"}}\n',
    "packages/untested-pkg/package.json": '{"name":"@rightkit/untested-pkg","version":"0.1.0","scripts":{"test":"echo \\"Error: no test specified\\""}}\n',
    "packages/untested-pkg/src/index.ts": "export const x = 1;\n",
    "swift/RightKitSwift/Package.swift": pkgSwift,
  });
  const findings = unitTestsPresentProblems({ root, files, pending: EMPTY_BACKFILL });
  assert.deepEqual(
    findings.map((f) => f.subject).sort(),
    ["@rightkit/untested-pkg", "RightKitBeta", "rightkit-untested"],
    `expected exactly the 3 untested units, got: ${JSON.stringify(findings)}`,
  );
});

test("G46: Go tests of a crate's built program count only when Gate runs them on macOS and Windows", (t) => {
  const mac = '-count=1 ./programs/tool -args "$GATE_TARGET_DIR"';
  const win = '-count=1 ./programs/tool -args "%GATE_TARGET_DIR%"';
  const step = (system, rest) => `{ systems = ["${system}"], cmd = ${JSON.stringify(`go -C qa/go test ${rest}`)} }`;
  const steps = (edit = (rest) => rest) => [step("macos", edit(mac)), step("windows", edit(win))];
  const goTest = 'package tool_test\n\nfunc TestMain(m *testing.M) {}\n\nfunc TestIt(t *testing.T) {\n\tprograms.Path(t, "rightkit-tool")\n}\n';
  const untested = (ran, source = goTest, file = "tool_test.go") => run("unit-tests-present", t, {
    ...RIGHTKIT,
    "regressions.json": VALID_REGRESSIONS_JSON,
    ".gate.toml": `[workspace.rightkit-tool]\nextra_tests = [${ran.join(", ")}]\n`,
    "crates/rightkit-tool/Cargo.toml": '[package]\nname = "rightkit-tool"\nversion = "0.1.0"\n',
    "crates/rightkit-tool/src/main.rs": "fn main() {}\n",
    [`qa/go/programs/tool/${file}`]: source,
  }).length;
  assert.equal(untested(steps()), 0);
  for (const [why, ran, source, file] of [
    ["no step", []],
    ["one system", [step("macos", mac)]],
    ["no folder of programs, so every test skips", steps((rest) => rest.replace(/ -args.*/, ""))],
    ["the other system's variable", [step("macos", win), step("windows", mac)]],
    ["another package", steps((rest) => rest.replace("/tool", "/other"))],
    ["run no time", steps((rest) => rest.replace("-count=1", "-count=0"))],
    ["a filter", steps((rest) => `--run=None ${rest}`)],
    ["a hidden failure", steps((rest) => `${rest} || true`)],
    ["only TestMain", steps(), goTest.replace("TestIt(t", "helper(t")],
    ["another crate's program", steps(), goTest.replace("rightkit-tool", "rightkit-else")],
    ["the program only in a comment", steps(), goTest.replace("programs.Path", "// programs.Path")],
    ["a build tag", steps(), `//go:build linux\n\n${goTest}`],
    ["a file of one system", steps(), goTest, "tool_linux_test.go"],
  ]) assert.equal(untested(ran, source, file), 1, why);
});

test("G46: unit-tests-present fails when a PENDING_TEST_BACKFILL entry now has tests or was removed", (t) => {
  const pkgSwift = `let package = Package(
    name: "RightKitSwift",
    products: [
        .library(name: "RightKitFixed", targets: ["RightKitFixed"]),
    ],
    targets: [
        .target(name: "RightKitFixed"),
        .testTarget(name: "RightKitFixedTests", dependencies: ["RightKitFixed"]),
    ]
)\n`;
  const { root, files } = tree(t, {
    ...RIGHTKIT,
    "regressions.json": VALID_REGRESSIONS_JSON,
    "crates/rightkit-now-tested/Cargo.toml": '[package]\nname = "rightkit-now-tested"\nversion = "0.1.0"\n',
    "crates/rightkit-now-tested/src/lib.rs": "#[cfg(test)]\nmod tests { #[test] fn t() {} }\n",
    "packages/now-tested-pkg/package.json": '{"name":"@rightkit/now-tested-pkg","version":"0.1.0"}\n',
    "packages/now-tested-pkg/src/a.spec.mjs": "test('x', () => {});\n",
    "swift/RightKitSwift/Package.swift": pkgSwift,
  });
  const pending = {
    rust: new Set(["rightkit-now-tested", "rightkit-deleted-crate"]),
    npm: new Set(["now-tested-pkg"]),
    swift: new Set(["RightKitFixed"]),
  };
  const findings = unitTestsPresentProblems({ root, files, pending });
  assert.deepEqual(
    findings.map((f) => f.subject).sort(),
    ["RightKitFixed", "now-tested-pkg", "rightkit-deleted-crate", "rightkit-now-tested"],
  );
  for (const f of findings) assert.match(f.fix, /PENDING_TEST_BACKFILL/);
});

test("G46: unit-tests-present requires a valid, frozen schema 1 regressions.json", (t) => {
  const missing = run("unit-tests-present", t, { ...RIGHTKIT });
  assert.equal(missing.length, 1);
  assert.match(missing[0].problem, /regressions\.json is missing/);

  const unfrozen = JSON.parse(VALID_REGRESSIONS_JSON);
  delete unfrozen.frozen;
  const unfrozenFindings = run("unit-tests-present", t, {
    ...RIGHTKIT,
    "regressions.json": JSON.stringify(unfrozen),
  });
  assert.equal(unfrozenFindings.length, 1);
  assert.match(unfrozenFindings[0].problem, /no frozen seal/);

  const mismatch = JSON.parse(VALID_REGRESSIONS_JSON);
  mismatch.version = "2";
  const mismatchFindings = run("unit-tests-present", t, {
    ...RIGHTKIT,
    "regressions.json": JSON.stringify(mismatch),
  });
  assert.equal(mismatchFindings.length, 1);
  assert.match(mismatchFindings[0].problem, /frozen seal version/);

  assert.deepEqual(run("unit-tests-present", t, { ...RIGHTKIT, "regressions.json": VALID_REGRESSIONS_JSON }), []);
  assert.ok(PENDING_TEST_BACKFILL.rust instanceof Set && PENDING_TEST_BACKFILL.npm instanceof Set && PENDING_TEST_BACKFILL.swift instanceof Set);
});

test("every shared-behavior file exists, so none drops out of the check unseen", () => {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  assert.deepEqual([...SHARED_BEHAVIOR].filter((file) => !fs.existsSync(path.join(root, file))), []);
});

test("G47: a past failure that is back is refused, and an open one is listed only while it is open", () => {
  const check = { command: ["node", "scripts/regression/check-case.mjs"] };
  const register = { cases: [{ id: "R1", check }, { id: "R2", check }, { id: "R3" }] };
  const problems = (failing, known = {}) =>
    regressionProblems({ register, known, run: (id) => ({ ok: !failing.includes(id), text: `FAIL ${id}` }) }).map((p) => `${p.subject}: ${p.problem}`);
  assert.deepEqual(problems([]), []);
  assert.deepEqual(problems(["R2"]), ["R2: a past failure is back: FAIL R2"]);
  assert.deepEqual(problems(["R2"], { R2: "owner" }), []);
  assert.deepEqual(problems([], { R2: "owner" }), ["R2: R2 holds again"]);
  assert.deepEqual(problems([], { R3: "owner" }), ["R3: R3 is listed as open but has no check in regressions.json"]);
  const late = regressionProblems({ register, run: () => ({ ok: false, late: true }) }).map((p) => p.problem);
  assert.ok(late.length > 0 && late.every((p) => p.includes("was not checked") && !p.includes("is back")));
});

test("G48: tests behind a feature that no build turns on are refused, and pass once .gate.toml names it", (t) => {
  const crate = {
    ...RIGHTKIT,
    "crates/rightkit-a/Cargo.toml": '[package]\nname = "rightkit-a"\nversion = "0.1.0"\n[features]\nserver = []\n',
    "crates/rightkit-a/src/lib.rs": "",
    "crates/rightkit-a/tests/server.rs": '#![cfg(feature = "server")]\n#[test]\nfn answers() {}\n',
  };
  const refused = run("feature-tests-run", t, { ...crate, ".gate.toml": "" });
  assert.equal(refused.length, 1);
  assert.match(refused[0].problem, /rightkit-a: the gate never runs the tests behind server/);
  assert.deepEqual(run("feature-tests-run", t, { ...crate, ".gate.toml": '[workspace.rightkit-a]\nfeatures = "server"\n' }), []);
});
