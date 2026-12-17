import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync } from "node:child_process";
import { CLASS_A_RULES, generateSteps, libraryOf, plan, preflightScan, renderPlannedSteps, scanCommand, windowsEnvWords } from "./scan-steps.mjs";
import { repositoryName } from "../consumer-input-contracts.mjs";
import * as crateWorkspaces from "../crate-workspaces.mjs";
import * as appCheck from "../app-check.mjs";
import { runInstallHookCommand } from "./install-hook-command.mjs";
import { removeAgentHook } from "./install-hook.mjs";
import { planScans } from "../deterministic-scans.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const quiet = { out: () => {}, err: () => {} };
// These are source mapping tests, not qualification of all RightKit. Keep their
// real planner/command assertions while the public generator refuses standalone
// plans with a missing trusted check or a separately owed app qualification.
const renderRootRows = ({ host }) => renderPlannedSteps(ROOT, plan(ROOT, { platform: host, includeTests: true, quietTests: "local" }), { host });

test("T57: every Class A rule the planner emits for this repository is in scan --list, on every host", () => {
  for (const platform of ["linux", "darwin", "win32"]) {
    const rules = new Set(plan(ROOT, { platform, includeTests: true }).scans.filter(preflightScan).map((s) => s.id.split(":")[0]));
    const missing = [...rules].filter((r) => !CLASS_A_RULES.includes(r));
    assert.deepEqual(missing, [], `${platform}: planner rules missing from CLASS_A_RULES`);
  }
});

test("T57: the step list carries every planned row: each Class A row is a check or inside one, each Class B row a b or tests step", () => {
  for (const host of ["linux", "darwin", "win32"]) {
    const planned = plan(ROOT, { platform: host, includeTests: true, quietTests: "local" });
    if (planned.scans.some((s) => s.deferred && !s.advise) || planned.qualifyOwed?.length) {
      assert.throws(() => generateSteps(ROOT, { host }), /required (row|qualification work)/, `${host}: unsupported mandatory work is refused, never omitted`);
      continue;
    }
    const { list, notes } = generateSteps(ROOT, { host });
    const checkIds = new Set(list.checks.map((c) => c.id));
    assert.ok(checkIds.has("app-rules"), `${host}: the app check is a check`);
    for (const s of planned.scans.filter(preflightScan)) {
      if (s.deferred) { assert.ok(notes.some((n) => n.startsWith(`${s.id}:`)), `${host}: deferred ${s.id} is named in the notes`); continue; }
      assert.ok(checkIds.has(s.id) || checkIds.has(s.id.split(":")[0]), `${host}: ${s.id} has a check`);
    }
    const stepCount = list.workspaces.reduce((n, w) => n + w.b.length + w.tests.length, 0);
    for (const w of list.workspaces) for (const step of w.b) assert.ok((step.match(/ --no-run\b/g) ?? []).length <= 1, `${host}: ${step}`);
    const rustTests = planned.scans.filter((x) => x.class === "B" && x.tool === "cargo" && x.args[0] === "test" && !x.args.includes("--no-run")).length;
    const docRows = list.workspaces.reduce((n, w) => n + w.b.filter((c) => / cargo test .* --doc( |$)/.test(` ${c}`)).length, 0);
    assert.equal(stepCount, planned.scans.filter((x) => x.class === "B" || x.kind === "test").length + rustTests + docRows, `${host}: every test survives after preflight, a Rust test row twice (built, then run), and its doctests once`);
  }
});

test("a Rust test is built in b with --no-run and run in tests with the same words, and every cargo step is release", () => {
  const { list } = renderRootRows({ host: "linux" });
  for (const w of list.workspaces) {
    for (const t of w.tests.filter((c) => /(^| )cargo test /.test(c))) {
      const built = t.replace(" --no-fail-fast", "").replace(/ -- .*$/, "").replace(/( --lib)? --bins --tests$/, "").concat(" --no-run");
      assert.ok(w.b.some((b) => b === built || b.startsWith(`${built} `) || b.replace(/ --no-run$/, "") === t.replace(" --no-fail-fast", "").replace(/ -- .*$/, "")), `built in b: ${t}`);
    }
    for (const step of [...w.b, ...w.tests].filter((c) => / cargo (build|check|clippy|test|doc) /.test(` ${c} `.replace(/^ [A-Z_]+=\S+/, " ")))) {
      assert.match(step, /--profile release|--release/, step);
    }
  }
});

test("scan: an unknown rule cannot run (2), a broken file is a finding (1), a good one passes (0)", async () => {
  assert.equal(await scanCommand(["no-such-rule"], quiet), 2);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-scan-"));
  try {
    fs.writeFileSync(path.join(dir, "good.json"), "{\"a\": 1}\n");
    fs.writeFileSync(path.join(dir, "bad.json"), "{\"a\": \n");
    assert.equal(await scanCommand(["json-parse", "good.json"], { cwd: dir, ...quiet }), 0);
    assert.equal(await scanCommand(["json-parse", "bad.json"], { cwd: dir, ...quiet }), 1);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

// orthic#36 (reviewer's condition on rightkit#2284): the gate runs a check through cmd.exe on Windows, which does not
// take `NAME=value` words before a command. What the step list has to say to a check is an argument of `scan`.
test("no Class A check's command starts with a NAME=value word, on any host; app-rules is told the repository's name by an argument", () => {
  for (const host of ["linux", "darwin", "win32"]) {
    const { list } = renderRootRows({ host });
    const commands = list.checks.map((c) => c.cmd);
    assert.ok(commands.length > 500, `${host}: ${commands.length} checks`);
    assert.deepEqual(commands.filter((c) => /^\s*[A-Za-z_][A-Za-z0-9_]*=/.test(c)), [], `${host}: checks that only a POSIX shell can run`);
    assert.equal(list.checks.find((c) => c.id === "app-rules").cmd, "right-release scan --repository=rightkit app-rules", host);
  }
});

test("scan: --repository names the repository for app-rules for that run only; --inputs is taken and not read; a word that is not one of them cannot run", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-scan-words-"));
  const before = process.env.RK_REPOSITORY_NAME;
  try {
    fs.writeFileSync(path.join(dir, "good.json"), "{\"a\": 1}\n");
    fs.writeFileSync(path.join(dir, "bad.json"), "{\"a\": \n");
    const digest = "0123456789abcdef0123456789abcdef";
    assert.equal(await scanCommand([`--inputs=${digest}`, "json-parse", "good.json"], { cwd: dir, ...quiet }), 0);
    assert.equal(await scanCommand([`--inputs=${digest}`, "json-parse", "bad.json"], { cwd: dir, ...quiet }), 1, "the word changes nothing of what the rule finds");
    assert.equal(await scanCommand([`--inputs=${digest}`, "--repository=some-app", "json-parse", "good.json"], { cwd: dir, ...quiet }), 0, "both, in either order");
    assert.equal(await scanCommand(["--repository=some-app", `--inputs=${digest}`, "json-parse", "good.json"], { cwd: dir, ...quiet }), 0);
    // After the rule every word is a file: a file may be named like an option.
    fs.writeFileSync(path.join(dir, "--inputs=x.json"), "{\"a\": \n");
    assert.equal(await scanCommand(["json-parse", "--inputs=x.json"], { cwd: dir, ...quiet }), 1);
    const lines = [];
    const refused = async (...argv) => { lines.length = 0; return scanCommand(argv, { cwd: dir, out: () => {}, err: (l) => lines.push(l) }); };
    for (const argv of [
      ["--inputs=", "json-parse", "good.json"], ["--inputs=XYZ", "json-parse", "good.json"], [`--inputs=${digest}0`, "json-parse", "good.json"], [`--inputs=${digest.slice(1)}`, "json-parse", "good.json"],
      [`--inputs=${digest}`, `--inputs=${digest}`, "json-parse", "good.json"], ["--repository=", "app-rules"], ["--repository=a b", "app-rules"], ["--repository=a&b", "app-rules"], ["--repository=a\nb", "app-rules"],
      ["--repository=x", "--repository=x", "app-rules"], ["--no-such=1", "json-parse", "good.json"], ["--inputs", digest, "json-parse", "good.json"], [`--inputs=${digest}`], ["--repository=some-app"],
      [`--inputs=${digest.toUpperCase()}`, "json-parse", "good.json"], [`--inputs=${"g".repeat(32)}`, "json-parse", "good.json"], [`--inputs${digest}`, "json-parse", "good.json"], ["--repositorysome-app", "app-rules"], [],
    ]) {
      assert.equal(await refused(...argv), 2, JSON.stringify(argv));
      assert.match(lines.join("\n"), /^usage: right-release scan /, JSON.stringify(argv));
    }
    // A word is an option only from its first character on.
    assert.equal(await refused("x--repository=some-app", "json-parse", "good.json"), 2);
    assert.match(lines.join("\n"), /x--repository=some-app is not a Class A rule/);
    // app-rules reads the name while it runs, and the process is left as it was.
    const seen = [];
    const runAppCheck = (options) => { seen.push([process.env.RK_REPOSITORY_NAME, options.mode, options.commit]); return { exitCode: 0, lines: [], errLines: [] }; };
    delete process.env.RK_REPOSITORY_NAME;
    assert.equal(await scanCommand(["--repository=some-app", "app-rules"], { cwd: dir, ...quiet, runAppCheck }), 0);
    assert.equal(process.env.RK_REPOSITORY_NAME, undefined, "not left set");
    assert.equal(await scanCommand(["app-rules"], { cwd: dir, ...quiet, runAppCheck }), 0);
    process.env.RK_REPOSITORY_NAME = "from-the-shell";
    assert.equal(await scanCommand(["--repository=some-app", "app-rules"], { cwd: dir, ...quiet, runAppCheck }), 0);
    assert.equal(process.env.RK_REPOSITORY_NAME, "from-the-shell", "put back");
    assert.equal(await scanCommand(["app-rules"], { cwd: dir, ...quiet, runAppCheck }), 0);
    assert.deepEqual(seen, [["some-app", "commit", "HEAD"], [undefined, "commit", "HEAD"], ["some-app", "commit", "HEAD"], ["from-the-shell", "commit", "HEAD"]]);
    // A run that throws leaves the process as it was too.
    delete process.env.RK_REPOSITORY_NAME;
    await assert.rejects(scanCommand(["--repository=some-app", "app-rules"], { cwd: dir, ...quiet, runAppCheck: () => { throw new Error("stopped"); } }), /stopped/);
    assert.equal(process.env.RK_REPOSITORY_NAME, undefined);
    // The name reaches the rules: with no remote in the folder, repositoryName gives what the variable holds.
    process.env.RK_REPOSITORY_NAME = "some-app";
    assert.equal(repositoryName(dir), "some-app");
  } finally {
    if (before === undefined) delete process.env.RK_REPOSITORY_NAME; else process.env.RK_REPOSITORY_NAME = before;
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("the step list names the repository from the checkout's origin, and names none it could not pass as one plain word", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-scan-origin-"));
  const before = process.env.RK_REPOSITORY_NAME;
  delete process.env.RK_REPOSITORY_NAME;
  try {
    const git = (...args) => execFileSync("git", args, { cwd: dir, encoding: "utf8" });
    git("init", "-q", "-b", "main");
    fs.writeFileSync(path.join(dir, "README.md"), "mini\n");
    fs.writeFileSync(path.join(dir, "a.json"), "{}\n");
    git("add", "-A");
    git("-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "one");
    const appRules = () => generateSteps(dir, { host: "linux" }).list.checks.find((c) => c.id === "app-rules").cmd;
    assert.equal(appRules(), "right-release scan app-rules", "no origin: no name");
    git("remote", "add", "origin", "https://github.com/some-owner/some-app.git");
    assert.equal(appRules(), "right-release scan --repository=some-app app-rules");
    git("remote", "set-url", "origin", "git@github.com:some-owner/Some.App_2");
    assert.equal(appRules(), "right-release scan --repository=Some.App_2 app-rules");
    for (const odd of ["a&b", "a;b", "a$(b)", "a'b", "a%b%"]) {
      git("remote", "set-url", "origin", `https://github.com/some-owner/${odd}.git`);
      assert.equal(repositoryName(dir), odd, "the origin does give that name");
      assert.equal(appRules(), "right-release scan app-rules", `${odd} is not written into a command`);
    }
  } finally {
    if (before !== undefined) process.env.RK_REPOSITORY_NAME = before;
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

// S31 (gate v0.6): the Node planner emits scan check rows and workspace-level entries only. The root Cargo workspace stays one
// workspace (never one per crate) and no check carries a synthesised read-set.
test("S31: the root Cargo workspace is one `root` workspace; no per-crate split and no splitRootByCrate", async () => {
  const mod = await import("./scan-steps.mjs");
  assert.equal(mod.splitRootByCrate, undefined);
  assert.equal(mod.ROOT_CARGO_INPUTS, undefined);
  const { list } = renderRootRows({ host: "linux" });
  assert.ok(!list.workspaces.some((w) => w.id.startsWith("crate-")), "no crate-<name> workspace");
  const root = list.workspaces.find((w) => w.id === "root");
  assert.ok(root, "the root workspace holds the Cargo rows");
  assert.ok(list.workspaces.length < 10, `a handful of workspaces, not one per crate (${list.workspaces.length})`);
  assert.ok(root.b.some((b) => /(^| )-p rightkit-repo-graph( |$)/.test(b)), "a crate's row is a step of the root workspace");
});

test("S31: every check row reads the repository (no read-set) and names no `--inputs` word; check-reads.mjs is gone", () => {
  const { list } = renderRootRows({ host: "linux" });
  assert.ok(list.checks.length > 10);
  for (const c of list.checks) {
    assert.deepEqual(c.reads, ["."], c.id);
    assert.doesNotMatch(c.cmd, /--inputs=/, c.id);
  }
  assert.ok(list.checks.some((c) => c.id === "rustfmt" && c.files?.includes("*.rs")), "a per-file rule still names its files");
  assert.equal(fs.existsSync(new URL("./check-reads.mjs", import.meta.url)), false);
  assert.equal(fs.existsSync(new URL("./check-reads.test.mjs", import.meta.url)), false);
});

// orthic#36 proposal 85: `cargo test --no-run` builds no doctests, so a test row that ran them made rustdoc compile
// inside the test step, which the gate refuses. The test row names the built targets; the doctests are a b row.
test("85: every Rust test row names the targets --no-run built, and a crate's doctests are their own b row", () => {
  const { list } = renderRootRows({ host: "linux" });
  const cargoTests = list.workspaces.flatMap((w) => w.tests.filter((c) => /(^| )cargo test /.test(c)).map((t) => ({ w, t })));
  assert.ok(cargoTests.length > 200, `the real list has its Rust test rows (${cargoTests.length})`);
  for (const { w, t } of cargoTests) {
    const head = t.replace(/ -- .*$/, "");
    assert.match(head, / --bins --tests$/, `test row names its targets: ${t}`);
    assert.doesNotMatch(head, / --doc\b/, `no doctests in the test row: ${t}`);
    // a library's test row has its doctest row in b, with the same words but --doc for the targets
    if (/ --lib --bins --tests$/.test(head)) assert.ok(w.b.includes(t.replace(" --lib --bins --tests", " --doc")), `${w.id}: doctest row for ${t}`);
  }
  for (const w of list.workspaces) for (const d of w.b.filter((b) => / --doc( |$)/.test(b))) assert.doesNotMatch(d, / --no-run\b/, `${w.id}: the doctest row runs them: ${d}`);
  const graph = list.workspaces.find((w) => w.id === "root");
  assert.ok(graph.tests.some((t) => / -p rightkit-repo-graph .*--lib --bins --tests/.test(t)), "rightkit-repo-graph runs its lib, bins and tests");
  assert.ok(graph.b.some((b) => / -p rightkit-repo-graph .*--doc/.test(b)), "rightkit-repo-graph's doctests are a b row");
});

test("85: libraryOf finds a library by src/lib.rs or [lib], and doctest = false turns its doctests off", (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-lib-of-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const write = (f, text) => { fs.mkdirSync(path.dirname(path.join(dir, f)), { recursive: true }); fs.writeFileSync(path.join(dir, f), text); };
  write("crates/a/Cargo.toml", '[package]\nname = "a"\nversion = "0.1.0"\n');
  write("crates/a/src/lib.rs", "");
  write("crates/b/Cargo.toml", '[package]\nname = "b"\nversion = "0.1.0"\n');
  write("crates/b/src/main.rs", "fn main() {}\n");
  write("crates/c/Cargo.toml", '[package]\nname = "c"\nversion = "0.1.0"\n\n[lib]\npath = "lib.rs"\ndoctest = false\n');
  const dirs = new Map([["a", "crates/a"], ["b", "crates/b"], ["c", "crates/c"]]);
  const row = (name) => ({ tool: "cargo", args: ["test", "--profile", "release", "-p", name, "--locked"], cwd: "." });
  assert.deepEqual(libraryOf(dir, row("a"), dirs), { has: true, doctests: true });
  assert.deepEqual(libraryOf(dir, row("b"), dirs), { has: false, doctests: false });
  assert.deepEqual(libraryOf(dir, row("c"), dirs), { has: true, doctests: false });
  assert.deepEqual(libraryOf(dir, { tool: "cargo", args: ["test", "--locked"], cwd: "crates/a" }), { has: true, doctests: true });
});

test("a Windows step list has no step that starts with a NAME=value word: cmd.exe does not take it", () => {
  const word = /^[A-Za-z_][A-Za-z0-9_]*=/;
  const cmds = (list) => [
    ...list.setup.map((s) => s.cmd),
    ...list.checks.map((c) => c.cmd),
    ...list.workspaces.flatMap((w) => [...w.b, ...w.build, ...w.tests, ...(w.package ?? [])].map((s) => (typeof s === "string" ? s : s.cmd))),
  ];
  const win = cmds(renderRootRows({ host: "win32" }).list);
  assert.deepEqual(win.filter((c) => word.test(c)), [], "no Windows step starts with a NAME=value word");
  assert.ok(win.some((c) => c.startsWith('set "RUSTDOCFLAGS=-D warnings"&& cargo doc ')), "the rustdoc step sets its flags with set");
  // The POSIX hosts keep the form their shell takes.
  for (const host of ["linux", "darwin"]) {
    assert.ok(cmds(renderRootRows({ host }).list).some((c) => c.startsWith("RUSTDOCFLAGS='-D warnings' cargo doc ")), `${host}: the rustdoc step keeps NAME=value`);
  }
});

test("windowsEnvWords turns the leading NAME=value words into set, and leaves the rest of the step alone", () => {
  assert.equal(windowsEnvWords("RUSTDOCFLAGS='-D warnings' cargo doc --no-deps"), 'set "RUSTDOCFLAGS=-D warnings"&& cargo doc --no-deps');
  assert.equal(windowsEnvWords("RK_REPOSITORY_NAME=rightkit RK_CHECK_INPUTS=ab12 right-release scan x"), 'set "RK_REPOSITORY_NAME=rightkit"&& set "RK_CHECK_INPUTS=ab12"&& right-release scan x');
  assert.equal(windowsEnvWords("A='it'\"'\"'s & more' tool"), 'set "A=it\'s & more"&& tool');
  assert.equal(windowsEnvWords("cargo test --locked"), "cargo test --locked");
  assert.equal(windowsEnvWords("node -e FOO=1"), "node -e FOO=1", "a word after the program is an argument");
  assert.throws(() => windowsEnvWords("A=%PATH% tool"), /cannot be set for a Windows step/);
});

// The discovery helpers moved from gate/legacy-main.mjs to crate-workspaces.mjs. They had no tests of their own; these pin what the planner's inputs read from them.
const memoryTree = (files) => {
  const rel = (f) => path.relative("/r", f).split(path.sep).join("/");
  return {
    tracked: (name) => Object.keys(files).filter((f) => f === name || f.endsWith(`/${name}`)),
    readFile: (f) => { const body = files[rel(f)]; if (body === undefined) throw new Error(`absent ${rel(f)}`); return body; },
    exists: (f) => rel(f) in files,
  };
};

test("discoverNpmUnits reads pnpm-workspace.yaml globs, honours a negation, and names units from their package names", () => {
  const { tracked, readFile, exists } = memoryTree({
    "package.json": '{"name":"@acme/root"}', "pnpm-workspace.yaml": 'packages:\n  - "apps/*"\n  - "!apps/skip"\n',
    "apps/a/package.json": '{"name":"@acme/a"}', "apps/skip/package.json": '{"name":"@acme/skip"}', "tools/x/package.json": '{"name":"@acme/x"}',
  });
  assert.deepEqual(crateWorkspaces.discoverNpmUnits({ root: "/r", tracked, readFile, exists }), [{ name: "acme-a", dir: "apps/a" }]);
});

test("discoverPnpmRoots finds nested lock roots with a manifest, and skips node_modules and a lock with no package.json beside it", () => {
  const { tracked, exists } = memoryTree({
    "package.json": "{}", "tools/sub/package.json": "{}", "tools/sub/pnpm-lock.yaml": "", "node_modules/x/package.json": "{}", "node_modules/x/pnpm-lock.yaml": "", "lonely/pnpm-lock.yaml": "",
  });
  assert.deepEqual(crateWorkspaces.discoverPnpmRoots({ root: "/r", tracked, exists }), [".", "tools/sub"]);
});

test("discoverRustWorkspaces keeps a workspace's members and names the excluded member and the fixture it skips", () => {
  const { tracked, readFile } = memoryTree({
    "Cargo.toml": '[workspace]\nmembers = ["crates/a"]\nexclude = ["crates/b"]\n', "Cargo.lock": "", "crates/a/Cargo.toml": "", "crates/b/Cargo.toml": "", "fixtures/f/Cargo.toml": "",
  });
  const found = crateWorkspaces.discoverRustWorkspaces({
    root: "/r", tracked, readFile, fixtures: ["fixtures"],
    metadata: () => ({ cargoDir: ".", members: [{ name: "a", dir: "crates/a", manifest: "crates/a/Cargo.toml", publish: true }] }),
  });
  assert.deepEqual(found.units.map((u) => [u.name, u.dir, u.cargoDir]), [["a", "crates/a", "."]]);
  assert.deepEqual(found.skipped.map((s) => s.manifest), ["crates/b/Cargo.toml", "fixtures/f/Cargo.toml"]);
  assert.match(found.skipped[0].why, /excluded from the Cargo workspace \. by its manifest/);
  assert.match(found.skipped[1].why, /under the fixture directory fixtures/);
});

test("vendorOwners maps a vendored crate to every unit whose manifest points at it, and ignores a manifest it cannot read", () => {
  const manifests = { a: 'x = { path = "../../vendor/foo" }', c: "y = { path = '../../vendor/foo/' }" };
  const units = [{ name: "a" }, { name: "b" }, { name: "c" }];
  assert.deepEqual(crateWorkspaces.vendorOwners(units, (u) => { if (!(u.name in manifests)) throw new Error("absent"); return manifests[u.name]; }), { "vendor/foo": ["a", "c"] });
});

test("externalInputs follows a path that leaves the crate and stops on a computed include path", () => {
  const exists = () => true;
  const one = crateWorkspaces.externalInputs({ dir: "crates/a", files: ["crates/a/src/lib.rs"], readBlob: () => 'const X: &str = include_str!("../x.txt");', exists });
  assert.deepEqual(one, { paths: ["crates/x.txt"], unresolved: null, leavesCrate: null });
  const two = crateWorkspaces.externalInputs({ dir: "crates/a", files: ["crates/a/src/lib.rs"], readBlob: () => 'include!(concat!(env!("GEN"), "/g.rs"));', exists });
  assert.match(two.unresolved, /include macro with a computed path/);
});

test("the planner and the publish scan runner read the discovery helpers from crate-workspaces.mjs; nothing loads the old controller", async () => {
  assert.doesNotMatch(fs.readFileSync(new URL("./scan-steps.mjs", import.meta.url), "utf8"), /^import .*legacy-main/m, "scan-steps does not load the old controller");
  assert.match(fs.readFileSync(path.join(ROOT, "scripts", "ci", "run-deterministic-scans.mjs"), "utf8"), /import \{ externalInputs \} from "\.\.\/\.\.\/packages\/release\/crate-workspaces\.mjs";/);
  assert.equal(fs.existsSync(new URL("./legacy-main.mjs", import.meta.url)), false, "the old controller is gone");
  for (const name of ["discoverNpmUnits", "discoverPnpmRoots", "discoverRustWorkspaces", "discoverRustUnits", "vendorOwners", "externalInputs"]) assert.equal(typeof crateWorkspaces[name], "function", name);
  assert.equal(typeof appCheck.cargoProfileRuleLines, "function");
});

// Kept from affected-units.test.mjs (the old unit-list module went with the old controller): planScans is the planner's own.
test("planScans: dependency-freshness is off the blocking path unless advice is asked for", (t) => {
  const scratch = ((dir) => (fs.existsSync(dir) ? dir : os.tmpdir()))(process.platform === "win32" ? "D:\\scratch" : "/Volumes/D/scratch");
  const dir = fs.mkdtempSync(path.join(scratch, "rk-freshness-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.mkdirSync(path.join(dir, ".rightkit"), { recursive: true });
  fs.writeFileSync(path.join(dir, ".rightkit", "update.json"), "{}\n");
  const base = { changed: [], contentRoot: dir, rustUnits: [], npmUnits: [] };
  assert.equal(planScans(base).scans.some((x) => x.id === "dependency-freshness"), false);
  assert.equal(planScans({ ...base, freshnessAdvice: true }).scans.some((x) => x.id === "dependency-freshness"), true);
});

test("retiring the agent hook removes every form the installer wrote & preserves custom hooks", () => {
  const file = "node_modules/@rightkit/release/bin/rightkit-agent-hook.mjs";
  const custom = { type: "command", command: "node scripts/rightkit-agent-hook.mjs --report" };
  for (const old of ["node " + file, "node ../../.rightkit-managed/trusted-gates/123/" + file,
    'node "${CLAUDE_PROJECT_DIR}/../../.rightkit-managed/trusted-gates/123/' + file + '"',
    'node -e "require(require(\'node:path\').join(process.env.CLAUDE_PROJECT_DIR, \'tauri-app-next/' + file + '\'))"']) {
    const settings = { hooks: { PreToolUse: [{ matcher: "Bash", hooks: [custom, { type: "command", command: old, timeout: 5 }] }] } };
    assert.equal(removeAgentHook(settings), true);
    assert.equal(removeAgentHook(settings), false);
    assert.deepEqual(settings, { hooks: { PreToolUse: [{ matcher: "Bash", hooks: [custom] }] } });
    assert.equal(custom.command, "node scripts/rightkit-agent-hook.mjs --report");
  }
  const only = { hooks: { PreToolUse: [{ matcher: "Bash", hooks: [{ type: "command", command: "node " + file }] }] } };
  assert.equal(removeAgentHook(only), true);
  assert.deepEqual(only, {});
  assert.equal(removeAgentHook({}), false);
  assert.equal(JSON.parse(fs.readFileSync(path.join(ROOT, ".claude/settings.json"))).hooks, undefined, "RightKit's own settings carry no agent hook");
});

test("install-hook-command refuses outside a git repository, and inside one calls installHook without the old controller", async (t) => {
  const outside = [];
  assert.equal(await runInstallHookCommand({ cwd: ROOT, out: () => {}, err: (m) => outside.push(m), spawn: () => ({ status: 128, stdout: "", stderr: "fatal" }) }), 2);
  assert.deepEqual(outside, ["rightkit-gate: not inside a git repository"]);
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-install-hook-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const spawn = (cmd, args) => (args[0] === "rev-parse" && args[1] === "--show-toplevel" ? { status: 0, stdout: `${dir}\n`, stderr: "" } : { status: 1, stdout: "", stderr: "" });
  const lines = [];
  assert.equal(await runInstallHookCommand({ cwd: dir, out: (m) => lines.push(m), err: (m) => lines.push(m), spawn }), 0);
  assert.ok(lines.some((l) => /no git hook is written/.test(l)), lines.join("\n"));
  assert.equal(fs.existsSync(path.join(dir, ".claude", "settings.json")), false, "the retired agent hook is never written");
});

test("the qualification plan binds installed suites to the source, retains the trusted preflight and rejects an equal-count swap", async (t) => {
  const { generateQualificationPlan, verifyQualificationPlan, checkQaPlan } = await import("./qualification-plan.mjs");
  // Use the real QA crate, without any application build or installation.
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-stages-"));
  t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
  const root = path.join(tmp, "repo");
  const config = "desktop-app-template/right-release.config.json";
  const manifest = "desktop-app-template/journeys.toml";
  for (const file of [config, manifest, "desktop-app-template/qa-e2e", "scripts/generate-index.mjs", "INDEX.md"]) {
    fs.cpSync(path.join(ROOT, file), path.join(root, file), { recursive: true, filter: (src) => path.basename(src) !== "target" });
  }
  const git = (...args) => execFileSync("git", args, { cwd: root, stdio: "pipe" });
  git("init", "-q", "-b", "main");
  git("add", "-A");
  git("-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false", "commit", "-qm", "QA input");
  const host = process.platform;
  const file = path.join(tmp, "qualification.json");
  const id = "test:rust:desktop-app-template/qa-e2e:rightapp-qa-e2e";
  const generated = generateQualificationPlan(root, host);
  const put = (doc) => fs.writeFileSync(file, JSON.stringify(doc));
  const verify = () => verifyQualificationPlan(root, host, file);
  assert.deepEqual(generated.stages.map((s) => s.id), [id]);
  assert.deepEqual(generated.stages[0].targets.mac.journeys, ["J-001", "J-release"]);
  assert.deepEqual(generated.trustedPreflight.map((s) => s.id), ["generated-docs"]);
  assert.throws(() => generateSteps(root, { host }), /required qualification work/, "standalone still cannot omit installed QA");
  put(generated);
  assert.deepEqual(verify().plan, generated);
  const order = generated.releaseOrder[0];
  assert.equal(order.config, config);
  assert.deepEqual(order.prerequisites, { package: [], [id]: ["package"], publication: ["package", id] });
  const change = (edges) => put({ ...generated, releaseOrder: [{ ...order, prerequisites: { ...order.prerequisites, ...edges } }] });
  change({ package: [id] });
  assert.throws(verify, /release dependency cycle/);
  assert.throws(() => checkQaPlan(file, path.join(root, config), "win"), /release dependency cycle/);
  change({ package: ["publication"] });
  assert.throws(verify, /release dependency cycle/);
  change({ publication: ["package"] });
  assert.throws(verify, /missing release prerequisite/);
  change({ [id]: [] });
  assert.throws(verify, /missing release prerequisite/);
  change({ [id]: ["unrelated"] });
  assert.throws(verify, /unknown release prerequisite/);
  for (const stages of [[], [{ ...generated.stages[0], id: "other" }]]) {
    put({ ...generated, stages });
    const missing = new RegExp("missing required qualification stage " + id);
    assert.throws(verify, missing);
    assert.throws(() => checkQaPlan(file, path.join(root, config), "win"), missing);
  }
  put({ ...generated, stages: [...generated.stages, ...generated.stages] });
  assert.throws(verify, /duplicate qualification stage/);
  put({ ...generated, trustedPreflight: [] });
  assert.throws(verify, /plan differs/);
  put({ ...generated, source: { ...generated.source, commit: "0".repeat(40) } });
  assert.throws(verify, /plan differs/);
  put(generated);
  fs.appendFileSync(path.join(root, manifest), "\n");
  assert.throws(verify, /clean checkout/);
});
