import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { addDays, readObjects } from "../packages/release/app-check.mjs";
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

test("version-pins refuses a crate's dispatch exception left at the old version", (t) => {
  const failures = run("version-pins", t, {
    "crates/rightkit-a/Cargo.toml": '[package]\nname = "rightkit-a"\nversion = "0.6.1"\n',
    "ci/rk-pipeline.json": JSON.stringify({ dispatch: { exceptions: { "rightkit-a": { version: "0.6.0", allow: [] } } } }),
  });
  assert.equal(failures.length, 1);
  assert.match(failures[0].problem, /dispatch\.exceptions\["rightkit-a"\]\.version is "0\.6\.0" but crates\/rightkit-a\/Cargo\.toml is 0\.6\.1/);
});

test("a rule that throws is a FAIL, never a pass", (t) => {
  const { root, files } = tree(t, {});
  const { failures } = runRules({ root, files, commit: "not-a-commit", only: ["eol-policy"] });
  assert.equal(failures.length, 1);
  assert.match(failures[0].problem, /^the rule itself failed/);
});

test("mandatory-floors refuses a registryMax that left its min, and a set with no entry to check (rightkit#2111)", (t) => {
  const file = "packages/release/ownership-mandatory-set.json";
  const problems = (data) => run("mandatory-floors", t, { [file]: JSON.stringify(data) }).map((f) => f.subject);
  const owner = (name, min, registryMax) => ({ name, min, registryMax });
  assert.deepEqual(problems({ rows: [{ owners: [owner("same", "0.2.0", "0.2.0"), owner("raised", "0.3.0", "0.2.0")] }], pending: [{ name: "floor-only", min: "0.1.0" }] }), ["raised"]);
  assert.deepEqual(problems({ rows: [] }), ["registryMax"]);
});

test("every rule names its scan-gap family or the invariant it enforces", () => {
  for (const rule of RULES) assert.match(rule.gap, /^(G\d{2}|P\d+|SC-R\d+|EC-\d{2}|EN2–EN7|GC-A\d{2}|C3-\d{2}|SF-\d{2}|OW-\d{2}|CA-\d{2}|LG-\d{2})$/, rule.id);
});

// ---- regression fixtures from tonight's refusals, built from this checkout's real recipe data -----------------------------
const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const copyFromRepo = (root, rel) => {
  fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
  fs.cpSync(path.join(REPO, rel), path.join(root, rel), { recursive: true });
};

test("G01: a changed consumer recipe fails with the file and its committed hash (rightkit-automation 0.6.1, e0901f6)", (t) => {
  const { root } = tree(t, {});
  for (const rel of ["ci/consumer-recipes.json", "crates/rightkit-automation/Cargo.toml", "ci/consumers/rightkit-automation"]) copyFromRepo(root, rel);
  const mine = () => runRules({ root, files: [], only: ["consumer-recipe"] }).failures.filter((f) => f.problem.startsWith("rightkit-automation:"));
  assert.deepEqual(mine(), [], "the committed recipe passes");
  fs.appendFileSync(path.join(root, "ci/consumers/rightkit-automation/Cargo.toml"), "\n# changed\n");
  const [failure, ...rest] = mine();
  assert.equal(rest.length, 0);
  assert.match(failure.problem, /recipe differs from reviewed PK\d+ inventory/);
  assert.match(failure.problem, /Cargo\.toml: inventory [0-9a-f]{12}…, committed [0-9a-f]{64}/);
  assert.match(failure.fix, /^review the recipe change/, "the fix asks for review; preflight never writes an approved hash");
});

test("G02: an export missing from importClosures fails (@rightkit/app-update ./suite-api, d6eec41)", (t) => {
  const { root } = tree(t, {});
  for (const rel of ["ci/consumer-recipes.json", "packages/app-update/package.json"]) copyFromRepo(root, rel);
  const mine = () => runRules({ root, files: [], only: ["npm-surface"] }).failures.filter((f) => f.problem.startsWith("@rightkit/app-update:"));
  assert.deepEqual(mine(), [], "the committed entry passes");
  const file = path.join(root, "ci/consumer-recipes.json");
  const inventory = JSON.parse(fs.readFileSync(file, "utf8"));
  delete inventory.npm["@rightkit/app-update"].importClosures["./suite-api"];
  fs.writeFileSync(file, JSON.stringify(inventory));
  assert.match(mine()[0].problem, /importClosures must cover reviewed surface exactly once/);
});

// ---- P2 and P9 of docs/PIPELINE-ARCHITECTURE.md -------------------------------------------------------------------------
const NETWORK_GUARD = `data:text/javascript,${encodeURIComponent(`
import net from "node:net"; import tls from "node:tls"; import dns from "node:dns"; import http from "node:http"; import https from "node:https";
const block = (what) => function () { process.stderr.write("OFFLINE-GUARD " + what + "\\n"); throw new Error("offline guard: " + what); };
net.Socket.prototype.connect = block("net.Socket.connect"); net.connect = net.createConnection = block("net.connect");
tls.connect = block("tls.connect"); dns.lookup = block("dns.lookup"); dns.promises.lookup = block("dns.promises.lookup");
http.request = http.get = block("http.request"); https.request = https.get = block("https.request"); globalThis.fetch = block("fetch");
`)}`;
const PREFLIGHT = fileURLToPath(new URL("./preflight.mjs", import.meta.url));
const git = (cwd, ...args) => execFileSync("git", args, { cwd, encoding: "utf8" });

test("P2: preflight on this checkout needs no environment or install and never touches the network; P9: it never writes to the checkout", (t) => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preflight-home-"));
  t.after(() => fs.rmSync(home, { recursive: true, force: true }));
  const before = { status: git(REPO, "status", "--porcelain=v1", "-uall"), index: git(REPO, "diff", "--cached", "--name-only") };
  // Only PATH (to find git) and a throwaway HOME; every node child (the generated-docs check) inherits the guard.
  const r = spawnSync(process.execPath, [PREFLIGHT], { cwd: REPO, encoding: "utf8", env: { PATH: process.env.PATH, HOME: home, NODE_OPTIONS: `--import=${NETWORK_GUARD}` } });
  assert.doesNotMatch(`${r.stdout}${r.stderr}`, /OFFLINE-GUARD/, "a rule reached for the network");
  assert.ok(r.status === 0 || r.status === 1, `preflight could not run (exit ${r.status}): ${r.stderr}`);
  assert.match(r.stdout, /^preflight: /m);
  assert.deepEqual({ status: git(REPO, "status", "--porcelain=v1", "-uall"), index: git(REPO, "diff", "--cached", "--name-only") }, before, "preflight changed the checkout");
});

test("P2: --repo checks another repository's committed files, not its working tree (G04 fixture: CRLF against eol=lf)", (t) => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preflight-repo-"));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  git(repo, "init", "-q");
  for (const [k, v] of [["user.email", "t@example.test"], ["user.name", "t"], ["core.autocrlf", "false"]]) git(repo, "config", k, v);
  fs.writeFileSync(path.join(repo, "a.json"), "{}\r\n");
  git(repo, "add", "a.json");
  git(repo, "commit", "-q", "-m", "crlf");
  fs.writeFileSync(path.join(repo, ".gitattributes"), "*.json text eol=lf\n");
  git(repo, "add", ".gitattributes");
  git(repo, "commit", "-q", "-m", "attributes after the fact");
  const run = (...args) => spawnSync(process.execPath, [PREFLIGHT, "--repo", repo, "--only", "eol-policy", ...args], { encoding: "utf8" });
  const red = run();
  assert.equal(red.status, 1, red.stdout + red.stderr);
  assert.match(red.stdout, /FAIL eol-policy \(G04\): 1 file\(s\) committed with CRLF.*: a\.json/);
  fs.writeFileSync(path.join(repo, "a.json"), "{}\n");
  assert.equal(run().status, 1, "an uncommitted fix is not what is pushed");
  assert.equal(run("--worktree").status, 0, "the working tree a compile would see is clean");
  git(repo, "add", "--renormalize", "a.json");
  git(repo, "commit", "-q", "-m", "renormalize");
  const green = run();
  assert.equal(green.status, 0, green.stdout + green.stderr);
});

// ---- P11 of docs/PIPELINE-ARCHITECTURE.md: one client name (the rule moved to packages/release/app-check.mjs and is tested there) ----
const OLD = ["right", "kit"].join("");

test("G01: a unit about to publish is checked even when its inventory entry and recipe are deleted", (t) => {
  const { root } = tree(t, {
    "packages/release/rightkit-versions.json": JSON.stringify({ registry: { cargo: { "rightkit-gone": "0.1.0" }, npm: { "@rightkit/gone": "0.1.0" } } }),
    "crates/rightkit-gone/Cargo.toml": `[package]\nname = "rightkit-gone"\nversion = "0.2.0"\n`,
    "packages/gone/package.json": JSON.stringify({ name: "@rightkit/gone", version: "0.2.0" }),
    "ci/consumer-recipes.json": JSON.stringify({ schema: 1, cargo: {}, npm: {} }),
    // Listed as uncovered: that excuses a unit with nothing to publish, never one about to publish.
    "ci/recipe-coverage.json": JSON.stringify({ schema: 1, uncovered: { cargo: { "rightkit-gone": "no recipe yet" }, npm: { "@rightkit/gone": "no recipe yet" } } }),
  });
  const problems = runRules({ root, files: [], only: ["consumer-recipe", "npm-recipe"] }).failures.map((f) => f.problem);
  assert.ok(problems.some((p) => p.startsWith("rightkit-gone:")), problems.join("\n"));
  assert.ok(problems.some((p) => p.startsWith("@rightkit/gone:") && /missing reviewed PK example/.test(p)), problems.join("\n"));
  // At its published version the unit has nothing to publish, so no recipe is required yet.
  fs.writeFileSync(path.join(root, "packages/release/rightkit-versions.json"), JSON.stringify({ registry: { cargo: { "rightkit-gone": "0.2.0" }, npm: { "@rightkit/gone": "0.2.0" } } }));
  assert.deepEqual(runRules({ root, files: [], only: ["consumer-recipe", "npm-recipe"] }).failures, []);
});

test("G01: recipe coverage is explicit: a publishable unit has a recipe or is listed, and the list holds only those", (t) => {
  const { root } = tree(t, {
    "packages/release/rightkit-versions.json": JSON.stringify({ registry: { cargo: { "rightkit-new": "0.1.0", "rightkit-old": "0.1.0" }, npm: { "@rightkit/new": "0.1.0" } } }),
    "crates/rightkit-new/Cargo.toml": `[package]\nname = "rightkit-new"\nversion = "0.1.0"\n`,
    "crates/rightkit-old/Cargo.toml": `[package]\nname = "rightkit-old"\nversion = "0.1.0"\n`,
    "crates/rightkit-internal/Cargo.toml": `[package]\nname = "rightkit-internal"\nversion = "0.1.0"\npublish = false\n`,
    "packages/new/package.json": JSON.stringify({ name: "@rightkit/new", version: "0.1.0" }),
    "packages/private/package.json": JSON.stringify({ name: "@rightkit/private", version: "0.1.0", private: true }),
    "ci/consumer-recipes.json": JSON.stringify({ schema: 1, cargo: {}, npm: {} }),
    "ci/recipe-coverage.json": JSON.stringify({ schema: 1, uncovered: { cargo: { "rightkit-old": "why", "rightkit-renamed": "why" }, npm: {} } }),
  });
  const problems = runRules({ root, files: [], only: ["consumer-recipe", "npm-recipe"] }).failures.map((f) => f.problem.split(": ").slice(0, 2).join(": "));
  assert.deepEqual(problems.sort(), [
    "@rightkit/new: publishable but has no reviewed consumer recipe (ci/consumer-recipes.json npm) and is not listed in ci/recipe-coverage.json uncovered.npm",
    "rightkit-new: publishable but has no reviewed consumer recipe (ci/consumer-recipes.json cargo) and is not listed in ci/recipe-coverage.json uncovered.cargo",
    "rightkit-renamed: listed in ci/recipe-coverage.json uncovered.cargo but no publishable crate has that name",
  ].sort());
});

test("G01: this tree's recipe coverage list names exactly its publishable units without a recipe", () => {
  const coverage = JSON.parse(fs.readFileSync(new URL("../ci/recipe-coverage.json", import.meta.url), "utf8"));
  const inventory = JSON.parse(fs.readFileSync(new URL("../ci/consumer-recipes.json", import.meta.url), "utf8"));
  for (const unit of Object.keys(coverage.uncovered.cargo)) assert.ok(!inventory.cargo[unit], `${unit} has a recipe; take it off the list`);
  for (const unit of Object.keys(coverage.uncovered.npm)) assert.ok(!inventory.npm[unit], `${unit} has a recipe; take it off the list`);
  assert.deepEqual(runRules({ root: fileURLToPath(new URL("..", import.meta.url)), files: [], only: ["consumer-recipe", "npm-recipe"] }).failures.filter((f) => /recipe-coverage/.test(f.problem)), []);
});

test("P11: retireAliasText rewrites to rustright and is idempotent", async () => {
  const { retireAliasText } = await import("./preflight.mjs");
  const text = `${OLD} cargo test && ${OLD} status x\n["${OLD}", "cargo", "build"]\n`;
  const once = retireAliasText(text);
  assert.equal(once.count, 3);
  assert.equal(once.text, `rustright cargo test && rustright status x\n["rustright", "cargo", "build"]\n`);
  assert.equal(retireAliasText(once.text).count, 0);
});

test("G01 recipe rules do not apply to an app: no recipe inventory or version feed means nothing to check", (t) => {
  const { root } = tree(t, { "crates/app-core/Cargo.toml": '[package]\nname = "app-core"\nversion = "0.1.0"\n', "packages/ui/package.json": JSON.stringify({ name: "@app/ui", version: "1.0.0" }) });
  assert.deepEqual(runRules({ root, files: [], only: ["consumer-recipe", "npm-recipe"] }).failures, []);
});

// ---- G25 and G26: what only a Windows or a macOS runner showed ---------------------------------------------------------------------
// Both police RightKit's own tree: they switch on scripts/preflight.mjs being committed, so an app checked from here stays quiet.
const RIGHTKIT = { "scripts/preflight.mjs": "// the file that makes this tree RightKit's\n" };
// The Right Suite API projections as .gitattributes pinned them when rightkit#1175 added the Swift one: four of five.
const SUITE_PINS = ["/contracts/right-suite-api.v1.json", "/crates/rightkit-license/src/suite_api_generated.rs", "/packages/app-update/src/suite-api.generated.ts", "/packages/release/suite-api.generated.mjs"].map((f) => `${f} text eol=lf\n`).join("");
const SWIFT_PROJECTION = "swift/RightKitSwift/Sources/RightKitLicense/RightSuiteAPI.generated.swift";

test("G25: a text file whose line ending is left to the host is refused (the Swift Right Suite API projection of rightkit#1175); one default pin removes the class", (t) => {
  const suite = { ...RIGHTKIT, "contracts/right-suite-api.v1.json": "{}\n", "crates/rightkit-license/src/suite_api_generated.rs": "pub const A: u32 = 1;\n", "packages/app-update/src/suite-api.generated.ts": "export const A = 1;\n", "packages/release/suite-api.generated.mjs": "export const A = 1;\n", [SWIFT_PROJECTION]: "// generated\npublic enum RightSuiteAPI {}\n" };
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

const OUTDATED_TEST = "packages/release/outdated-command.test.mjs";
// packages/release/outdated-command.test.mjs at 8e14bf6d (before #1187), its first test verbatim but for how `app` is bound. Every fixture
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
  assert.equal(red[0].identity, `tmpdir-realpath|${OUTDATED_TEST}|app`);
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

// ---- the thin caller: app-check.mjs's rules and ratchet, behind this file's command line and RightKit's own baseline ---------------
// The rule, export and baseline tests are packages/release/app-check.test.mjs. These run them through scripts/preflight.mjs.
const appRepo = (t, files) => {
  const parent = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preflight-app-"));
  t.after(() => fs.rmSync(parent, { recursive: true, force: true }));
  const repo = path.join(parent, "AppRepo"); // the baseline key is the lowercased basename: "apprepo"
  fs.mkdirSync(repo);
  git(repo, "init", "-q");
  for (const [k, v] of [["user.email", "t@example.test"], ["user.name", "t"], ["core.autocrlf", "false"]]) git(repo, "config", k, v);
  for (const [file, text] of Object.entries(files)) { fs.mkdirSync(path.dirname(path.join(repo, file)), { recursive: true }); fs.writeFileSync(path.join(repo, file), text); }
  git(repo, "commit", "-q", "--allow-empty", "-m", "start (#1)");
  fs.mkdirSync(path.join(repo, "docs"), { recursive: true });
  fs.writeFileSync(path.join(repo, "docs/CONTRACT.md"), "# Contract\n\n## App\n");
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", "app (#1)\n\nContract: docs/CONTRACT.md#App");
  return { repo, parent };
};
const preflight = async (argv, io = {}) => { const lines = []; const errs = []; const code = await main(argv, { out: (l) => lines.push(l), err: (l) => errs.push(l), ...io }); return { code, lines, text: lines.join("\n"), errs }; };
const writeBaseline = (parent, known) => { const file = path.join(parent, "baseline.json"); fs.writeFileSync(file, JSON.stringify({ schema: 1, about: "t", known })); return file; };
const KNOWN_ID = "qa-platform|tests/q.rs|platform:macos";

test("ratchet: a listed finding is KNOWN and passes; an unlisted one fails; a listed identity that is gone is STALE and fails", async (t) => {
  const { repo, parent } = appRepo(t, { "tests/q.rs": 'let r = ["platform:macos"];\n', "tests/r.rs": 'let r = ["platform:osx"];\n' });
  const args = (known, ...more) => ["--repo", repo, "--worktree", "--only", "qa-platform", "--baseline", writeBaseline(parent, known), ...more];
  const fresh = await preflight(args({}));
  assert.equal(fresh.code, 1);
  assert.match(fresh.text, /^FAIL qa-platform \(G13\): tests\/q\.rs:1 /m);
  const partial = await preflight(args({ apprepo: [KNOWN_ID] }));
  assert.equal(partial.code, 1);
  assert.match(partial.text, /^KNOWN qa-platform: tests\/q\.rs:1 /m);
  assert.match(partial.text, /^FAIL qa-platform \(G13\): tests\/r\.rs:1 /m);
  const known = await preflight(args({ apprepo: [KNOWN_ID, "qa-platform|tests/r.rs|platform:osx"] }));
  assert.equal(known.code, 0, known.text);
  assert.match(known.text, /^preflight: \w+ passed 1 rules .*\(2 known finding\(s\) in ci\/app-check-baseline\.json/m, "the summary carries preflight's label and the central file's name");
  const stale = await preflight(args({ apprepo: [KNOWN_ID, "qa-platform|tests/r.rs|platform:osx", "qa-platform|tests/gone.rs|platform:macos"] }));
  assert.equal(stale.code, 1);
  assert.match(stale.text, /^STALE baseline entry qa-platform\|tests\/gone\.rs\|platform:macos: .*remove it from ci\/app-check-baseline\.json known\["apprepo"\]/m);
});

test("preflight checks an app with its own .rightkit/app-check-baseline.json the way rightkit-gate check does, and RightKit's rules stay quiet on an app", async (t) => {
  const { repo } = appRepo(t, {
    "tests/q.rs": 'let r = ["platform:macos"];\n',
    // An app entry carries its added date and a sunset at most 90 days after it (packages/release/app-check.mjs); `now` is injected below.
    ".rightkit/app-check-baseline.json": JSON.stringify({ schema: 1, known: [{ id: KNOWN_ID, issue: "app#1", added: "2026-10-24", sunset: addDays("2026-10-24", 60) }] }),
    "crates/app-core/Cargo.toml": '[package]\nname = "app-core"\nversion = "0.1.0"\n',
  });
  const result = await preflight(["--repo", repo, "--commit", "HEAD"], { now: new Date(`${addDays("2026-10-24", 7)}T12:00:00Z`) });
  assert.equal(result.code, 0, result.text);
  assert.match(result.text, /^KNOWN qa-platform: tests\/q\.rs:1 /m);
  assert.ok(Number(/passed (\d+) rules/.exec(result.text)?.[1]) > 40, `an app meets the shared rule table, not a few rules: ${result.text}`);
  assert.match(result.text, /passed \d+ rules .*\(1 known finding\(s\) in \.rightkit\/app-check-baseline\.json/);
});

// ---- the shell contract (packages/release/shell-contract.mjs) runs here and is ratcheted like G13-G21 -----------------------
const SHELL_RULES = ["shell-window-hidden", "shell-plugin-order", "shell-handler", "shell-csp", "shell-grants", "qa-window-label", "devtools-declaration", "shell-lifecycle-external", "legal-receipt-native"];
const SHELL_APP = { "src-tauri/tauri.conf.json": JSON.stringify({ app: { windows: [{ label: "main", title: "App" }], security: { csp: "default-src 'self'; frame-ancestors 'none'; connect-src 'self'" } } }) };
const SHELL_ID = "shell-window-hidden|src-tauri/tauri.conf.json|base:main";

test("shell contract: --list shows the shell rules together, in order, with their SC-R gap ids", async () => {
  const listed = await preflight(["--list"]);
  assert.equal(listed.code, 0);
  const all = [...SHELL_RULES, "autostart-owner", "tauri-contract"];
  const block = (first, count) => { const at = listed.lines.findIndex((l) => l.startsWith(`${first} (`)); return listed.lines.slice(at, at + count); };
  assert.deepEqual(block(all[0], all.length), all.map((id, i) => `${id} (SC-R${i + 1}) compile`), "a static rule is compile tier (REQUIRES_ARTIFACT is empty)");
  assert.equal(listed.lines.filter((l) => l.includes("(SC-R")).length, all.length);
  assert.deepEqual(block("legion-schema-projection", 4), ["legion-schema-projection (LG-02) compile", "legion-legacy-tokens (LG-03) compile", "legion-retirement-ledger (LG-04) compile", "legion-authority-body (LG-05) compile"]);
});

test("shell contract: a finding FAILs, is KNOWN when its identity is in the baseline, and is STALE once the app is fixed", async (t) => {
  const { repo, parent } = appRepo(t, SHELL_APP);
  const args = (known, ...more) => ["--repo", repo, "--worktree", "--only", SHELL_RULES.join(","), "--baseline", writeBaseline(parent, known), ...more];
  const fresh = await preflight(args({}));
  assert.equal(fresh.code, 1, fresh.text);
  assert.match(fresh.text, /^FAIL shell-window-hidden \(SC-R1\): src-tauri\/tauri\.conf\.json:\d+ window "main" is created at startup on base without "visible": false/m);
  assert.match(fresh.text, /^     fix: set "visible": false on window "main" in src-tauri\/tauri\.conf\.json/m);
  const known = await preflight(args({ apprepo: [SHELL_ID] }));
  assert.equal(known.code, 0, known.text);
  assert.match(known.text, /^KNOWN shell-window-hidden: src-tauri\/tauri\.conf\.json:\d+ window "main"/m);
  assert.match(known.text, /\(1 known finding\(s\)/);
  assert.equal((await preflight(args({ otherapp: [SHELL_ID] }))).code, 1, "another repository's entry does not excuse it");
  assert.equal((await preflight(["--repo", repo, "--worktree", "--only", "qa-platform", "--baseline", writeBaseline(parent, { apprepo: [SHELL_ID] })])).code, 0, "a run that skipped the rule cannot judge its entries stale");
  const fixed = { ...SHELL_APP, "src-tauri/tauri.conf.json": SHELL_APP["src-tauri/tauri.conf.json"].replace('"title":"App"', '"title":"App","visible":false') };
  fs.writeFileSync(path.join(repo, "src-tauri/tauri.conf.json"), fixed["src-tauri/tauri.conf.json"]);
  const stale = await preflight(args({ apprepo: [SHELL_ID] }));
  assert.equal(stale.code, 1, stale.text);
  assert.match(stale.text, /^STALE baseline entry shell-window-hidden\|src-tauri\/tauri\.conf\.json\|base:main: no longer found in apprepo/m);
  assert.equal((await preflight(args({}))).code, 0, "fixed, and nothing listed: green");
  const printed = await preflight(["--repo", repo, "--worktree", "--only", SHELL_RULES.join(","), "--print-baseline"]);
  assert.deepEqual(JSON.parse(printed.text), []);
});

test("shell contract: --print-baseline prints the identities of the shell findings for a person to paste", async (t) => {
  const { repo } = appRepo(t, { ...SHELL_APP, "src-tauri/tauri.macos.conf.json": JSON.stringify({ app: { windows: [{ label: "main" }] } }) });
  const printed = await preflight(["--repo", repo, "--worktree", "--only", SHELL_RULES.join(","), "--print-baseline"]);
  assert.deepEqual(JSON.parse(printed.text), [SHELL_ID, "shell-window-hidden|src-tauri/tauri.macos.conf.json|macos:main"]);
});

test("preflight keeps its rule order: the app rules sit where they always did among RightKit's own", () => {
  assert.deepEqual(RULES.map((r) => `${r.id} (${r.gap})`), [
    "eol-policy (G04)", "eol-pinned (G25)", "consumer-recipe (G01)", "npm-recipe (G01)", "npm-surface (G02)", "npm-surface-self-check (G02)", "version-pins (G03)", "feed-legacy (G27)", "published-manifest-frozen (G29)", "published-contents-frozen (G34)", "consumer-locks (G08)", "file-url (G12)", "generated-docs (G10)", "shared-behavior-presentation (G40)", "tmpdir-realpath (G26)", "gate-table-twice (G41)", "release-switch-reads (G32)", "build-script-scope (G35)", "class-a-coverage (G36)", "publish-route-contract (G37)", "consumer-copies (G38)", "breaking-version (G39)", "mandatory-floors (P9)", "retired-alias (P11)", "journey-enforcement (EN2–EN7)", "lint-waiver-added (G30)", "sidecar-config (G33)", "cargo-profile-extra (GC-A15)", "qa-stash-ignored (G29)",
    "qa-platform (G13)", "test-harness (G14)", "scenario-skip (G15)", "release-config (G16)", "skip-checks (G17)", "qa-dev-server (G18)", "ffmpeg-release-escape (G19)", "switches-inventory (G20)", "source-switch-inventory (G31)", "speech-link (G21)", "e2e-under-cargo-test (G22)", "scratch-checkout (G23)", "trust-policy-exclude (G24)", "commit-citations (G28)", "suite-key-literal (C3-04)", "suite-updater-key (C3-14)", "engine-record-store (C3-05)", "version-already-sealed (EC-01)", "sign-receipt-in-snapshot (EC-02)", "qa-runner-pin-mismatch (EC-03)", "lint-table-not-adopted (EC-04)", "rightkit-pin-behind-feed (EC-05)", "preseal-script-missing (EC-06)",
    "shell-window-hidden (SC-R1)", "shell-plugin-order (SC-R2)", "shell-handler (SC-R3)", "shell-csp (SC-R4)", "shell-grants (SC-R5)", "qa-window-label (SC-R6)", "devtools-declaration (SC-R7)", "shell-lifecycle-external (SC-R8)", "legal-receipt-native (SC-R9)", "autostart-owner (SC-R10)", "tauri-contract (SC-R11)",
    "release-config-identity (CA-01)", "pnpm-node-floor (CA-05)", "rust-dependency-msrv (CA-05)", "release-age (CA-06)", "notice-lock-digest (CA-14)", "doc-comment-bare-cr (CA-15)",
    "checkout-step-input (CA-07)", "source-relation (CA-09)", "checkout-longpaths (CA-11)",
    "workflow-action-pair (CA-04)", "referenced-input (CA-07)", "caddy-global-options (CA-08)",
    "legion-schema-projection (LG-02)", "legion-legacy-tokens (LG-03)", "legion-retirement-ledger (LG-04)", "legion-authority-body (LG-05)",
    "retired-token (CA-13)", "route-deny-policy (CA-13)", "layer-reach (CA-13)", "spec-route-parity (CA-13)",
    "source-closure (SF-01)", "mandatory-foundation (OW-05)", "ownership-exceptions (OW-06)",
  ]);
});

test("ratchet: this checkout's baseline keys one entry per repository with known debt", () => {
  const baseline = JSON.parse(fs.readFileSync(new URL("../ci/app-check-baseline.json", import.meta.url), "utf8"));
  assert.equal(baseline.schema, 1);
  assert.deepEqual(Object.keys(baseline.known).sort(), ["mailright", "rightkit"], "one entry per repository with known debt and no baseline of its own; apps with none, or with their own .rightkit/app-check-baseline.json, are absent");
});

test("scripts/retire-rightkit-alias.mjs still finds what it takes from preflight: the exempt list, the generated-file test and the rewrite", async () => {
  const preflightModule = await import("./preflight.mjs");
  assert.equal(typeof preflightModule.retireAliasText, "function");
  assert.equal(typeof preflightModule.isGeneratedFile, "function");
  assert.ok(preflightModule.RETIRED_ALIAS_EXEMPT.test("scripts/preflight.mjs") && preflightModule.RETIRED_ALIAS_EXEMPT.test("packages/release/app-check.mjs") && preflightModule.RETIRED_ALIAS_EXEMPT.test("packages/release/app-check.test.mjs"));
  assert.equal(preflightModule.RETIRED_ALIAS_EXEMPT.test("packages/release/cli/right-release.mjs"), false);
  const dry = spawnSync(process.execPath, [fileURLToPath(new URL("./retire-rightkit-alias.mjs", import.meta.url)), "--dry-run", "--repo", fileURLToPath(new URL("../desktop-app-template", import.meta.url))], { encoding: "utf8" });
  assert.equal(dry.status, 0, dry.stderr);
  assert.match(dry.stdout, /invocation\(s\) in \d+ file\(s\) would move to rustright/);
});

// git quotes a non-ASCII path unless the listing is NUL-split; a quoted path matched no crate folder and was never judged.
test("published-contents-frozen judges a changed file whose path git would quote", (t) => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preflight-frozen-"));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const save = (file, text) => { fs.mkdirSync(path.dirname(path.join(repo, file)), { recursive: true }); fs.writeFileSync(path.join(repo, file), text); };
  const commit = (message) => { git(repo, "add", "-A"); git(repo, "-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", message); };
  git(repo, "init", "-q", "-b", "main");
  save("Cargo.toml", '[workspace]\nmembers = ["crates/*"]\n');
  save("packages/release/rightkit-versions.json", '{"registry":{"cargo":{"rightkit-a":"0.1.0"}}}\n');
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

// The batched readers must answer what one git process per name answered: a lost object or path is a finding lost.
test("batched git reads: names with spaces, non-ASCII, a folder, a missing or outside path, and each commit's own message and files", (t) => {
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
  const commit = (message, file, text) => {
    if (file) { fs.writeFileSync(path.join(repo, file), text); git(repo, "add", "-A"); }
    git(repo, ...as, "commit", "-q", "--allow-empty", "--allow-empty-message", "-m", message);
    return git(repo, "rev-parse", "HEAD").trim();
  };
  const specs = ["HEAD:docs/é c.md", "HEAD:docs", "HEAD:docs/none.md", "HEAD:../none.md", "HEAD:./docs/C.md"];
  const read = readObjects(repo, specs, { batchBytes: 1 });
  assert.deepEqual(specs.map((spec) => read.get(spec)?.type), ["blob", "tree", undefined, undefined, "blob"]);
  assert.equal(read.get("HEAD:docs/é c.md").bytes.toString("utf8"), "# C\n\n## One\n");
  const unnamed = commit("", "a b é.mjs", "1\n");
  const empty = commit("changes nothing");
  const absent = commit("x (#1)\n\nContract: docs/none.md#One", "b.mjs", "1\n");
  const outside = commit("y (#1)\n\nContract: ../none.md#One", "b.mjs", "2\n");
  commit("good (#1)\n\nContract: docs/C.md#One", "b.mjs", "3\n");
  const saved = process.env.RK_PUSH_BEFORE;
  t.after(() => { if (saved === undefined) delete process.env.RK_PUSH_BEFORE; else process.env.RK_PUSH_BEFORE = saved; });
  delete process.env.RK_PUSH_BEFORE;
  const found = RULES.find((rule) => rule.id === "commit-citations").run({ repo, commit: "HEAD" }).map((f) => f.problem);
  const at = (sha, subject) => `commit ${sha.slice(0, 12)} (${subject}) `;
  assert.deepEqual(found, [
    `${at(unnamed, "")}cites no issue`,
    `${at(unnamed, "")}changes code or behaviour but has no \`Contract: <file>#<section>\` line`,
    `${at(empty, "changes nothing")}cites no issue`,
    `${at(absent, "x (#1)")}cites the contract file docs/none.md, which that commit does not hold`,
    `${at(outside, "y (#1)")}cites the contract file ../none.md, which that commit does not hold`,
  ]);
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
  save("packages/release/rightkit-versions.json", JSON.stringify({ registry: { cargo: Object.fromEntries(Array.from({ length: count }, (_, i) => [pkg(i), version])) } }));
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

test("every shared-behavior file exists, so none drops out of the check unseen", () => {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  assert.deepEqual([...SHARED_BEHAVIOR].filter((file) => !fs.existsSync(path.join(root, file))), []);
});
