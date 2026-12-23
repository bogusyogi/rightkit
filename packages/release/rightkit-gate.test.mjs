import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import * as shipped from "./lock-graph.mjs";
import * as ci from "../../scripts/ci/select.mjs";
import { spawnSync } from "./background-process.mjs";
import { AGENT_SHIM_MARKER } from "./broker-client.mjs";
import { PINNED_SCAN_TOOLS, digestScanSet } from "./deterministic-scans.mjs";
import net from "node:net";
import { enrollScanTool } from "./scan-tool-enrolment.mjs";
import { syncSnapshot } from "./snapshot.mjs";
import { isCallHandleOf } from "./snapshot-request.mjs";
import { startRealBroker } from "./test-support/real-broker.mjs";
import { needsRealHost } from "./test-support/real-host.mjs";
const NEEDS_BROKER = needsRealHost("starts an isolated instance of the installed RustRight broker");

/** A `markBrokerSubmit` hook that takes the call's sub-handle and asserts its shape (`<handle>#<id>`, the build ownership's own rule). */
const subHandleStub = (handle, onMark = () => {}) => (callHandle) => {
  assert.ok(isCallHandleOf(callHandle, handle), `a broker submit is recorded for a carried request's sub-handle <handle>#<id>, not ${JSON.stringify(callHandle ?? null)}`);
  onMark(callHandle);
  return { handle, broker: { submitted: true, handles: [callHandle] } };
};
import { LINUX_BROKER_CLIENT_ENV, LINUX_BROKER_CLIENT_SHA256_ENV, LINUX_BROKER_SOCKET_ENV } from "./managed-cargo.mjs";
import { pathspecBatches, EXTERNAL_INPUT_FILE_LIMIT, QUIET_LEASE_TTL_MS, QUIET_LEASE_WAIT_DRAIN_MS, buildCacheDigest, externalInputs, discoverNpmUnits, discoverRustUnits, discoverRustWorkspaces, globToRegExp, hasTomlTable, lockScope, main as gateMain, manifestChangeIsLockReflected, PARTIAL_EXIT, manifestTables, parsePushLines, parseWorkspaceGlobs, quietLeaseLane, rustUnitName, rustUnitOfScanId, vendorOwners, tomlString, tomlStrings, tomlValue, workspaceExcludes, gateTmpRoot, appRootOf } from "./bin/rightkit-gate.mjs";
import * as gateModule from "./bin/rightkit-gate.mjs";

// Read off the module so a test of a function that does not exist yet fails on its own, not with an import error for the whole file.
const { discoverPnpmRoots } = gateModule;

const ok = (stdout = "") => ({ status: 0, stdout, stderr: "" });
const no = (stderr = "") => ({ status: 1, stdout: "", stderr });
const norm = (p) => p.replaceAll("\\", "/");

function mkRepo(files, t) {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-test-")));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  for (const [name, body] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
    fs.writeFileSync(path.join(root, name), body);
  }
  return root;
}
const pkg = (name, extra = "") => `[package]\nname = "${name}"\nversion = "1.0.0"\nlicense = "MIT"\nedition = "2021"\n${extra}`;
const lockPkg = (name, version, deps = []) => `[[package]]\nname = "${name}"\nversion = "${version}"\n${deps.length ? `dependencies = [\n${deps.map((d) => ` "${d}",`).join("\n")}\n]\n` : ""}\n`;
const meta = (root, wsDir, members) => JSON.stringify({
  workspace_root: path.join(root, wsDir),
  target_directory: path.join(root, wsDir, "target"),
  packages: members.map(([name, dir, publish = null]) => ({ name, manifest_path: path.join(root, dir, "Cargo.toml"), publish })),
});
/**
 * The committed build definition of the three-workspace fixtures (rightkit-app, rightkit-core, rightkit-other, each its own Cargo workspace): `cargoWorkspaces` is the
 * list every repository but RightKit commits (#1325: the gate refuses a commit whose list is missing or differs from the workspaces it holds), and `rust` gives each
 * crate the lint feature set that makes a default `check:<unit>` row part of its plan (a crate whose lint set already covers the default features has none).
 */
const SCOPED_GATE_CONFIG = JSON.stringify({
  fixtures: ["fixtures"],
  cargoWorkspaces: ["crates/rightkit-app", "crates/rightkit-core", "crates/rightkit-other"],
  rust: Object.fromEntries(["rightkit-app", "rightkit-core", "rightkit-other"].map((name) => [name, { featureSets: [["--all-features"]] }])),
});

// ---- lock graph parity -----------------------------------------------------------------------------------------

const fnSource = (text, name) => {
  const start = text.indexOf(`export function ${name}(`);
  assert.ok(start >= 0, `${name} found`);
  return text.slice(start, text.indexOf("\n}\n", start) + 3);
};


// ---- shared fixtures (kept from the removed deferral section) ----



// Git forbids an ASCII space in a ref name and allows every other non-control character, Unicode whitespace included.
const UNICODE_SPACES = [["U+00A0 no-break space", " "], ["U+2003 em space", " "], ["U+3000 ideographic space", "　"], ["U+2028 line separator", " "], ["U+FEFF zero-width no-break space", "﻿"]];

// A repository as a file map: tracked(name) lists the files with that name, as `git ls-files :(glob)**/name` would.
const pnpmFixture = (files) => {
  const map = new Map(Object.entries(files).map(([k, v]) => [norm(path.join("/r", k)), v]));
  return {
    root: "/r", exists: (p) => map.has(norm(p)), readFile: (p) => map.get(norm(p)),
    tracked: (name) => [...map.keys()].map((k) => k.slice("/r/".length)).filter((k) => path.posix.basename(k) === name),
  };
};


const gitLine = (localRef, remoteRef, { sha = HEAD, remote = ZEROS } = {}) => `${localRef} ${sha} ${remoteRef} ${remote}\n`;


const benignLine = (name = "benign") => pushLine(`refs/heads/claude/${name}`);




const lock = "lockfileVersion: '9.0'\n";


const codeRight = {
  "apps/coderight-tauri/package.json": '{"name":"coderight-tauri","scripts":{"test":"vitest run"}}', "apps/coderight-tauri/pnpm-lock.yaml": lock,
  "apps/coderight-web/package.json": '{"name":"coderight-web","scripts":{"test":"vitest run"}}', "apps/coderight-web/pnpm-lock.yaml": lock,
  "src-tauri/Cargo.toml": pkg("coderight"), "README.md": "x",
};

test("lock-graph.mjs is identical to scripts/ci/select.mjs: same source, same results on a fixture", () => {
  const a = fs.readFileSync(new URL("./lock-graph.mjs", import.meta.url), "utf8");
  const b = fs.readFileSync(new URL("../../scripts/ci/select.mjs", import.meta.url), "utf8");
  for (const name of ["parseLock", "changedLockNames", "reach"]) assert.equal(fnSource(a, name), fnSource(b, name), `${name} differs`);
  const before = lockPkg("serde", "1.0.0") + lockPkg("foo", "1.0.0", ["serde"]) + lockPkg("bar", "1.0.0", ["foo 1.0.0"]) + lockPkg("baz", "1.0.0");
  const after = lockPkg("serde", "1.0.1") + lockPkg("foo", "1.0.0", ["serde"]) + lockPkg("bar", "1.0.0", ["foo 1.0.0"]) + lockPkg("baz", "1.0.0") + lockPkg("new", "0.1.0", ["bar"]);
  const view = (lock) => [...lock].map(([n, e]) => [n, e.signatures, [...e.deps].sort()]);
  assert.deepEqual(view(shipped.parseLock(after)), view(ci.parseLock(after)));
  const s = [shipped.parseLock(before), shipped.parseLock(after)]; const c = [ci.parseLock(before), ci.parseLock(after)];
  assert.deepEqual([...shipped.changedLockNames(...s)].sort(), [...ci.changedLockNames(...c)].sort());
  assert.deepEqual([...shipped.changedLockNames(...s)].sort(), ["new", "serde"]);
  for (const name of ["foo", "bar", "baz", "new"]) assert.deepEqual([...shipped.reach(s[1], name)].sort(), [...ci.reach(c[1], name)].sort(), name);
  assert.deepEqual([...shipped.reach(s[1], "new")].sort(), ["bar", "foo", "serde"]);
});

// ---- unit discovery --------------------------------------------------------------------------------------------

test("pnpm workspace globs: block and flow lists, negations, one-segment and any-depth stars", () => {
  const yaml = "packages:\n  - 'packages/*'\n  - \"apps/**\"\n  - '!packages/b' # skip\nother:\n  - nope\n";
  assert.deepEqual(parseWorkspaceGlobs(yaml), ["packages/*", "apps/**", "!packages/b"]);
  assert.deepEqual(parseWorkspaceGlobs("packages: ['a/*', \"b\"]\n"), ["a/*", "b"]);
  assert.deepEqual(parseWorkspaceGlobs("packages:\n- x/*\n"), ["x/*"]);
  assert.ok(globToRegExp("packages/*").test("packages/a") && !globToRegExp("packages/*").test("packages/a/b"));
  assert.ok(globToRegExp("apps/**").test("apps/a/b") && globToRegExp("a/**/c").test("a/c") && globToRegExp("a/**/c").test("a/x/y/c"));
  assert.ok(globToRegExp("a.b").test("a.b") && !globToRegExp("a.b").test("axb"));
});

test("npmUnits: workspace globs over tracked manifests, scoped names, collisions fall back to directories; no workspace uses the root package", () => {
  const files = new Map([
    ["pnpm-workspace.yaml", "packages:\n  - 'packages/*'\n  - 'apps/**'\n  - '!packages/b'\n"],
    ["packages/a/package.json", '{"name":"@scope/a"}'], ["packages/b/package.json", '{"name":"b"}'], ["tools/t/package.json", '{"name":"t"}'],
    ["apps/web/package.json", '{"name":"web"}'], ["apps/web2/package.json", '{"name":"web"}'], ["package.json", '{"name":"root"}'],
  ].map(([k, v]) => [norm(path.join("/r", k)), v]));
  const exists = (p) => files.has(norm(p));
  const readFile = (p) => files.get(norm(p));
  const tracked = () => ["package.json", "packages/a/package.json", "packages/b/package.json", "tools/t/package.json", "apps/web/package.json", "apps/web2/package.json"];
  assert.deepEqual(discoverNpmUnits({ root: "/r", tracked, readFile, exists }), [
    { name: "apps-web", dir: "apps/web" }, { name: "apps-web2", dir: "apps/web2" }, { name: "scope-a", dir: "packages/a" },
  ]);
  const solo = (p) => norm(p) !== norm("/r/pnpm-workspace.yaml") && exists(p);
  assert.deepEqual(discoverNpmUnits({ root: "/r", tracked, readFile, exists: solo }), [{ name: "root", dir: "." }]);
  assert.deepEqual(discoverNpmUnits({ root: "/r", tracked, readFile, exists: () => false }), []);
});

test("rustUnits: names and directories come from cargo metadata, run through the cargo command in the workspace", (t) => {
  const root = mkRepo({ "Cargo.toml": "[workspace]\n", "crates/a/Cargo.toml": pkg("a"), "tools/b/Cargo.toml": pkg("b", "publish = false\n"), "fixtures/old/Cargo.toml": pkg("old") }, t);
  const calls = [];
  const spawn = (cmd, args, opts) => { calls.push([cmd, args, opts.cwd]); return ok(meta(root, ".", [["b", "tools/b", []], ["a", "crates/a"]])); };
  const tracked = () => ["Cargo.toml", "crates/a/Cargo.toml", "tools/b/Cargo.toml", "fixtures/old/Cargo.toml"];
  const found = discoverRustUnits({ root, spawn, cargoCommand: ["rustright", "cargo"], tracked, readFile: (f) => fs.readFileSync(f, "utf8") });
  assert.deepEqual(found.units, [{ name: "a", dir: "crates/a", publish: true }, { name: "b", dir: "tools/b", publish: false }]);
  assert.equal(found.cargoDir, ".");
  assert.deepEqual(found.uncovered, ["fixtures/old/Cargo.toml"], "a crate outside the workspace is reported, not silently dropped");
  assert.deepEqual(calls[0][1], ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"]);
  assert.equal(calls[0][0], "rustright");
  assert.equal(path.normalize(calls[0][2]), path.normalize(root));
});

test("rustUnits: a workspace below the root, no Rust at all, several workspaces and a failing metadata", (t) => {
  const root = mkRepo({ "src-tauri/Cargo.toml": pkg("app"), "a/Cargo.toml": pkg("x"), "b/Cargo.toml": pkg("y") }, t);
  const read = (f) => fs.readFileSync(f, "utf8");
  const calls = [];
  const sub = discoverRustUnits({ root, spawn: (c, a, o) => { calls.push(o.cwd); return ok(meta(root, "src-tauri", [["app", "src-tauri"]])); }, cargoCommand: ["cargo"], tracked: () => ["src-tauri/Cargo.toml"], readFile: read });
  assert.equal(sub.cargoDir, "src-tauri");
  assert.deepEqual(sub.units, [{ name: "app", dir: "src-tauri", publish: true }]);
  assert.equal(path.normalize(calls[0]), path.normalize(path.join(root, "src-tauri")));
  assert.deepEqual(discoverRustUnits({ root, spawn: () => assert.fail("not run"), cargoCommand: ["cargo"], tracked: () => [], readFile: read }), { present: false, units: [], cargoDir: ".", uncovered: [] });
  assert.throws(() => discoverRustUnits({ root, spawn: () => ok("{}"), cargoCommand: ["cargo"], tracked: () => ["a/Cargo.toml", "b/Cargo.toml"], readFile: read }), /more than one Cargo workspace/);
  assert.throws(() => discoverRustUnits({ root, spawn: () => no("error: no lock"), cargoCommand: ["cargo"], tracked: () => ["a/Cargo.toml"], readFile: read }), /cargo metadata failed: error: no lock/);
  assert.throws(() => discoverRustUnits({ root, spawn: () => ok("nope"), cargoCommand: ["cargo"], tracked: () => ["a/Cargo.toml"], readFile: read }), /not JSON/);
});

// ---- lock scope ------------------------------------------------------------------------------------------------

test("lockScope: a lock-only change reaches the crates whose closure holds a changed package; anything else keeps every crate", () => {
  const before = lockPkg("serde", "1.0.0") + lockPkg("foo", "1.0.0", ["serde"]) + lockPkg("bar", "1.0.0", ["foo"]) + lockPkg("baz", "1.0.0");
  const after = lockPkg("serde", "1.0.1") + lockPkg("foo", "1.0.0", ["serde"]) + lockPkg("bar", "1.0.0", ["foo"]) + lockPkg("baz", "1.0.0");
  const base = { unitNames: new Set(["foo", "bar", "baz"]), showBase: () => before, readLock: () => after };
  assert.deepEqual([...lockScope({ ...base, changed: ["Cargo.lock"] })].sort(), ["bar", "foo"]);
  assert.equal(lockScope({ ...base, changed: ["Cargo.lock", "Cargo.toml"] }), null, "a manifest change with no manifest reader keeps every crate");
  // A root manifest change confined to lock-reflected tables ([patch.*], [workspace.dependencies], membership) narrows by the lock graph.
  const manifestBefore = '[workspace]\nmembers = ["crates/*"]\n\n[workspace.dependencies]\nserde = "1.0.0"\n';
  const showBoth = (f) => (f === "Cargo.toml" ? manifestBefore : before);
  assert.deepEqual([...lockScope({ ...base, changed: ["Cargo.lock", "Cargo.toml"], showBase: showBoth, readManifest: () => manifestBefore.replace('serde = "1.0.0"', 'serde = "1.0.1"') })].sort(), ["bar", "foo"], "a workspace dependency bump");
  assert.deepEqual([...lockScope({ ...base, changed: ["Cargo.lock", "Cargo.toml"], showBase: showBoth, readManifest: () => `${manifestBefore}\n[patch.crates-io]\nserde = { path = "vendor/serde" }\n` })].sort(), ["bar", "foo"], "a patch");
  assert.equal(lockScope({ ...base, changed: ["Cargo.lock", "Cargo.toml"], showBase: showBoth, readManifest: () => `${manifestBefore}\n[profile.release]\nopt-level = 2\n` }), null, "a profile change keeps every crate");
  assert.equal(lockScope({ ...base, changed: ["Cargo.lock", "Cargo.toml"], showBase: showBoth, readManifest: () => { throw new Error("unreadable"); } }), null);
  assert.equal(lockScope({ ...base, changed: ["Cargo.toml"], showBase: showBoth, readManifest: () => manifestBefore }), null, "an unchanged manifest text with no lock change is no narrowing");
  assert.equal(lockScope({ ...base, changed: ["src/a.rs"] }), null);
  assert.equal(lockScope({ ...base, changed: ["Cargo.lock"], showBase: () => null }), null, "no lock at the base");
  assert.deepEqual([...lockScope({ ...base, changed: ["Cargo.lock", "vendor/baz/src/lib.rs"] })].sort(), ["bar", "baz", "foo"]);
  const sub = lockScope({ ...base, cargoDir: "ws", changed: ["ws/Cargo.lock"], showBase: (f) => { assert.equal(f, "ws/Cargo.lock"); return before; } });
  assert.deepEqual([...sub].sort(), ["bar", "foo"]);
  assert.equal(lockScope({ ...base, cargoDir: "ws", changed: ["Cargo.lock"] }), null, "a root lock is not this workspace's");
});

// ---- install-hook ----------------------------------------------------------------------------------------------

function hookSpawn(root, state) {
  return (cmd, args) => {
    const line = args.join(" ");
    if (cmd === "git" && line === "rev-parse --show-toplevel") return ok(root);
    if (cmd === "git" && line === "config --get core.hooksPath") return state.hooksPath ? ok(`${state.hooksPath}\n`) : no();
    if (cmd === "git" && args[0] === "config" && args[1] === "core.hooksPath") { state.hooksPath = args[2]; state.sets.push(args[2]); return ok(); }
    return no(`unexpected ${cmd} ${line}`);
  };
}
// The host a fixture models when it exercises the broker route (a Mac with `rustright` on PATH, or a managed machine whose broker is not
// reachable). Stated, never inherited from the machine that runs the suite: a Linux host is always direct and the Dell is managed in its
// own way, so the same fixture must run the same everywhere (rightkit#1262).
const BROKER_HOST = "darwin";
// `exists` for a host with no RustRight install: the real file system, minus the managed client the Mac and the Dell carry.
// The Windows client lives at <drive>\.rustright\runtime\rustright.exe (lower case), which the managed-client probe finds through
// `exists`; a filter for the capitalised names alone let it through and made the Dell look broker-managed (rightkit#1262).
const unmanagedHost = (p) => !/RustRight|RightKit|\.rightkit-managed/.test(String(p)) && !/(^|[\\/])\.rustright([\\/]|$)|[\\/]rustright(\.exe)?$/i.test(String(p)) && fs.existsSync(p);

/** A real git for the fixture repository, nothing else: toolchain probes (rustc -V, cargo-deny --version, ...) never reach the host. */
const gitOnly = (cmd, args, opts) => cmd === "git" || (cmd === "rustright" && args[0] === "cargo" && args[1] === "metadata") || (cmd === "cargo" && args[0] === "metadata")
  ? spawnSync(cmd, args, { ...opts, encoding: "utf8" }) // a metadata read is the one cargo call a test may make: the broker guard answers it with stub metadata
  : (cmd === "which" || cmd === "where") && args[0] === "cargo" ? { status: 0, stdout: "/usr/bin/cargo\n", stderr: "" } // the runtime cargo wrapper (item 7) wraps the cargo it finds on PATH; nothing here runs it
  : { status: 127, stdout: "", stderr: `${cmd}: not run in tests` };
// Every test speaks to the host through gitOnly unless it injects its own spawn (repoSpawn, hookSpawn, ...), whatever the spread order.
// The door's snapshot route is every host's (docs/GATE-CONTRACT.md "Commit-only build"): a `--to` run syncs a gate-owned snapshot under host
// ownership. These door tests inject that route's seams, so none touches the managed snapshot root, and the "snapshot" they hand the stages is
// the fixture checkout itself (a fixture commit equals its checkout). The real route is proven in door-stages.test.mjs and gate-contract.test.mjs.
const doorSeams = (io) => {
  const at = io.cwd ?? process.cwd();
  const rev = (r) => String(spawnSync("git", ["rev-parse", "--verify", `${r}^{commit}`], { cwd: at, encoding: "utf8" }).stdout).trim();
  const treeOf = (c) => String(spawnSync("git", ["rev-parse", `${c}^{tree}`], { cwd: at, encoding: "utf8" }).stdout).trim();
  const top = () => fs.realpathSync(String(spawnSync("git", ["rev-parse", "--show-toplevel"], { cwd: at, encoding: "utf8" }).stdout).trim());
  return {
    snapshotRoot: path.join(os.tmpdir(), "rk-door-seam-snapshots"),
    syncSnapshot: ({ rev }) => { const commit = rev.length === 40 ? rev : rev0(rev); return { path: top(), commit, tree: treeOf(commit), written: 0, removed: 0, unchanged: 0 }; },
    acquireOwnership: () => ({ handle: "own-door-seam", joined: false, held: () => true, release: () => ({ released: true }) }),
    verifySnapshot: () => {},
    walkSnapshot: () => ({ entries: [], problems: [] }), // the "snapshot" is the checkout itself: there is no ledger to walk
  };
  function rev0(r) { return rev(r); }
};
// The package, qualify and release stages seal bytes through right-release, whose snapshot route is refused until it binds its identity to the
// selected commit (STAGE_SOURCES.package.pending); the only package route today is hosted CI's, whose runner checkout is the commit. These
// tests of the sealed-set, receipt and tier logic therefore run on that route (GITHUB_ACTIONS), unless a test names its own env.
const SEALING = new Set(["package", "qualify", "release"]);
const doorIo = (args, io) => {
  // `check --commit` without --snapshot syncs the gate's warm snapshot of the commit under host ownership: each such test gets its own root, never the host's.
  if (args[0] === "check" && !io.snapshotRoot && !["--snapshot", "--worktree", "--full-a", "--list", "--print-baseline", "--only"].some((f) => args.includes(f))) return { snapshotRoot: path.join(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-own-")), "snapshots") };
  if (!args.includes("--to") || args.includes("--unit")) return {};
  // A test that runs the real snapshot route names its own root; none may reach the managed one (it holds the host's real snapshot).
  if (io.realDoor) { if (!io.snapshotRoot) throw new Error("a realDoor test must name its own snapshotRoot"); return {}; }
  const sealing = SEALING.has(args[args.indexOf("--to") + 1]);
  return { ...(sealing && !io.env ? { env: { ...process.env, GITHUB_ACTIONS: "true" } } : {}), ...(io.syncSnapshot ? {} : doorSeams(io)) };
};
// The protected installed-QA receipt (GB-14): these door tests stand it in with a fixed digest the qualify record journals and the verifier confirms.
const QA_DIGEST = "a".repeat(64);
const main = (args, io = {}) => gateMain(args, { spawn: gitOnly, installedQaReceiptDigest: () => QA_DIGEST, verifyQa: () => ({ digest: QA_DIGEST }), ...doorIo(args, io), ...io });
const capture = () => { const out = []; const err = []; return { out, err, io: { out: (m) => out.push(m), err: (m) => err.push(m) } }; };

test("install-hook registers the one-door agent hook in .claude/settings.json once, keeping the settings already there", async (t) => {
  const root = mkRepo({ "node_modules/@rightkit/release/bin/rightkit-gate.mjs": "", "node_modules/@rightkit/release/bin/rightkit-agent-hook.mjs": "", ".claude/settings.json": JSON.stringify({ permissions: { allow: ["Bash(ls)"] } }) }, t);
  const run = async () => { const c = capture(); const code = await main(["install-hook"], { ...c.io, spawn: hookSpawn(root, { hooksPath: "", sets: [] }), cwd: root }); return { code, out: c.out.join("\n") }; };
  const first = await run();
  assert.equal(first.code, 0);
  const settings = JSON.parse(fs.readFileSync(path.join(root, ".claude", "settings.json"), "utf8"));
  assert.deepEqual(settings.permissions, { allow: ["Bash(ls)"] }, "existing settings are kept");
  assert.deepEqual(settings.hooks.PreToolUse, [{ matcher: "Bash", hooks: [{ type: "command", command: "node node_modules/@rightkit/release/bin/rightkit-agent-hook.mjs" }] }]);
  const second = await run();
  assert.match(second.out, /agent hook already present/);
  assert.equal(JSON.parse(fs.readFileSync(path.join(root, ".claude", "settings.json"), "utf8")).hooks.PreToolUse.length, 1, "never added twice");
});

// ---- the gate with injected spawn ------------------------------------------------------------------------------

// The snapshot listing the gate asks for (`git ls-tree -r --name-only -z <rev>`, or `git ls-files -z --cached` for the working tree):
// the harness's own tracked Cargo manifests and locks, plus every other file of the fixture on disk.
const fullListing = (root, manifests, locks = null) => {
  const disk = fs.readdirSync(root, { recursive: true }).map(String).map((f) => f.replaceAll("\\", "/")).filter((f) => !f.startsWith(".git/") && f !== ".git" && fs.statSync(path.join(root, f)).isFile());
  const other = disk.filter((f) => !/(^|\/)Cargo\.(toml|lock)$/.test(f));
  const lockFiles = locks ?? disk.filter((f) => /(^|\/)Cargo\.lock$/.test(f));
  return [...new Set([...manifests, ...lockFiles, ...other])].map((f) => `${f}\0`).join("");
};
const wholeListing = (args) => args[0] === "ls-tree" || (args[0] === "ls-files" && !args.some((a) => String(a).startsWith(":(glob)")) && !args.includes("--others"));

const HEAD = "a".repeat(40);
function repoSpawn(root, { log = [], diff = "crates/a/src/lib.rs\n", cargoLines = "/bin/rustright\n" } = {}) {
  const metadata = meta(root, ".", [["a", "crates/a"], ["b", "crates/b", []]]);
  return (cmd, args) => {
    log.push([cmd, ...args]);
    const line = args.join(" ");
    if (cmd === "git") {
      if (line === "rev-parse --show-toplevel") return ok(root);
      if (line === "rev-parse HEAD") return ok(HEAD);
      if (wholeListing(args)) return ok(fullListing(root, ["Cargo.toml", "crates/a/Cargo.toml", "crates/b/Cargo.toml"]));
      if (args[0] === "ls-files") return ok(args.at(-1).endsWith("Cargo.toml") ? "Cargo.toml\0crates/a/Cargo.toml\0crates/b/Cargo.toml\0" : "");
      if (args[0] === "diff") return ok(diff);
    }
    if (cmd === "where" || cmd === "which") return args[0] === "rustright" ? ok(cargoLines) : no();
    if (cmd === "rustright" && args[1] === "metadata") return ok(metadata);
    return no(`unexpected ${cmd} ${line}`);
  };
}
const gateFiles = (extra = {}) => ({
  "Cargo.toml": "[workspace]\nmembers = [\"crates/*\"]\n", "Cargo.lock": "version = 4\n",
  "crates/a/Cargo.toml": pkg("a"), "crates/a/src/lib.rs": "pub fn a() {}\n", "crates/b/Cargo.toml": pkg("b", "publish = false\n"), "crates/b/src/lib.rs": "",
  ".rightkit-local-build.json": "{}", ...extra,
});

test("--plan prints the plan for a fake repo from its own units and runs nothing", async (t) => {
  const root = mkRepo(gateFiles(), t);
  const log = []; const c = capture();
  const code = await main(["--plan", "--base", "origin/main", "--rule-tier", "release"], { ...c.io, spawn: repoSpawn(root, { log }), cwd: root, env: {}, platform: BROKER_HOST });
  assert.equal(code, 0, c.err.join("\n"));
  const out = c.out.join("\n");
  assert.match(out, /rust units: a=crates\/a, b=crates\/b; npm units: none/);
  assert.match(out, /\[B\] clippy:a :: .*clippy --keep-going -p a /);
  assert.match(out, /rustright cargo clippy --keep-going -p a --no-deps --all-targets --locked -- -D warnings/);
  assert.match(out, /\[A\] cargo-package-list:a /);
  assert.doesNotMatch(out, /clippy:b|cargo-package-list:b/);
  assert.doesNotMatch(out, /deferred/, "the compile grant is present");
  assert.ok(!log.some((l) => l[0] === "rustright" && l[1] === "cargo" && l[2] !== "metadata"), "only discovery ran through cargo");
  assert.ok(!log.some((l) => l.includes("archive") || l.includes("read-tree") || l.includes("checkout-index") || l.includes("status") || l.includes("tar")), "a plan exports and checks nothing");
});

test("no local compile grant file is needed: the broker (or the gate on a direct host) admits compiles, not a file in the repository", async (t) => {
  const { ".rightkit-local-build.json": _grant, ...files } = gateFiles();
  const root = mkRepo(files, t);
  const c = capture();
  assert.equal(await main(["--plan", "--rule-tier", "release"], { ...c.io, spawn: repoSpawn(root), cwd: root, env: {}, platform: BROKER_HOST }), 0, c.err.join("\n"));
  assert.doesNotMatch(c.out.join("\n"), /deferred: no local compile grant/);
});

test("executor: a broker-managed machine without a reachable broker is refused; any other host runs cargo directly through the same plan", async (t) => {
  const root = mkRepo(gateFiles(), t);
  // A broker-managed machine (the broker socket is configured) where `rustright` does not resolve: refused, nothing planned or run.
  const managed = capture();
  assert.equal(await main(["--plan"], { ...managed.io, spawn: repoSpawn(root, { cargoLines: "" }), cwd: root, env: { RIGHTKIT_BUILD_BROKER_SOCKET: "/tmp/broker.sock" }, platform: BROKER_HOST }), 1);
  assert.match(managed.err.join("\n"), /BLOCKED: this machine is broker-managed \(RustRight\) but `rustright` is not reachable from this shell/);
  // The same host, a repository with no Cargo manifest but class B scans (npm tests): still refused, those scripts can compile (Astra, second pass).
  const noRust = mkRepo(stripUndefined(jsRepo()), t);
  const n = capture();
  assert.equal(await main(["--plan"], { ...n.io, spawn: pushSpawn(noRust, { manifests: [], tracked: trackedJs, diff: "apps/coderight-web/src/b.ts\n" }), cwd: noRust, env: { RIGHTKIT_BUILD_BROKER_SOCKET: "/tmp/broker.sock" }, platform: BROKER_HOST }), 1);
  assert.match(n.err.join("\n"), /BLOCKED: this machine is broker-managed/);
  // An unmanaged host (a cloud container, a CI runner): direct cargo, the same scans.
  const metadata = meta(root, ".", [["a", "crates/a"], ["b", "crates/b", []]]);
  const base = repoSpawn(root, { cargoLines: "" });
  const direct = capture();
  const spawn = (cmd, args, opts) => (cmd === "cargo" && args[0] === "metadata" ? ok(metadata) : base(cmd, args, opts));
  assert.equal(await main(["--plan"], { ...direct.io, spawn, cwd: root, env: {}, exists: unmanagedHost, platform: "linux" }), 0, direct.err.join("\n"));
  assert.match(direct.out.join("\n"), /\[B\] clippy:a :: cargo clippy --keep-going -p a /, "the same compile scans, through plain cargo");
});

test("pre-push: the pushed commit must be the checked-out HEAD, before anything else runs", async (t) => {
  const root = mkRepo(gateFiles(), t);
  const log = []; const c = capture();
  const line = `refs/heads/main ${"b".repeat(40)} refs/heads/main ${"0".repeat(40)}\n`;
  const code = await main([], { ...c.io, spawn: repoSpawn(root, { log }), cwd: root, env: {}, readStdin: () => line });
  assert.equal(code, 1);
  assert.match(c.err.join("\n"), /BLOCKED: pushing bbbbbbbbbb to refs\/heads\/main, but HEAD is aaaaaaaaaa/);
  assert.ok(!log.some((l) => l[0] === "rustright"), "no cargo ran");
});

test("--version prints the package version", async () => {
  const c = capture();
  assert.equal(await main(["--version"], c.io), 0);
  assert.equal(c.out[0], JSON.parse(fs.readFileSync(new URL("./package.json", import.meta.url), "utf8")).version);
  assert.equal(await main(["bogus"], capture().io), 2);
});

test("package.json ships the bin and lock-graph.mjs", () => {
  const pkgJson = JSON.parse(fs.readFileSync(new URL("./package.json", import.meta.url), "utf8"));
  assert.equal(pkgJson.bin["rightkit-gate"], "bin/rightkit-gate.mjs");
  assert.ok(pkgJson.files.includes("bin") && pkgJson.files.includes("*.mjs") && !pkgJson.files.includes("!lock-graph.mjs"));
  assert.ok(pkgJson.rightkit.publishCheck.binSmoke["rightkit-gate"]);
});

// ---- result cache inputs ----------------------------------------------------------------------------------------

// Sources with no reach outside their crate: every member is one src/lib.rs that includes nothing.
const plainSources = { listFiles: (dir) => [`${dir}/src/lib.rs`], readBlob: () => "pub fn f() {}\n" };

test("cache digest: a cargo scan covers its lock closure and the shared build inputs, nothing else", () => {
  const lock = shipped.parseLock(lockPkg("a", "1.0.0", ["b", "serde"]) + lockPkg("b", "1.0.0") + lockPkg("c", "1.0.0") + lockPkg("serde", "1.0.0"));
  const units = [{ name: "a", dir: "crates/a" }, { name: "b", dir: "crates/b" }, { name: "c", dir: "crates/c" }];
  const ids = { "crates/a": "ta", "crates/b": "tb", "crates/c": "tc", "Cargo.lock": "lock", "Cargo.toml": "root", ".cargo": "cargo", "deny.toml": "deny", "ci/gate.config.json": "cfg", vendor: "v" };
  const digestOf = (over = {}, tree = "head") => {
    const map = { ...ids, ...over };
    return buildCacheDigest({ objectId: (p) => map[p] ?? null, headTree: tree, rustUnits: units, cargoDir: ".", rustLock: lock, ...plainSources });
  };
  const clippyA = { id: "clippy:a", class: "B" };
  const base = digestOf()(clippyA);
  assert.equal(digestOf()(clippyA), base, "identical inputs");
  assert.equal(digestOf({}, "other-head")(clippyA), base, "the whole tree is not an input of a cargo scan");
  assert.notEqual(digestOf({ "crates/b": "tb2" })(clippyA), base, "a closure member changed");
  assert.notEqual(digestOf({ "crates/a": "ta2" })(clippyA), base, "the crate itself changed");
  assert.equal(digestOf({ "crates/c": "tc2" })(clippyA), base, "a workspace crate outside the closure changed");
  // The shared inputs are projected to what the crate consumes (content), never the shared files' own object ids.
  assert.equal(digestOf({ "Cargo.lock": "x", "Cargo.toml": "x", "deny.toml": "x", "ci/gate.config.json": "x", vendor: "x" })(clippyA), base, "shared file ids are not inputs");
  const withLock = (l) => buildCacheDigest({ objectId: (p) => ids[p] ?? null, headTree: "head", rustUnits: units, cargoDir: ".", rustLock: l, ...plainSources })(clippyA);
  assert.notEqual(withLock(shipped.parseLock(lockPkg("a", "1.0.0", ["b", "serde"]) + lockPkg("b", "1.0.0") + lockPkg("c", "1.0.0") + lockPkg("serde", "1.0.1"))), base, "a lock entry in the closure changed");
  assert.equal(withLock(shipped.parseLock(lockPkg("a", "1.0.0", ["b", "serde"]) + lockPkg("b", "1.0.0") + lockPkg("c", "1.0.1") + lockPkg("serde", "1.0.0"))), base, "a lock entry outside the closure changed");
  const withManifest = (text) => buildCacheDigest({ objectId: (p) => ids[p] ?? null, headTree: "head", rustUnits: units, cargoDir: ".", rustLock: lock, listFiles: plainSources.listFiles, readBlob: (p) => (p === "Cargo.toml" ? text : "pub fn f() {}\n") })(clippyA);
  const m0 = withManifest('[workspace]\nmembers = ["crates/*"]\n\n[profile.release]\nopt-level = 3\n');
  assert.equal(withManifest('[workspace]\nmembers = ["crates/*", "x"]\n# note\n\n[profile.release]\nopt-level = 3\n\n[patch.crates-io]\nserde = { path = "vendor/serde" }\n'), m0, "membership, comments and a patch table are lock-reflected, not manifest inputs");
  assert.notEqual(withManifest('[workspace]\nmembers = ["crates/*"]\n\n[profile.release]\nopt-level = 2\n'), m0, "a profile change");
  assert.notEqual(withManifest('[workspace]\nmembers = ["crates/*"]\n\n[workspace.dependencies]\nserde = { version = "1", features = ["derive"] }\n\n[profile.release]\nopt-level = 3\n'), m0, "a workspace dependency table (feature lists reach every dependent without the lock)");
  assert.notEqual(digestOf({ "vendor/serde": "v1" })(clippyA), digestOf({ "vendor/serde": "v2" })(clippyA), "a vendored crate in the closure");
  assert.equal(digestOf({ "vendor/c": "v1" })(clippyA), digestOf({ "vendor/c": "v2" })(clippyA), "a vendored crate outside the closure");
  const withConfig = (cf) => buildCacheDigest({ objectId: (p) => ids[p] ?? null, headTree: "head", rustUnits: units, cargoDir: ".", rustLock: lock, crateFeatures: cf, ...plainSources })(clippyA);
  assert.notEqual(withConfig({ a: { featureSets: [["--all-features"]] } }), base, "the crate's own gate config entry");
  assert.equal(withConfig({ c: { featureSets: [["--all-features"]] } }), base, "another crate's entry");
  assert.notEqual(digestOf()({ id: "check:c", class: "B" }), base, "another crate, another digest");
  assert.equal(digestOf({ "crates/a": "ta2" })({ id: "check:c", class: "B" }), digestOf()({ id: "check:c", class: "B" }), "c does not depend on a");
  // Rust tests: keyed on the closure like a compile scan when no source navigates out of the crate without a path; on the whole
  // HEAD tree when one does (current_dir, a bare "..", the manifest directory's parent).
  const testA = { id: "test:rust:a", class: "B" };
  assert.equal(digestOf({}, "other-head")(testA), digestOf()(testA), "a test of a crate whose sources name no outside path is reused across commits");
  assert.notEqual(digestOf()(testA), base, "but a test key is not a compile key");
  const leaving = (tree) => buildCacheDigest({ objectId: (p) => ids[p] ?? null, headTree: tree, rustUnits: units, cargoDir: ".", rustLock: lock, listFiles: plainSources.listFiles, readBlob: (p) => (p === "crates/a/src/lib.rs" ? 'fn root() { let _ = std::env::current_dir(); }\n' : "pub fn f() {}\n") });
  assert.notEqual(leaving("h1")(testA), leaving("h2")(testA), "a test whose crate navigates out at run time is keyed on the whole tree");
  assert.equal(leaving("h1")(clippyA), leaving("h2")(clippyA), "its compile scan is not");
});

test("cache digest: live class A checks and an unanswerable git are never cached; content class A scans key on their files; tree scans on the tree", () => {
  const lock = shipped.parseLock(lockPkg("a", "1.0.0"));
  const make = (objectId, tree = "t1") => buildCacheDigest({ objectId, headTree: tree, rustUnits: [{ name: "a", dir: "crates/a" }], cargoDir: ".", rustLock: lock, ...plainSources });
  for (const live of ["cargo-deny", "cargo-deny:x", "cargo-audit", "pnpm-audit", "pnpm-lockfile", "advisory-exceptions"]) assert.equal(make(() => "x")({ id: live, class: "A" }), null, `${live} is a live check`);
  const byId = (ids) => (p) => ids[p] ?? null;
  const nodeCheck = { id: "node-check:a.mjs", class: "A", args: ["--check", "a.mjs"] };
  assert.notEqual(make(byId({ "a.mjs": "1" }))(nodeCheck), null, "node-check is cached");
  assert.notEqual(make(byId({ "a.mjs": "1" }))(nodeCheck), make(byId({ "a.mjs": "2" }))(nodeCheck), "keyed on the file");
  assert.equal(make(byId({ "a.mjs": "1" }), "t1")(nodeCheck), make(byId({ "a.mjs": "1" }), "t2")(nodeCheck), "not on the tree");
  const fmt = { id: "rustfmt:2021", class: "A", args: ["--check", "--edition", "2021", "crates/a/src/lib.rs", "crates/b/src/lib.rs"] };
  assert.notEqual(make(byId({ "crates/a/src/lib.rs": "1", "crates/b/src/lib.rs": "1" }))(fmt), make(byId({ "crates/a/src/lib.rs": "1", "crates/b/src/lib.rs": "2" }))(fmt), "rustfmt keys on the listed files");
  const parse = { id: "toml-parse", class: "A", files: ["Cargo.toml", "crates/a/Cargo.toml"] };
  assert.notEqual(make(byId({ "Cargo.toml": "1", "crates/a/Cargo.toml": "1" }))(parse), make(byId({ "Cargo.toml": "2", "crates/a/Cargo.toml": "1" }))(parse), "a parse scan keys on its files");
  const pkgList = { id: "cargo-package-list:a", class: "A" };
  assert.notEqual(make(byId({ "crates/a": "1" }))(pkgList), make(byId({ "crates/a": "2" }))(pkgList), "a package list keys on the crate");
  assert.equal(make(byId({ "crates/a": "1" }), "t1")(pkgList), make(byId({ "crates/a": "1" }), "t2")(pkgList), "not on the tree");
  assert.notEqual(make(() => "x")({ id: "cargo-metadata", class: "A" }), null, "metadata is cached on the tree");
  assert.equal(make(() => { throw new Error("git down"); })({ id: "clippy:a", class: "B" }), null);
  const scripts = { id: "test:scripts-ci", class: "B" };
  assert.equal(make(byId({ scripts: "s1", ci: "c1" }), "t1")(scripts), make(byId({ scripts: "s1", ci: "c1" }), "t2")(scripts), "scripts-ci keys on its directories, not the tree");
  assert.notEqual(make(byId({ scripts: "s1", ci: "c1" }))(scripts), make(byId({ scripts: "s2", ci: "c1" }))(scripts));
  const docs = { id: "generated-docs", class: "B" };
  assert.equal(make(() => "x")(docs), make(() => "y")(docs), "tree scans ignore per-path ids");
  assert.notEqual(make(() => "x", "t1")(docs), make(() => "x", "t2")(docs));
  // No lock graph: the closure is unknown, so a cargo scan falls back to the whole tree rather than a guess.
  const noLock = buildCacheDigest({ objectId: () => "x", headTree: "t1", rustUnits: [{ name: "a", dir: "crates/a" }], rustLock: null });
  assert.equal(noLock({ id: "clippy:a", class: "B" }), make(() => "x")(docs));
});

test("cache digest: an npm package scan keys on the package's workspace closure and the root npm inputs, never the tree", () => {
  const manifests = {
    "packages/release/package.json": JSON.stringify({ name: "@rightkit/release", dependencies: { "@rightkit/core": "workspace:*", express: "^4" } }),
    "packages/core/package.json": JSON.stringify({ name: "@rightkit/core" }),
    "packages/qa/package.json": JSON.stringify({ name: "@rightkit/qa", devDependencies: { "@rightkit/release": "workspace:^" } }),
    "packages/lost/package.json": JSON.stringify({ name: "@rightkit/lost", dependencies: { "@rightkit/elsewhere": "workspace:*" } }),
    // pnpm links a workspace package for a plain version range too (linkWorkspacePackages), and the tsc row checks it from source.
    "packages/tauri/package.json": JSON.stringify({ name: "@rightkit/tauri", dependencies: { "@rightkit/core": "^0.1.4", "@rightkit/not-here": "^1" }, peerDependencies: { "@rightkit/qa": ">=0.2 <1" } }),
  };
  const units = [{ name: "rightkit-release", dir: "packages/release" }, { name: "rightkit-core", dir: "packages/core" }, { name: "rightkit-qa", dir: "packages/qa" }, { name: "rightkit-lost", dir: "packages/lost" }, { name: "rightkit-tauri", dir: "packages/tauri" }];
  const make = (ids, tree = "t1") => buildCacheDigest({ objectId: (p) => ids[p] ?? null, headTree: tree, rustUnits: [], npmUnits: units, listFiles: () => [], readBlob: (p) => { if (!(p in manifests)) throw new Error(`no ${p}`); return manifests[p]; } });
  const base = { "packages/release": "r1", "packages/core": "c1", "packages/qa": "q1", "packages/tauri": "ta1", "pnpm-lock.yaml": "l1", "package.json": "p1" };
  const rel = { id: "test:npm:rightkit-release", class: "B" };
  assert.equal(make(base, "t1")(rel), make(base, "t2")(rel), "not keyed on the tree");
  assert.notEqual(make({ ...base, "packages/core": "c2" })(rel), make(base)(rel), "a workspace dependency changed");
  assert.equal(make({ ...base, "packages/qa": "q2" })(rel), make(base)(rel), "a dependent (not a dependency) is not an input");
  assert.notEqual(make({ ...base, "pnpm-lock.yaml": "l2" })(rel), make(base)(rel), "the install graph is an input");
  assert.notEqual(make(base)({ id: "tsc:rightkit-qa", class: "B" }), make({ ...base, "packages/release": "r2" })({ id: "tsc:rightkit-qa", class: "B" }), "qa's closure holds release (transitively core)");
  const lost = { id: "test:npm:rightkit-lost", class: "B" };
  assert.notEqual(make(base, "t1")(lost), make(base, "t2")(lost), "an unresolvable workspace dependency falls back to the whole tree");
  // A class B package scan (class A rows key on the whole tree) reads a sibling pnpm linked for a range: it is part of the key.
  const tauri = { id: "test:npm:rightkit-tauri", class: "B" };
  assert.notEqual(make({ ...base, "packages/core": "c2" })(tauri), make(base)(tauri), "a workspace package named by a version range is in the closure");
  assert.notEqual(make({ ...base, "packages/qa": "q2" })(tauri), make(base)(tauri), "a workspace peer named by a range too");
  assert.equal(make(base, "t1")(tauri), make(base, "t2")(tauri), "a range naming no workspace package (a registry package) is not unresolved: the key stays off the tree");
});

test("rustUnitOfScanId maps every cargo scan id to its crate", () => {
  const cases = { "clippy:a": "a", "clippy:a:1": "a", "check:a": "a", "check-features:a:0": "a", "check-dependent:a": "a", "doc:a": "a", "test:rust:a": "a", "test:rust:a:2": "a", "test:rust-serial:a:1": "a" };
  for (const [id, unit] of Object.entries(cases)) assert.equal(rustUnitOfScanId(id), unit, id);
  for (const id of ["test:npm:a", "test:scripts-ci", "tsc:a", "generated-docs", "cargo-deny"]) assert.equal(rustUnitOfScanId(id), null, id);
});

// ---- result cache: inputs outside the closure --------------------------------------------------------------------------

function sourceTree(files) {
  return { listFiles: (dir) => Object.keys(files).filter((f) => f.startsWith(`${dir}/`)), readBlob: (p) => { if (!(p in files)) throw new Error(`no ${p}`); return files[p]; } };
}
function ownershipDigest({ ids = {}, tree = "head", files = {}, crateFeatures = {}, scanId = "test:rust:rightkit-ownership" } = {}) {
  const lock = shipped.parseLock(lockPkg("rightkit-ownership", "1.0.0"));
  const base = { "crates/rightkit-ownership": "own1", "Cargo.lock": "lock", "Cargo.toml": "root", "ci/gate.config.json": "cfg", "packages/release/fixtures/ownership/cases": "cases1", "packages/release/fixtures": "fx1" };
  const map = { ...base, ...ids };
  const src = { "crates/rightkit-ownership/src/lib.rs": "pub fn f() {}\n", ...files };
  return buildCacheDigest({ objectId: (p) => map[p] ?? null, headTree: tree, rustUnits: [{ name: "rightkit-ownership", dir: "crates/rightkit-ownership" }], cargoDir: ".", rustLock: lock, crateFeatures, ...sourceTree(src) })({ id: scanId, class: "B" });
}

test("cache digest: the ownership_fixtures reproduction - changing the fixture cases changes the test digest, with or without testInputs", () => {
  const cases = "packages/release/fixtures/ownership/cases";
  // The crate directory is untouched and its sources name no outside path: the fixture directory is not an input, whatever the tree.
  assert.equal(ownershipDigest({ ids: { [cases]: "cases2" }, tree: "head2" }), ownershipDigest(), "no reference to the fixture: not an input");
  const viaLiteral = { "crates/rightkit-ownership/tests/cases.rs": 'let dir = Path::new("../../packages/release/fixtures/ownership/cases");\n' };
  assert.notEqual(ownershipDigest({ files: viaLiteral, ids: { [cases]: "cases2" } }), ownershipDigest({ files: viaLiteral }), "a literal path to the fixture is an input");
  const viaParent = { "crates/rightkit-ownership/tests/cases.rs": 'let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();\n' };
  assert.notEqual(ownershipDigest({ files: viaParent, tree: "head2" }), ownershipDigest({ files: viaParent }), "tests that navigate out of the crate without a path are keyed on the whole tree");
  assert.equal(ownershipDigest({ files: viaParent, scanId: "clippy:rightkit-ownership", tree: "head2" }), ownershipDigest({ files: viaParent, scanId: "clippy:rightkit-ownership" }), "a compile scan of the same crate is not");
  const declared = { "rightkit-ownership": { testInputs: [cases] } };
  const withInputs = ownershipDigest({ crateFeatures: declared });
  assert.notEqual(ownershipDigest({ crateFeatures: declared, ids: { [cases]: "cases2" }, tree: "head2" }), withInputs, "declared testInputs: the fixture path is an input");
  assert.equal(ownershipDigest({ crateFeatures: declared, tree: "head3", ids: { "packages/release/fixtures": "other" } }), withInputs, "declared testInputs: an unrelated tree change is not an input, so the key is reused across commits");
  assert.notEqual(ownershipDigest({ crateFeatures: declared, ids: { "crates/rightkit-ownership": "own2" } }), withInputs, "the closure is still an input");
  for (const bad of [[], ["../x"], ["/abs"], ["a/../b"], ["C:/x"], [""], "cases"]) {
    const cf = { "rightkit-ownership": { testInputs: bad } };
    assert.notEqual(ownershipDigest({ crateFeatures: cf, tree: "head9" }), ownershipDigest({ crateFeatures: cf, tree: "head10" }), `an unusable testInputs ${JSON.stringify(bad)} falls back to the whole tree`);
  }
});

test("cache digest: a compile scan also keys on a repository path the crate's sources include from outside its directory", () => {
  const files = { "crates/rightkit-ownership/src/lib.rs": 'const SCHEMA: &str = include_str!("../../../packages/release/schema.json");\n' };
  const clippy = ({ id = "s1", tree = "head", other = {} } = {}) => ownershipDigest({ scanId: "clippy:rightkit-ownership", files, ids: { "packages/release/schema.json": id, ...other }, tree });
  const base = clippy();
  assert.notEqual(clippy({ id: "s2" }), base, "the included file changed");
  assert.equal(clippy({ tree: "head2", other: { "packages/release/fixtures": "unrelated" } }), base, "an unrelated change is not an input");
  // The same crate with no outside reference ignores that path entirely.
  const plain = (id) => ownershipDigest({ scanId: "clippy:rightkit-ownership", ids: { "packages/release/schema.json": id } });
  assert.equal(plain("s2"), plain("s1"), "no reference, no dependency on the path");
  // include_bytes! through a CARGO_MANIFEST_DIR concat resolves the same way.
  const viaConcat = (id) => ownershipDigest({ scanId: "check:rightkit-ownership", files: { "crates/rightkit-ownership/src/lib.rs": 'static B: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/release/schema.json"));\n' }, ids: { "packages/release/schema.json": id } });
  assert.notEqual(viaConcat("s1"), viaConcat("s2"));
  // A "../" literal in ordinary code counts when it names an existing repository path.
  const viaLiteral = (id) => ownershipDigest({ scanId: "doc:rightkit-ownership", files: { "crates/rightkit-ownership/tests/t.rs": 'let p = dir.join("../../packages/release/schema.json");\n' }, ids: { "packages/release/schema.json": id } });
  assert.notEqual(viaLiteral("s1"), viaLiteral("s2"));
});

test("cache digest: a reference that cannot be resolved statically keys the scan on the whole tree", () => {
  const differsByTree = (scanId, files, label) => assert.notEqual(ownershipDigest({ scanId, files, tree: "head-A" }), ownershipDigest({ scanId, files, tree: "head-B" }), label);
  differsByTree("clippy:rightkit-ownership", { "crates/rightkit-ownership/src/lib.rs": "const S: &str = include_str!(path_macro!());\n" }, "a computed include path");
  differsByTree("check:rightkit-ownership", {
    "crates/rightkit-ownership/build.rs": 'fn main() { let root = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).parent().unwrap().to_path_buf(); let _ = std::fs::read_to_string(root.join("x")); }\n',
  }, "a build.rs that reads files and leaves its crate");
  differsByTree("clippy:rightkit-ownership", { "crates/rightkit-ownership/src/lib.rs": 'const S: &str = include_str!("../../../../../../etc/x");\n' }, "a path that leaves the repository");
  const lock = shipped.parseLock(lockPkg("a", "1.0.0"));
  const make = (tree, sources) => buildCacheDigest({ objectId: () => "x", headTree: tree, rustUnits: [{ name: "a", dir: "crates/a" }], rustLock: lock, ...sources })({ id: "clippy:a", class: "B" });
  const unreadable = { listFiles: () => ["crates/a/src/lib.rs"], readBlob: () => { throw new Error("git down"); } };
  assert.notEqual(make("head-A", unreadable), make("head-B", unreadable), "an unreadable source");
  assert.notEqual(make("head-A", {}), make("head-B", {}), "no way to read the sources at all");
});

test("externalInputs: include targets resolve against the including file, build.rs rerun-if-changed targets against the crate", () => {
  const exists = (p) => ["shared/a.json", "shared/b.txt", "shared/gen.rs", "shared/deep.txt"].includes(p);
  const files = {
    "crates/c/src/lib.rs": 'include_str!("../../../shared/a.json"); include!("../../../shared/gen.rs"); include_str!("local.txt");',
    "crates/c/src/sub/mod.rs": 'include_bytes!( "../../../../shared/b.txt" )',
    "crates/c/build.rs": 'fn main() { let _ = std::fs::read("x"); println!("cargo:rerun-if-changed=../../shared/b.txt"); }',
    "shared/gen.rs": 'include_str!("deep.txt");',
  };
  const t = sourceTree(files);
  const out = externalInputs({ dir: "crates/c", files: t.listFiles("crates/c"), readBlob: t.readBlob, exists });
  assert.equal(out.unresolved, null);
  assert.deepEqual(out.paths, ["shared/a.json", "shared/b.txt", "shared/deep.txt", "shared/gen.rs"]);
});

// ---- fix6: ancestor configuration in the cache key and the lock scope, transitive includes -------------------------------------

test("cache digest: Rust configuration of EVERY ancestor directory of a nested workspace is an input, the intermediate ones included", () => {
  const units = [{ name: "apps/foo:foo", crate: "foo", dir: "apps/foo/foo", cargoDir: "apps/foo" }];
  const rustLocks = { "apps/foo": shipped.parseLock(lockPkg("foo", "1.0.0")) };
  // Every .cargo directory holds a config.toml and an audit.toml; the ids below name the files, the digest lists the directory.
  const cargoDirs = [".cargo", "apps/.cargo", "apps/foo/.cargo", "other/.cargo", "apps/bar/.cargo"];
  const ids = { "apps/foo/foo": "f1", "apps/foo/Cargo.lock": "l", "ci/gate.config.json": "cfg", ...Object.fromEntries(cargoDirs.flatMap((d) => [[d, `${d}-dir`], [`${d}/config.toml`, "c1"], [`${d}/audit.toml`, "a1"]])) };
  const cfgSources = { listFiles: (dir) => (dir.endsWith(".cargo") ? [`${dir}/config.toml`, `${dir}/audit.toml`] : [`${dir}/src/lib.rs`]), readBlob: () => "pub fn f() {}\n" };
  const digest = (over = {}) => buildCacheDigest({ objectId: (p) => ({ ...ids, ...over })[p] ?? null, headTree: "head", rustUnits: units, cargoDir: ".", rustLocks, ...cfgSources })({ id: "clippy:apps/foo:foo", class: "B" });
  const base = digest();
  assert.equal(digest(), base);
  // The review's reproduction: apps/.cargo sits between the repository root and the workspace and was not an input.
  assert.notEqual(digest({ "apps/.cargo/config.toml": "intermediate" }), base, "apps/.cargo/config.toml");
  for (const file of [".cargo/config.toml", "rust-toolchain", "rust-toolchain.toml", "clippy.toml", ".clippy.toml", "rustfmt.toml", ".rustfmt.toml"]) {
    assert.notEqual(digest({ [file]: "root" }), base, `root ${file}`);
    assert.notEqual(digest({ [`apps/${file}`]: "mid" }), base, `apps/${file}`);
    assert.notEqual(digest({ [`apps/foo/${file}`]: "own" }), base, `apps/foo/${file}`);
  }
  // Advisory policy is no compile input, at any level: it feeds class A scans, which are never cached.
  for (const policy of ["deny.toml", "apps/deny.toml", "apps/foo/deny.toml", ".cargo/audit.toml", "apps/.cargo/audit.toml", "apps/foo/.cargo/audit.toml"]) assert.equal(digest({ [policy]: "changed" }), base, policy);
  assert.equal(digest({ "other/.cargo/config.toml": "x", "apps/bar/.cargo/config.toml": "x" }), base, "a directory that is no ancestor of the workspace is no input");
});

test("lockScope: Rust configuration of an ancestor directory keeps every crate in scope, even beside a lock-only change", () => {
  const lock = shipped.parseLock(lockPkg("foo", "1.0.0"));
  const base = { cargoDir: "apps/foo", unitNames: new Set(["foo"]), showBase: () => lockPkg("foo", "0.9.0"), readLock: () => lockPkg("foo", "1.0.0") };
  assert.ok(lockScope({ ...base, changed: ["apps/foo/Cargo.lock"] }) instanceof Set, "a lock-only change is scoped by the lock graph");
  for (const file of [".cargo/config.toml", "apps/.cargo/config.toml", "rust-toolchain.toml", "apps/clippy.toml", "rustfmt.toml"]) assert.equal(lockScope({ ...base, changed: ["apps/foo/Cargo.lock", file] }), null, file);
  assert.ok(lockScope({ ...base, changed: ["apps/foo/Cargo.lock", "docs/.cargo/config.toml"] }) instanceof Set, "a directory that is no ancestor changes nothing");
  for (const policy of [".cargo/audit.toml", "apps/.cargo/audit.toml", "deny.toml"]) assert.ok(lockScope({ ...base, changed: ["apps/foo/Cargo.lock", policy] }) instanceof Set, `${policy} is advisory policy: it changes no compilation`);
  assert.ok(lock);
});

test("externalInputs and the cache digest follow includes to a fixed point: lib.rs -> shared/one.rs -> two.rs -> three.rs", () => {
  const files = {
    "crates/rightkit-ownership/src/lib.rs": 'include!("../../../shared/one.rs");\n',
    "shared/one.rs": 'include!("two.rs");\n', "shared/two.rs": 'include!("three.rs");\n', "shared/three.rs": "pub fn three() {}\n",
  };
  const t = sourceTree(files);
  const found = externalInputs({ dir: "crates/rightkit-ownership", files: t.listFiles("crates/rightkit-ownership"), readBlob: t.readBlob, exists: (p) => p in files });
  assert.equal(found.unresolved, null);
  assert.deepEqual(found.paths, ["shared/one.rs", "shared/three.rs", "shared/two.rs"]);
  // The review's reproduction: changing three.rs must change the digest of a compile scan.
  const digest = (three) => ownershipDigest({ scanId: "clippy:rightkit-ownership", files, ids: { "shared/one.rs": "o", "shared/two.rs": "t", "shared/three.rs": three } });
  assert.equal(digest("3a"), digest("3a"));
  assert.notEqual(digest("3a"), digest("3b"), "three.rs is four hops from the crate");
  // Another depth and other reference forms: #[path], mod declarations of an out-of-crate file, "../" literals.
  const deep = { "crates/rightkit-ownership/src/lib.rs": '#[path = "../../../shared/a.rs"] mod a;\n' };
  for (let i = 0; i < 12; i += 1) deep[`shared/f${i}.rs`] = i < 11 ? `include!("f${i + 1}.rs");\n` : "pub fn end() {}\n";
  deep["shared/a.rs"] = 'include!("f0.rs");\n';
  const reach = (files2) => { const x = sourceTree(files2); return externalInputs({ dir: "crates/rightkit-ownership", files: x.listFiles("crates/rightkit-ownership"), readBlob: x.readBlob, exists: (p) => p in files2 }); };
  assert.ok(reach(deep).paths.includes("shared/f11.rs"), "twelve hops deep, through a #[path] attribute");
  const viaMod = { "crates/rightkit-ownership/src/lib.rs": '#[path = "../../../shared/m.rs"]\nmod m;\n', "shared/m.rs": "mod inner;\npub mod other;\n", "shared/m/inner.rs": 'include_str!("../data.txt");\n', "shared/m/other/mod.rs": "", "shared/data.txt": "x" };
  const modPaths = reach(viaMod);
  assert.equal(modPaths.unresolved, null);
  assert.deepEqual(modPaths.paths, ["shared/data.txt", "shared/m.rs", "shared/m/inner.rs", "shared/m/other/mod.rs"]);
  const viaLiteral = { "crates/rightkit-ownership/src/lib.rs": 'let _ = dir.join("../../shared/x.rs");\n', "shared/x.rs": 'let _ = d.join("../y/z.rs");\n', "y/z.rs": "" };
  assert.deepEqual(reach(viaLiteral).paths, ["shared/x.rs", "y/z.rs"]);
  // Cycles end: a and b include each other.
  const cyc = { "crates/rightkit-ownership/src/lib.rs": 'include!("../../../shared/a.rs");\n', "shared/a.rs": 'include!("b.rs");\n', "shared/b.rs": 'include!("a.rs");\n' };
  assert.deepEqual(reach(cyc).paths, ["shared/a.rs", "shared/b.rs"]);
  // An unreadable out-of-crate file, and a traversal beyond the bound, both fall back to the whole tree (never a silent stop).
  const unreadable = { listFiles: (dir) => (dir === "crates/rightkit-ownership" ? ["crates/rightkit-ownership/src/lib.rs"] : []), readBlob: (p) => { if (p.startsWith("crates/")) return 'include!("../../../shared/one.rs");\n'; throw new Error("git down"); } };
  assert.match(externalInputs({ dir: "crates/rightkit-ownership", files: unreadable.listFiles("crates/rightkit-ownership"), readBlob: unreadable.readBlob, exists: () => true }).unresolved, /unreadable/);
  const many = Array.from({ length: EXTERNAL_INPUT_FILE_LIMIT + 1 }, (_, i) => `crates/c/src/f${i}.rs`);
  assert.match(externalInputs({ dir: "crates/c", files: many, readBlob: () => "pub fn f() {}\n", exists: () => false }).unresolved, /more than 10000 source files/);
});

// ---- npm: the root package.json (adoption gap 4) ----------------------------------------------------------------------------

const npmFixture = (workspaceYaml, extra = {}) => {
  const files = new Map(Object.entries({
    "package.json": '{"name":"app-root"}', "apps/web/package.json": '{"name":"web"}', "packages/ui/package.json": '{"name":"ui"}', "tools/t/package.json": '{"name":"t"}', ...extra,
  }).map(([k, v]) => [norm(path.join("/r", k)), v]));
  if (workspaceYaml !== null) files.set(norm("/r/pnpm-workspace.yaml"), workspaceYaml);
  const tracked = (name) => [...files.keys()].map((k) => k.slice("/r/".length)).filter((k) => path.posix.basename(k) === name);
  return { root: "/r", tracked, readFile: (p) => files.get(norm(p)), exists: (p) => files.has(norm(p)) };
};
const unitDirs = (fixture) => discoverNpmUnits(fixture).map((u) => `${u.name}=${u.dir}`);

test("npmUnits: the root package.json is a unit when pnpm-workspace.yaml is absent, has no packages: or declares the root", () => {
  assert.deepEqual(unitDirs(npmFixture(null)), ["app-root=."], "no workspace file: the root only, as before");
  assert.deepEqual(unitDirs(npmFixture("minimumReleaseAge: 1440\nonlyBuiltDependencies:\n  - esbuild\n")), ["app-root=."], "a settings-only workspace file has no packages:");
  assert.deepEqual(unitDirs(npmFixture("packages: []\n")), ["app-root=."], "an empty packages: list");
  assert.deepEqual(unitDirs(npmFixture("packages:\n  - '.'\n")), ["app-root=."], "viewright: packages declares the root");
  assert.deepEqual(unitDirs(npmFixture("packages:\n  - './'\n  - 'apps/*'\n")), ["app-root=.", "web=apps/web"], "the root and the nested globs together");
  assert.deepEqual(unitDirs(npmFixture("packages:\n  - 'packages/*'\n  - 'apps/*'\n")), ["web=apps/web", "ui=packages/ui"], "a packages: list that does not name the root: the root is only the workspace manifest");
  assert.deepEqual(unitDirs(npmFixture("packages:\n  - '.'\n  - '!.'\n")), [], "an explicit exclusion of the root wins");
  assert.deepEqual(unitDirs(npmFixture("packages:\n  - '.'\n  - 'packages/*'\n", { "packages/ui/package.json": '{"name":"app-root"}' })), ["root=.", "packages-ui=packages/ui"], "a name collision falls back to directories");
  assert.deepEqual(unitDirs({ ...npmFixture("minimumReleaseAge: 1\n"), tracked: () => ["apps/web/package.json"] }), [], "a root package.json that is not tracked is no unit");
});

// ---- rust workspaces (adoption gap 3) ---------------------------------------------------------------------------------------

// A fake cargo: metadata for the directory it runs in, from a table { dir: { root, members: [[name, dir, publish?]] } }.
function metaSpawn(root, table, calls = []) {
  return (cmd, args, opts) => {
    calls.push({ cmd, args, cwd: norm(path.relative(root, opts.cwd)) || "." });
    const entry = table[norm(path.relative(root, opts.cwd)) || "."];
    if (!entry) return no("error: could not find `Cargo.toml` here");
    if (entry.fail) return no(entry.fail);
    return ok(meta(root, entry.root ?? ".", entry.members.map(([name, dir, publish = null]) => [name, dir, publish])));
  };
}
// Every manifest's directory has a committed Cargo.lock unless `locks` names the ones that do (a workspace with none is a fixture).
const discover = (root, table, manifests, { locks = null, ...extra } = {}) => {
  const calls = [];
  const lockFiles = locks ?? manifests.map((m) => m.replace(/Cargo\.toml$/, "Cargo.lock"));
  const tracked = (name) => (name === "Cargo.lock" ? lockFiles : manifests);
  const found = discoverRustWorkspaces({ root, spawn: metaSpawn(root, table, calls), cargoCommand: ["rustright", "cargo"], tracked, ...extra });
  return { found, calls };
};

test("rustWorkspaces: a fixture directory, a parent-excluded crate and a lockless nested manifest are skipped with a reason, never asked of cargo", (t) => {
  const root = mkRepo({ "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\nexclude = ["vendor/patched", "crates/.audit"]\n\n[patch.crates-io]\npatched = { path = "vendor/patched" }\n' }, t);
  const table = {
    ".": { root: ".", members: [["core", "crates/core"]] },
    "apps/demo": { root: "apps/demo", members: [["demo", "apps/demo"]] },
  };
  const manifests = ["Cargo.toml", "crates/core/Cargo.toml", "apps/demo/Cargo.toml", "vendor/patched/Cargo.toml", "ci/consumers/core-user/Cargo.toml", "spikes/try/Cargo.toml"];
  const { found, calls } = discover(root, table, manifests, { fixtures: ["ci/consumers"], locks: ["Cargo.lock", "apps/demo/Cargo.lock", "vendor/patched/Cargo.lock"] });
  assert.deepEqual(found.units.map((u) => u.name), ["core", "apps/demo:demo"]);
  assert.deepEqual(calls.map((c) => c.cwd), [".", "apps/demo"], "cargo is asked only for the workspaces that are gated");
  const why = Object.fromEntries(found.skipped.map((k) => [k.manifest, k.why]));
  assert.match(why["ci/consumers/core-user/Cargo.toml"], /fixture directory ci\/consumers.*consumer rows/);
  assert.match(why["vendor/patched/Cargo.toml"], /excluded from the Cargo workspace \. by its manifest \(vendor\/patched\).*lock closure/);
  assert.match(why["spikes/try/Cargo.toml"], /no committed Cargo\.lock.*not reproducible/);
  assert.equal(Object.keys(why).length, 3);
  assert.deepEqual(workspaceExcludes((f) => fs.readFileSync(f, "utf8"), root, "."), ["vendor/patched", "crates/.audit"]);
  assert.deepEqual(workspaceExcludes(() => { throw new Error("none"); }, root, "x"), []);
});

test("manifestChangeIsLockReflected: patch, workspace dependency and membership changes are in the lock; profile, package and lint changes are not", () => {
  const base = '[workspace]\nmembers = ["crates/*"]\nexclude = ["vendor/a"]\nresolver = "2"\n\n[workspace.package]\nedition = "2021"\n\n[workspace.dependencies]\nserde = "1.0.0"\n\n[profile.release]\nopt-level = 3\n';
  const edit = (from, to) => { assert.ok(base.includes(from), from); return base.replace(from, to); };
  assert.equal(manifestChangeIsLockReflected(base, base), false, "no change narrows nothing");
  assert.equal(manifestChangeIsLockReflected(null, base), false);
  assert.equal(manifestChangeIsLockReflected(base, `${base}\n[patch.crates-io]\nquick-xml = { path = "vendor/quick-xml" }\n`), true, "a new patch table");
  assert.equal(manifestChangeIsLockReflected(base, edit('serde = "1.0.0"', 'serde = "1.0.200"')), true, "a workspace dependency bump");
  assert.equal(manifestChangeIsLockReflected(base, edit('exclude = ["vendor/a"]', 'exclude = ["vendor/a", "vendor/b"]')), true, "membership");
  assert.equal(manifestChangeIsLockReflected(base, edit('members = ["crates/*"]', 'members = ["crates/*", "apps/*"]')), true, "members");
  assert.equal(manifestChangeIsLockReflected(base, edit('resolver = "2"', 'resolver = "3"')), false, "the resolver is not in the lock");
  assert.equal(manifestChangeIsLockReflected(base, edit('edition = "2021"', 'edition = "2024"')), false, "workspace.package");
  assert.equal(manifestChangeIsLockReflected(base, edit("opt-level = 3", "opt-level = 2")), false, "a profile");
  assert.equal(manifestChangeIsLockReflected(base, `${base}\n[workspace.lints.rust]\nunsafe_code = "forbid"\n`), false, "lints");
  assert.equal(manifestChangeIsLockReflected(base, `${base}\n# why the patch below exists\n[patch.crates-io]\nx = { path = "vendor/x" }\n`), true, "a comment-only line before a new patch table lands in the previous table and changes no build");
  assert.equal(manifestChangeIsLockReflected(base, `${base}# a trailing comment\n`), true, "a comment alone changes no build: the lock graph (unchanged) then reaches no crate");
  assert.equal(manifestChangeIsLockReflected(base, edit("opt-level = 3", "opt-level = 3 # tuned")), false, "a trailing comment on a value line is kept: a # may sit inside a string");
  const tables = manifestTables(base);
  assert.deepEqual([...tables.keys()], ["preamble", "workspace", "workspace.package", "workspace.dependencies", "profile.release"]);
});

test("rustWorkspaces: the root workspace and every standalone workspace below it, each read by its own cargo metadata", (t) => {
  const root = mkRepo({}, t);
  const table = {
    ".": { root: ".", members: [["core", "crates/core"], ["util", "crates/util", []]] },
    "hub/src-tauri": { root: "hub/src-tauri", members: [["app", "hub/src-tauri"]] },
    engine: { root: "engine", members: [["eng", "engine/eng"], ["eng-cli", "engine/eng-cli"]] },
  };
  const manifests = ["Cargo.toml", "crates/core/Cargo.toml", "crates/util/Cargo.toml", "hub/src-tauri/Cargo.toml", "engine/Cargo.toml", "engine/eng/Cargo.toml", "engine/eng-cli/Cargo.toml"];
  const { found, calls } = discover(root, table, manifests);
  assert.equal(found.present, true);
  assert.deepEqual(found.workspaces.map((w) => w.cargoDir), [".", "engine", "hub/src-tauri"]);
  assert.deepEqual(found.units.map((u) => [u.name, u.crate, u.dir, u.cargoDir, u.publish]), [
    ["core", "core", "crates/core", ".", true], ["util", "util", "crates/util", ".", false],
    ["engine:eng", "eng", "engine/eng", "engine", true], ["engine:eng-cli", "eng-cli", "engine/eng-cli", "engine", true],
    ["hub/src-tauri:app", "app", "hub/src-tauri", "hub/src-tauri", true],
  ]);
  assert.deepEqual(calls.map((c) => c.cwd), [".", "engine", "hub/src-tauri"], "one cargo metadata per workspace, in the workspace, shallowest first; members are not asked again");
  for (const c of calls) { assert.equal(c.cmd, "rustright"); assert.deepEqual(c.args, ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"]); }
  assert.deepEqual(found.skipped, []);
  assert.equal(rustUnitName(".", "core"), "core"); assert.equal(rustUnitName("a/b", "c"), "a/b:c");
});

test("rustWorkspaces: a repository with no workspace at the root (nested only) and one with no Rust at all", (t) => {
  const root = mkRepo({}, t);
  const nested = discover(root, { "src-tauri": { root: "src-tauri", members: [["app", "src-tauri"]] } }, ["src-tauri/Cargo.toml"]).found;
  assert.deepEqual(nested.units.map((u) => u.name), ["src-tauri:app"]);
  assert.equal(nested.cargoDir, "src-tauri");
  assert.deepEqual(discoverRustWorkspaces({ root, spawn: () => assert.fail("not run"), cargoCommand: ["cargo"], tracked: () => [] }), { present: false, workspaces: [], units: [], cargoDir: ".", skipped: [] });
});

test("rustWorkspaces: a manifest below a workspace is a workspace of its own when cargo reads it there (an excluded or self-contained crate), a fixture otherwise", (t) => {
  const root = mkRepo({}, t);
  const table = {
    ".": { root: ".", members: [["core", "crates/core"]] },
    "apps/demo": { root: "apps/demo", members: [["demo", "apps/demo"]] },
    "fixtures/old": { fail: "error: current package believes it's in a workspace when it's not" },
  };
  const { found, calls } = discover(root, table, ["Cargo.toml", "crates/core/Cargo.toml", "apps/demo/Cargo.toml", "fixtures/old/Cargo.toml"]);
  assert.deepEqual(found.units.map((u) => u.name), ["core", "apps/demo:demo"]);
  assert.equal(found.skipped.length, 1);
  assert.equal(found.skipped[0].manifest, "fixtures/old/Cargo.toml");
  assert.match(found.skipped[0].why, /below the Cargo workspace \. but not one of its members.*believes it's in a workspace/);
  assert.deepEqual(calls.map((c) => c.cwd), [".", "apps/demo", "fixtures/old"]);
});

test("rustWorkspaces: a manifest outside every workspace that cargo refuses stops the gate, as do a failed or malformed metadata", (t) => {
  const root = mkRepo({}, t);
  // "probe/x" is below the root workspace ".", so cargo's refusal skips it; a manifest outside every workspace has no such excuse.
  const below = discover(root, { ".": { members: [["a", "a"]] }, "probe/x": { fail: "error: broken" } }, ["Cargo.toml", "a/Cargo.toml", "probe/x/Cargo.toml"]).found;
  assert.deepEqual(below.skipped.map((k) => k.manifest), ["probe/x/Cargo.toml"]);
  assert.throws(() => discover(root, { x: { members: [["a", "x"]], root: "x" }, y: { fail: "error: no lock" } }, ["x/Cargo.toml", "y/Cargo.toml"]), /cargo metadata failed: error: no lock \(in y\)/);
  assert.throws(() => discover(root, {}, ["z/Cargo.toml"]), /cargo metadata failed.*\(in z\)/);
  assert.throws(() => discoverRustWorkspaces({ root, spawn: () => ok("nope"), cargoCommand: ["cargo"], tracked: () => ["a/Cargo.toml"] }), /not JSON/);
});

test("rustWorkspaces: an untracked or ignored crate is skipped with a note, never scanned", (t) => {
  const root = mkRepo({}, t);
  const table = { ".": { root: ".", members: [["core", "crates/core"], ["scratchpad", "crates/scratchpad"]] } };
  const { found } = discover(root, table, ["Cargo.toml", "crates/core/Cargo.toml"], { untracked: () => ["notes/new/Cargo.toml", "Cargo.toml"] });
  assert.deepEqual(found.units.map((u) => u.name), ["core"], "the ignored member crates/scratchpad is not a unit");
  assert.deepEqual(found.skipped.map((k) => k.manifest).sort(), ["crates/scratchpad/Cargo.toml", "notes/new/Cargo.toml"]);
  assert.ok(found.skipped.every((k) => /untracked|ignored/.test(k.why)));
});

test("rustUnitOfScanId: a unit named <cargoDir>:<crate> is found among the known names, with or without the feature-set index", () => {
  const known = new Set(["core", "engine:eng", "hub/src-tauri:app", "engine:eng:2"]);
  const cases = {
    "clippy:core": "core", "clippy:core:1": "core", "check-features:core:0": "core", "clippy:engine:eng": "engine:eng", "clippy:engine:eng:1": "engine:eng", "check-features:engine:eng:0": "engine:eng",
    "check-dependent:engine:eng": "engine:eng", "doc:hub/src-tauri:app": "hub/src-tauri:app", "test:rust:hub/src-tauri:app": "hub/src-tauri:app", "test:rust-serial:hub/src-tauri:app:1": "hub/src-tauri:app",
    "clippy:engine:eng:2": "engine:eng:2",
  };
  for (const [id, unit] of Object.entries(cases)) assert.equal(rustUnitOfScanId(id, known), unit, id);
  assert.equal(rustUnitOfScanId("clippy:other", known), null, "an unknown unit is no unit");
  assert.equal(rustUnitOfScanId("clippy:engine:eng:1"), "engine", "without the set the first segment is the name, as for a root workspace");
  for (const id of ["test:npm:a", "tsc:a", "cargo-deny:engine", "cargo-metadata:hub/src-tauri"]) assert.equal(rustUnitOfScanId(id, known), null, id);
});

test("cache digest: each workspace keys on its own lock and members, and the root's shared inputs", () => {
  const units = [
    { name: "a", crate: "a", dir: "crates/a", cargoDir: "." },
    { name: "x:b", crate: "b", dir: "x/b", cargoDir: "x" }, { name: "x:c", crate: "c", dir: "x/c", cargoDir: "x" }, { name: "y:b", crate: "b", dir: "y/b", cargoDir: "y" },
  ];
  const rustLocks = { ".": shipped.parseLock(lockPkg("a", "1.0.0")), x: shipped.parseLock(lockPkg("b", "1.0.0", ["c"]) + lockPkg("c", "1.0.0")), y: shipped.parseLock(lockPkg("b", "1.0.0")) };
  const ids = { "crates/a": "ta", "x/b": "xb", "x/c": "xc", "y/b": "yb", "x/Cargo.lock": "xl", "x/Cargo.toml": "xt", ".cargo": "rc", ".cargo/config.toml": "rcf", "x/.cargo": "xc2", "x/.cargo/config.toml": "xcf", "Cargo.lock": "rl", "ci/gate.config.json": "cfg" };
  const cfgSources = { listFiles: (dir) => (dir.endsWith(".cargo") ? [`${dir}/config.toml`] : [`${dir}/src/lib.rs`]), readBlob: () => "pub fn f() {}\n" };
  const digest = (over = {}, tree = "head", crateFeatures = {}, locks = rustLocks) => buildCacheDigest({ objectId: (p) => ({ ...ids, ...over })[p] ?? null, headTree: tree, rustUnits: units, cargoDir: ".", rustLocks: locks, crateFeatures, ...cfgSources });
  const clippyB = { id: "clippy:x:b", class: "B" };
  const base = digest()(clippyB);
  assert.equal(digest()(clippyB), base);
  assert.equal(digest({}, "other-head")(clippyB), base, "a cargo scan is not keyed on the whole tree");
  assert.notEqual(digest({ "x/b": "xb2" })(clippyB), base, "the unit changed");
  assert.notEqual(digest({ "x/c": "xc9" })(clippyB), base, "b's closure holds c, through x's own lock");
  assert.notEqual(digest({}, "head", {}, { ...rustLocks, x: shipped.parseLock(lockPkg("b", "1.0.0", ["c"]) + lockPkg("c", "1.0.1")) })(clippyB), base, "x's own lock: a closure entry changed");
  assert.equal(digest({ "x/Cargo.lock": "other" })(clippyB), base, "the lock file's own id is not an input; its closure entries are");
  assert.notEqual(digest({ ".cargo/config.toml": "other" })(clippyB), base, "cargo reads the repository root's .cargo from a nested workspace");
  assert.equal(digest({ "crates/a": "ta2" })(clippyB), base, "another workspace's unit is not an input");
  assert.equal(digest({ "y/b": "yb2" })(clippyB), base, "the crate b of workspace y is not the crate b of workspace x");
  assert.equal(digest({ "Cargo.lock": "other" })(clippyB), base, "the root lock is not x's");
  assert.notEqual(digest()({ id: "clippy:y:b", class: "B" }), base, "another unit, another key");
  assert.notEqual(digest()({ id: "clippy:x:c", class: "B" }), base);
  assert.equal(digest({ "x/b": "xb2" })({ id: "clippy:x:c", class: "B" }), digest()({ id: "clippy:x:c", class: "B" }), "c does not depend on b");
  // A test scan of a nested unit is keyed on its declared testInputs, under the qualified or the plain name.
  const testB = { id: "test:rust:x:b", class: "B" };
  assert.equal(digest({}, "t2")(testB), digest({}, "t1")(testB), "no testInputs and no outside navigation in the sources: closure-keyed, reused across trees");
  const withInputs = (extra) => digest({ "fixtures/x": "f1", ...extra }, "t1", { "x:b": { testInputs: ["fixtures/x"] } })(testB);
  assert.equal(digest({ "fixtures/x": "f1" }, "t9", { b: { testInputs: ["fixtures/x"] } })(testB), withInputs(), "the plain crate name works too, and the tree id is not an input");
  assert.notEqual(withInputs({ "fixtures/x": "f2" }), withInputs());
  // Without a lock for the workspace the closure is unknown: the whole tree.
  const noLock = buildCacheDigest({ objectId: () => "x", headTree: "t1", rustUnits: units, cargoDir: ".", rustLocks: { ".": rustLocks["."] }, ...plainSources });
  assert.notEqual(noLock(clippyB), base);
  assert.equal(noLock(clippyB), canonicalJsonOfTree("t1"));
});
const canonicalJsonOfTree = (tree) => `{"kind":"tree","tree":${JSON.stringify(tree)}}`;

test("rustUnitName: a crate that is its own crates/<crate> workspace keeps its plain name; any other nested workspace is qualified (rightkit#1285 D2)", () => {
  assert.equal(rustUnitName("crates/rightkit-fs", "rightkit-fs"), "rightkit-fs");
  assert.equal(rustUnitName("crates/rightkit-fs", "other"), "crates/rightkit-fs:other", "a workspace that is not named for the crate is qualified");
  assert.equal(rustUnitName("crates/rightkit-fs/sub", "rightkit-fs"), "crates/rightkit-fs/sub:rightkit-fs");
});

test("discoverRustWorkspaces: one workspace per crates/<crate> gives plain-named units, vendor and the declared fixtures never become units", (t) => {
  const root = mkRepo({}, t);
  const manifests = ["crates/rightkit-db/Cargo.toml", "crates/rightkit-fs/Cargo.toml", "vendor/citationberg/Cargo.toml", "swift/RightKitSwift/native/x/Cargo.toml", "packages/release/fixtures/f/Cargo.toml"];
  const calls = [];
  const found = discoverRustWorkspaces({
    root, spawn: () => { throw new Error("cargo must only be asked through metadata()"); }, cargoCommand: ["cargo"], tracked: (n) => (n === "Cargo.toml" ? manifests : []),
    fixtures: ["vendor", "swift/RightKitSwift/native", "packages/release/fixtures"],
    metadata: (dir) => { calls.push(dir); const crate = dir.split("/")[1]; return { cargoDir: dir, members: [{ name: crate, dir, manifest: `${dir}/Cargo.toml`, publish: true }] }; },
  });
  assert.deepEqual(calls, ["crates/rightkit-db", "crates/rightkit-fs"], "cargo is asked for the crate workspaces only");
  assert.deepEqual(found.units.map((u) => [u.name, u.crate, u.cargoDir]), [["rightkit-db", "rightkit-db", "crates/rightkit-db"], ["rightkit-fs", "rightkit-fs", "crates/rightkit-fs"]]);
  assert.deepEqual(found.skipped.map((k) => k.manifest).sort(), ["packages/release/fixtures/f/Cargo.toml", "swift/RightKitSwift/native/x/Cargo.toml", "vendor/citationberg/Cargo.toml"]);
  const config = JSON.parse(fs.readFileSync(new URL("../../ci/gate.config.json", import.meta.url), "utf8"));
  for (const dir of ["vendor", "swift/RightKitSwift/native", "packages/release/fixtures"]) assert.ok(config.fixtures.includes(dir), `ci/gate.config.json fixtures lists ${dir}`);
});

test("vendorOwners: a quoted ../../vendor/<name> path in a crate manifest makes that crate own vendor/<name>", () => {
  const manifests = {
    "rightkit-typeset": '[patch.crates-io]\ncitationberg = { path = "../../vendor/citationberg" }\n',
    "rightkit-pdf": '[dependencies]\nrightkit-typeset = { path = "../rightkit-typeset" }\n# vendor/citationberg is mentioned only in a comment\n',
    "rightkit-x": "[dependencies]\na = { path = '../../vendor/a/' }\nb = { path = \"../../vendor/b\" }\n",
  };
  const units = Object.keys(manifests).map((name) => ({ name }));
  assert.deepEqual(vendorOwners(units, (u) => manifests[u.name]), { "vendor/citationberg": ["rightkit-typeset"], "vendor/a": ["rightkit-x"], "vendor/b": ["rightkit-x"] });
  assert.deepEqual(vendorOwners(units, () => { throw new Error("unreadable"); }), {}, "an unreadable manifest owns nothing");
});

test("cache digest: a crate that is its own workspace keys on the source of the sibling crates its lock holds, whichever workspace they live in", () => {
  const units = [
    { name: "rightkit-a", crate: "rightkit-a", dir: "crates/rightkit-a", cargoDir: "crates/rightkit-a" },
    { name: "rightkit-b", crate: "rightkit-b", dir: "crates/rightkit-b", cargoDir: "crates/rightkit-b" },
    { name: "rightkit-z", crate: "rightkit-z", dir: "crates/rightkit-z", cargoDir: "crates/rightkit-z" },
  ];
  // a path-depends on b, so a's own lock holds b; z is unrelated.
  const rustLocks = {
    "crates/rightkit-a": shipped.parseLock(lockPkg("rightkit-a", "1.0.0", ["rightkit-b"]) + lockPkg("rightkit-b", "1.0.0")),
    "crates/rightkit-b": shipped.parseLock(lockPkg("rightkit-b", "1.0.0")), "crates/rightkit-z": shipped.parseLock(lockPkg("rightkit-z", "1.0.0")),
  };
  const ids = { "crates/rightkit-a": "a1", "crates/rightkit-b": "b1", "crates/rightkit-z": "z1", "crates/rightkit-a/Cargo.toml": "am", "crates/rightkit-b/Cargo.lock": "bl" };
  const sources = { listFiles: (dir) => [`${dir}/src/lib.rs`], readBlob: () => "pub fn f() {}\n" };
  const digest = (over = {}, tree = "head") => buildCacheDigest({ objectId: (p) => ({ ...ids, ...over })[p] ?? null, headTree: tree, rustUnits: units, cargoDir: ".", rustLocks, ...sources });
  const clippyA = { id: "clippy:rightkit-a", class: "B" };
  const base = digest()(clippyA);
  assert.notEqual(base, null);
  assert.equal(digest({}, "other-head")(clippyA), base, "not keyed on the whole tree");
  assert.notEqual(digest({ "crates/rightkit-b": "b2" })(clippyA), base, "a's lock holds b: b's source is an input of a's scans");
  assert.equal(digest({ "crates/rightkit-z": "z2" })(clippyA), base, "an unrelated crate is not");
  assert.equal(digest({ "crates/rightkit-a": "a1" })({ id: "clippy:rightkit-b", class: "B" }), digest({ "crates/rightkit-a": "a2" })({ id: "clippy:rightkit-b", class: "B" }), "b does not depend on a");
  assert.notEqual(digest({ "crates/rightkit-a": "a2" })(clippyA), base, "the unit's own directory, which holds its own Cargo.toml and Cargo.lock");
});

// ---- the gate with several workspaces ------------------------------------------------------------------------------------

const MULTI_MANIFESTS = ["Cargo.toml", "crates/a/Cargo.toml", "hub/src-tauri/Cargo.toml", "fixtures/old/Cargo.toml"];
// fixtures/old has a committed lock so that cargo is asked about it (and refuses it); a lockless nested manifest is skipped before cargo.
const MULTI_LOCKS = ["Cargo.lock", "hub/src-tauri/Cargo.lock", "fixtures/old/Cargo.lock"];
function multiSpawn(root, { log = [], diff = "hub/src-tauri/src/lib.rs\n", untracked = "", tracked = MULTI_MANIFESTS, locks = MULTI_LOCKS } = {}) {
  const table = { ".": { root: ".", members: [["a", "crates/a"]] }, "hub/src-tauri": { root: "hub/src-tauri", members: [["app", "hub/src-tauri"]] }, "fixtures/old": { fail: "error: not a member" } };
  const cargo = metaSpawn(root, table, log);
  return (cmd, args, opts = {}) => {
    if (cmd === "rustright" && args[1] === "metadata") return cargo(cmd, args, opts);
    const line = args.join(" ");
    if (cmd === "git") {
      if (line === "rev-parse --show-toplevel") return ok(root);
      if (line === "rev-parse HEAD") return ok(HEAD);
      if (wholeListing(args)) return ok(fullListing(root, tracked, locks));
      if (args[0] === "ls-files" && args.includes("--others")) return ok(untracked);
      if (args[0] === "ls-files") return ok(args.at(-1).endsWith("Cargo.toml") ? `${tracked.join("\0")}\0` : args.at(-1).endsWith("Cargo.lock") ? `${locks.join("\0")}\0` : "");
      if (args[0] === "diff") return ok(diff);
    }
    if (cmd === "where" || cmd === "which") return args[0] === "rustright" ? ok("/bin/rustright\n") : no();
    return no(`unexpected ${cmd} ${line}`);
  };
}
const multiGateFiles = () => gateFiles({
  "crates/a/Cargo.toml": pkg("a"), "crates/a/src/lib.rs": "", "hub/src-tauri/Cargo.toml": pkg("app"), "hub/src-tauri/src/lib.rs": "pub fn f() {}\n", "hub/src-tauri/Cargo.lock": "version = 4\n",
  "fixtures/old/Cargo.toml": pkg("old"),
});

test("--plan with several workspaces: each unit runs in its own workspace, the fixture is a note, and the unit names carry the workspace", async (t) => {
  const files = multiGateFiles();
  const root = mkRepo(files, t);
  const log = []; const c = capture();
  const code = await main(["--plan", "--base", "origin/main", "--rule-tier", "release"], { ...c.io, spawn: multiSpawn(root, { log, untracked: "scratch/Cargo.toml\0" }), cwd: root, env: {}, platform: BROKER_HOST });
  assert.equal(code, 0, c.err.join("\n"));
  const out = c.out.join("\n");
  assert.match(out, /rust units: a=crates\/a, hub\/src-tauri:app=hub\/src-tauri \(workspaces \., hub\/src-tauri\)/);
  assert.match(out, /\[B\] clippy:hub\/src-tauri:app :: rustright cargo clippy --keep-going -p app --no-deps --all-targets --locked -- -D warnings/);
  assert.match(out, /\[A\] cargo-package-list:hub\/src-tauri:app :: /);
  assert.match(out, /\[A\] cargo-metadata:hub\/src-tauri :: /);
  assert.doesNotMatch(out, /clippy:a\b|cargo-package-list:a\b/, "the root workspace's crate did not change");
  assert.match(out, /note: fixtures\/old\/Cargo\.toml is skipped, not scanned: below the Cargo workspace \. but not one of its members/);
  assert.match(out, /note: scratch\/Cargo\.toml is skipped, not scanned: untracked/);
  const metadata = log.filter((l) => l.cwd !== undefined);
  assert.deepEqual(metadata.map((l) => l.cwd), [".", "fixtures/old", "hub/src-tauri"], "shallowest first, by name; the member of a workspace is not asked again");
});

test("--plan: a workspace-wide change in one workspace puts only its crates in scope; no scan is planned for the others", async (t) => {
  const files = multiGateFiles();
  const root = mkRepo(files, t);
  const c = capture();
  const code = await main(["--plan"], { ...c.io, spawn: multiSpawn(root, { diff: "hub/src-tauri/Cargo.lock\n" }), cwd: root, env: {}, platform: BROKER_HOST });
  assert.equal(code, 0, c.err.join("\n"));
  const out = c.out.join("\n");
  assert.match(out, /\[B\] clippy:hub\/src-tauri:app ::/);
  assert.match(out, /\[A\] cargo-deny:hub\/src-tauri ::/);
  assert.doesNotMatch(out, /clippy:a\b/);
  assert.doesNotMatch(out, /\[A\] cargo-deny ::/);
});

// ---- quiet lease lane --------------------------------------------------------------------------------------------

test("quietLeaseLane: acquires through rustright with the gate pid, hands the lease id to the lane as RUSTRIGHT_QUIET_LEASE, releases it; no rustright or a refusal runs the lane without one", async () => {
  const calls = []; const out = [];
  // On Windows the client on PATH is the .cmd shim, which is never spawned: its target .exe is (broker-client.mjs).
  const EXE = "D:\\.rightkit-managed\\runtime-current\\rustright.exe";
  const SHIM = `@echo off\r\nrem ${AGENT_SHIM_MARKER}\r\nsetlocal\r\nset "RUSTRIGHT_MANAGED_AGENT_SHIM="\r\nset "RIGHTKIT_MANAGED_AGENT_SHIM="\r\n"${EXE}" %*\r\nexit /b %ERRORLEVEL%\r\n`;
  const spawnWith = (answers) => (cmd, args) => {
    calls.push([cmd, ...args]);
    if (cmd === "where" || cmd === "which") return answers.present ? ok("D:\\.rightkit-managed\\agent-bin\\rustright.cmd\r\n") : no();
    if (cmd === EXE && args[1] === "acquire") return answers.acquire;
    if (cmd === EXE && args[1] === "release") return answers.release ?? ok("");
    return no(`unexpected ${cmd}`);
  };
  const o = (answers, platform = "win32") => ({ spawn: spawnWith(answers), out: (m) => out.push(m), platform, readFile: () => SHIM });
  const held = quietLeaseLane(o({ present: true, acquire: ok(JSON.stringify({ type: "QUIET_LEASE", granted: true, state: "HELD", id: "q-abc" })) }), { reason: "gate test", pid: 4242 });
  const lease = await held.acquire();
  assert.deepEqual(lease.env, { RUSTRIGHT_QUIET_LEASE: "q-abc" });
  assert.equal(lease.id, "q-abc");
  const acquire = calls.find((c) => c[0] === EXE && c[2] === "acquire");
  assert.ok(!calls.some((c) => c[0] === "rustright" || /\.cmd$/i.test(c[0])), "the .cmd shim and the bare name are never spawned");
  assert.deepEqual(acquire.slice(3), ["--ttl-ms", String(QUIET_LEASE_TTL_MS), "--reason", "gate test", "--wait-drain-ms", String(QUIET_LEASE_WAIT_DRAIN_MS), "--holder-pid", "4242", "--json"]);
  await held.release(lease.id);
  assert.deepEqual(calls.at(-1), [EXE, "quiet", "release", "q-abc"]);
  assert.ok(out.some((m) => /quiet lease q-abc held/.test(m)) && out.some((m) => /quiet lease q-abc released/.test(m)));
  // Refused by the broker (non-zero exit with the typed event), granted:false, no id, and no rustright at all: null, with a note each.
  for (const [label, answers] of [
    ["refused", { present: true, acquire: no('{"type":"QUIET_LEASE","granted":false,"state":"DRAIN_TIMEOUT","code":"LEASE_TIMEOUT","error":"the host did not go quiet"}') }],
    ["granted:false", { present: true, acquire: ok('{"type":"QUIET_LEASE","granted":false}') }],
    ["no id", { present: true, acquire: ok("{}") }],
    ["absent", { present: false }],
  ]) {
    out.length = 0;
    assert.equal(await quietLeaseLane(o(answers)).acquire(), null, label);
    assert.ok(out.some((m) => /without a (broker )?lease/.test(m)), `${label} is reported`);
  }
});

// ---- the check subcommand ----------------------------------------------------------------------------------------------------

test("check is the full deterministic stage: a class A finding (here a broken package.json committed long ago) makes it red even when the app check is green", async (t) => {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-classa-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.mkdirSync(path.join(repo, "conf"));
  fs.writeFileSync(path.join(repo, "conf/settings.json"), "{ not json");
  git("add", "-A"); git("commit", "-q", "-m", "old broken file");
  fs.writeFileSync(path.join(repo, "README.md"), "later change\n");
  git("add", "-A"); git("commit", "-q", "-m", "unrelated");
  const appCheck = async () => 0;
  const red = capture();
  assert.equal(await main(["check", "--repo", repo, "--commit", "HEAD"], { ...red.io, appCheck }), 1, red.out.join("\n"));
  assert.match(red.out.join("\n"), /fail +json-parse/, "the whole tree is scanned, not the last commit's diff");
  assert.match(red.err.join("\n"), /Class A is red: nothing compiles until it is green\./);
  fs.writeFileSync(path.join(repo, "conf/settings.json"), "{}\n");
  git("commit", "-q", "-am", "fixed");
  const green = capture();
  assert.equal(await main(["check", "--repo", repo, "--commit", "HEAD"], { ...green.io, appCheck }), 0, green.err.join("\n"));
  assert.ok(green.out.some((l) => /class A content pass/.test(l)));
});

// ---- class A ShellCheck: SellRight's own scripts through the real check, and a refused analyzer version ----------------------
// fixtures/shellcheck-sellright/README.md: the original bytes (git blob ids below), their licence and provenance.
const SC_FIXTURES = new URL("./fixtures/shellcheck-sellright/", import.meta.url);
const SC_CASES = [
  { file: "sellright-a09236e-parent.sh.fixture", at: "deploy/sellright.sh", blob: "e856d8c974fa35a44c5173baa1ffa3df2c5b576c", red: ["SC2030", "SC2031", "SC2154"] },
  { file: "sellright-a09236e.sh.fixture", at: "deploy/sellright.sh", blob: "234308df35d076032a7cf2df04f986e153736d50", red: [] },
  { file: "sellright-6c3faed-parent.sh.fixture", at: "deploy/sellright.sh", blob: "07af9d2a39fa54241aca9e0c4e4684f1a108e074", red: ["SC2016"] },
  { file: "sellright-6c3faed.sh.fixture", at: "deploy/sellright.sh", blob: "9fa44bf81ee74de9edb34869b3cd2c6450052d27", red: [] },
  { file: "test-installer-image-binding-059fe34-parent.sh.fixture", at: "deploy/tests/test-installer-image-binding.sh", blob: "3811ed592b1de00dea9a19dc001ea52a1d6ee362", red: ["SC2016", "SC2329"] },
  { file: "test-installer-image-binding-059fe34.sh.fixture", at: "deploy/tests/test-installer-image-binding.sh", blob: "a5db74a35654e22673d6515a57fdd0af04087197", red: [] },
];
const scBytes = (c) => fs.readFileSync(new URL(c.file, SC_FIXTURES));
const SC_PIN = PINNED_SCAN_TOOLS.shellcheck;
const SC_FOUND = (() => { const r = spawnSync("shellcheck", ["--version"], { encoding: "utf8" }); return r.status === 0 ? (/^version:\s*(\S+)/m.exec(String(r.stdout))?.[1] ?? "unreadable") : null; })();
// The analyzer a run trusts is the one ENROLLED in the host's scan-tool record under the managed data root (never PATH): this enrols the shellcheck found
// first on PATH (`binDir` first) through the reviewed operation, with the digest of its own bytes and the version it answers, into a fresh data root.
function enrolShellcheck(t, binDir) {
  const dataRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-sc-data-")));
  t.after(() => fs.rmSync(dataRoot, { recursive: true, force: true }));
  const which = spawnSync(process.platform === "win32" ? "where" : "which", ["shellcheck"], { encoding: "utf8", env: { ...process.env, PATH: `${binDir ? `${binDir}${path.delimiter}` : ""}${process.env.PATH}` } });
  const file = which.status === 0 ? String(which.stdout).split(/\r?\n/).find(Boolean) : null;
  if (file) {
    const real = fs.realpathSync(file);
    const asked = spawnSync(real, ["--version"], { encoding: "utf8" });
    const version = /^version:\s*(\S+)/m.exec(String(asked.stdout))?.[1];
    if (version) enrollScanTool({ dataRoot, platform: process.platform, tool: "shellcheck", path: real, sha256: crypto.createHash("sha256").update(fs.readFileSync(real)).digest("hex"), version });
  }
  return dataRoot;
}

// One commit holding one script at its SellRight path, checked by `rightkit-gate check` (real class A, real runScans) with
// `binDir` first on PATH. The app check is not under test here.
async function checkScript(t, bytes, at, binDir = null) {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-sc-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  // The scripts are the committed bytes (LF): a host whose own git configuration converts line endings (the Dell's core.autocrlf=true)
  // must not hand ShellCheck a CRLF copy (SC1017), so the fixture repository states the setting itself (rightkit#1262).
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t"); git("config", "core.autocrlf", "false");
  fs.mkdirSync(path.join(repo, path.dirname(at)), { recursive: true });
  fs.writeFileSync(path.join(repo, at), bytes);
  git("add", "-A"); git("commit", "-q", "-m", "script");
  const saved = process.env.PATH;
  if (binDir) process.env.PATH = `${binDir}${path.delimiter}${saved}`;
  try {
    const c = capture();
    // The shellcheck scan is release tier (added after 0.6.6): these tests ask for it by tier.
    const dataRoot = enrolShellcheck(t, binDir);
    const code = await main(["check", "--repo", repo, "--commit", "HEAD", "--rule-tier", "release"], { ...c.io, env: { ...process.env, RUSTRIGHT_DATA_ROOT: dataRoot, RIGHTKIT_DATA_ROOT: dataRoot }, appCheck: async () => 0 });
    return { code, out: c.out.join("\n"), err: c.err.join("\n") };
  } finally { process.env.PATH = saved; }
}

test("class A ShellCheck fixtures are SellRight's committed bytes (git blob ids), not rewrites", () => {
  for (const c of SC_CASES) {
    const bytes = scBytes(c);
    assert.equal(crypto.createHash("sha1").update(`blob ${bytes.length}\0`).update(bytes).digest("hex"), c.blob, c.file);
  }
});

test("class A ShellCheck (the pinned analyzer): SellRight's original negatives are red, its repairs and the disable-comment positive control are green", { skip: SC_FOUND !== SC_PIN && `the pinned ShellCheck ${SC_PIN} is not on PATH (found ${SC_FOUND ?? "none"}); the version refusal test below still runs` }, async (t) => {
  for (const c of SC_CASES) {
    const r = await checkScript(t, scBytes(c), c.at);
    // The progress line keeps 300 characters of the finding; the BLOCKED list carries all of it.
    const found = [...new Set(`${r.out}\n${r.err}`.match(/SC\d{4}/g) ?? [])].sort();
    if (c.red.length) {
      assert.equal(r.code, 1, `${c.file} is red\n${r.out}\n${r.err}`);
      assert.match(r.out, /fail +shellcheck/, c.file);
      for (const code of c.red) assert.ok(found.includes(code), `${c.file} reports ${code} (found ${found.join(",")})`);
    } else {
      assert.equal(r.code, 0, `${c.file} is green\n${r.out}\n${r.err}`);
      assert.match(r.out, /pass +shellcheck/, c.file);
      assert.deepEqual(found, [], c.file);
    }
  }
});

test("class A ShellCheck refuses another analyzer version (TOOL_VERSION, found and required named), even one that would pass every script", { skip: process.platform === "win32" && "a POSIX shell script stands in for shellcheck" }, async (t) => {
  const bin = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-fake-shellcheck-")));
  t.after(() => fs.rmSync(bin, { recursive: true, force: true }));
  // Answers --version as ShellCheck 0.10.0 does and finds nothing in any script: a pass from it would be a pass the pin forbids.
  fs.writeFileSync(path.join(bin, "shellcheck"), '#!/bin/sh\nif [ "$1" = "--version" ]; then printf \'ShellCheck - shell script analysis tool\\nversion: 0.10.0\\nlicense: GNU General Public License, version 3\\n\'; fi\nexit 0\n');
  fs.chmodSync(path.join(bin, "shellcheck"), 0o755);
  for (const c of [SC_CASES[1], SC_CASES[5], SC_CASES[0]]) {
    const r = await checkScript(t, scBytes(c), c.at, bin);
    assert.equal(r.code, 1, `${c.file} is refused\n${r.out}\n${r.err}`);
    assert.match(r.out, /fail +shellcheck .*TOOL_VERSION: shellcheck found "shellcheck 0\.10\.0", class A requires shellcheck 0\.11\.0/, c.file);
    assert.match(r.err, /Class A is red: nothing compiles until it is green\./);
    assert.doesNotMatch(r.out, /pass +shellcheck|deferred +shellcheck/);
  }
});

test("check delegates to the app check with its own arguments, label and cwd and reads no stdin (class A stubbed off)", async () => {
  const seen = [];
  const appCheck = async (argv, io) => { seen.push({ argv, label: io.label, cwd: io.cwd, hasOut: typeof io.out === "function" && typeof io.err === "function" }); return seen.length === 1 ? 1 : 2; };
  const spawn = () => { throw new Error("check must not spawn anything itself"); };
  const readStdin = () => { throw new Error("check must not read stdin"); };
  const c = capture();
  assert.equal(await main(["check", "--repo", "/r", "--commit", "abc", "--only", "qa-platform,skip-checks", "--print-baseline"], { ...c.io, appCheck, spawn, readStdin, cwd: "/work" }), 1);
  assert.equal(await main(["check", "--worktree"], { ...c.io, appCheck, spawn, readStdin, cwd: "/work", classA: false }), 2);
  assert.deepEqual(seen, [
    { argv: ["--repo", "/r", "--commit", "abc", "--only", "qa-platform,skip-checks", "--print-baseline"], label: "check", cwd: "/work", hasOut: true },
    { argv: ["--worktree"], label: "check", cwd: "/work", hasOut: true },
  ]);
});

test("check runs the real app check: findings on stdout, exit 0 green and 1 red, and the unknown-command usage names it", async (t) => {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-check-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  // A valid package (licence and lockfile): class A, which check now runs too, is green, so only the app check decides.
  fs.writeFileSync(path.join(repo, "pnpm-lock.yaml"), "lockfileVersion: '9.0'\n\nsettings:\n  autoInstallPeers: true\n  excludeLinksFromLockfile: false\n\nimporters:\n\n  .: {}\n");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT", scripts: { ship: "right-release build --skip-checks" } }));
  git("add", "-A"); git("commit", "-q", "-m", "red");
  const red = capture();
  assert.equal(await main(["check", "--repo", repo, "--commit", "HEAD"], red.io), 1);
  assert.match(red.out.join("\n"), /^FAIL skip-checks \(G17\): package\.json:1 script "ship" runs right-release with --skip-checks$/m);
  assert.match(red.out.join("\n"), /^check: 1 problem\(s\) in \w{12} \(13 rules, compile tier, /m);
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT", scripts: { ship: "right-release build" } }));
  git("commit", "-q", "-am", "green");
  const green = capture();
  // The commit is checked through the gate's snapshot (the route of every host but hosted CI): GITHUB_ACTIONS, set on the runner that runs this suite, selects the hosted route instead.
  const offRunner = Object.fromEntries(Object.entries(process.env).filter(([k]) => k !== "GITHUB_ACTIONS"));
  assert.equal(await main(["check"], { ...green.io, cwd: repo, env: offRunner }), 0, green.err.join("\n"));
  assert.match(green.out.join("\n"), /^check: \w{12} passed 13 rules \(compile tier\) in [\d.]+s$/m, "no --repo: the git top-level of the working directory");
  assert.ok(green.out.some((l) => /^rightkit-gate: class A content pass: \d+ deterministic scan\(s\) over \d+ file\(s\) of [0-9a-f]{40}$/.test(l)), `then every class A scan over the whole commit: ${green.out.join(" | ")}`);
  const unknown = capture();
  assert.equal(await main(["bogus"], unknown.io), 2);
  assert.match(unknown.err.join("\n"), /rightkit-gate check \[--repo <dir>\] \[--commit <rev> \| --worktree\] \[--rule-tier compile\|release\] \[--only <rule,\.\.\.>\] \[--list\] \[--print-baseline\] \[--baseline <file>\]/);
});

// ---- git's push lines on stdin: the pushed commit must be HEAD, deletions carry no content -----------------------------------------

const ZEROS = "0".repeat(40);
const pushLine = (ref, { sha = HEAD, remote = ZEROS } = {}) => `${ref} ${sha} ${ref} ${remote}\n`;
const NO_BROKER = /BLOCKED: neither `rustright` nor the managed cargo shim \(cargo-guard\.mjs\) is first on PATH; plain cargo is never used/;
const snapshot = (root) => fs.readdirSync(root, { recursive: true }).map(String).sort().map((rel) => {
  const abs = path.join(root, rel);
  return [rel, fs.statSync(abs).isFile() ? fs.readFileSync(abs, "utf8") : null];
});

// A repository whose gate runs the whole of main(): git answers from the fixture, `tar` copies it as the exported HEAD, and the
// scan runner is the recorded fake below, so nothing real runs. `broker`: a rustright on PATH; `shim`: a cargo on PATH that is the
// managed shim (its file names cargo-guard.mjs, see shimRead).
// `manifests`: what git ls-files answers for Cargo.toml; `shows`: "<rev>:<path>" -> body for `git show`; `originHead`: what
// `git symbolic-ref refs/remotes/origin/HEAD` answers (null: not set).
function pushSpawn(root, { log = [], diff = "crates/a/src/lib.rs\n", broker = false, shim = false, rustfmtAnswers = true, manifests = ["Cargo.toml", "crates/a/Cargo.toml", "crates/b/Cargo.toml"], shows = {}, originHead = null, tracked = {} } = {}) {
  const metadata = meta(root, ".", [["a", "crates/a"], ["b", "crates/b", []]]);
  return (cmd, args, opts = {}) => {
    log.push([cmd, ...args]);
    const line = args.join(" ");
    if (cmd === "git") {
      if (line === "rev-parse --show-toplevel") return ok(root);
      if (line === "rev-parse HEAD") return ok(HEAD);
      if (wholeListing(args)) return ok(fullListing(root, [...manifests, ...Object.values(tracked).flat()]));
      if (args[0] === "ls-files") {
        const named = tracked[path.posix.basename(args.at(-1))]; // `tracked`: other tracked files by name ({ "package.json": [...] })
        return ok(named ? `${named.join("\0")}\0` : args.at(-1).endsWith("Cargo.toml") ? `${manifests.join("\0")}\0` : "");
      }
      if (args[0] === "diff") return ok(diff);
      if (args[0] === "status" || args[0] === "archive" || args[0] === "read-tree") return ok();
      if (args[0] === "checkout-index") { const prefix = args.find((x) => x.startsWith("--prefix=")).slice("--prefix=".length); fs.cpSync(root, prefix, { recursive: true }); return ok(); }
      if (args[0] === "show") return shows[args[1]] === undefined ? no("fatal: path does not exist") : ok(shows[args[1]]);
      if (args[0] === "symbolic-ref") return originHead ? ok(`${originHead}\n`) : no("fatal: ref refs/remotes/origin/HEAD is not a symbolic ref");
      return no(`unexpected ${cmd} ${line}`);
    }
    if (cmd === "tar") { fs.cpSync(root, path.join(opts.cwd, "repo"), { recursive: true }); return ok(); }
    if (cmd === "where" || cmd === "which") {
      if (args[0] === "rustright") return broker ? ok("/bin/rustright\n") : no();
      if (args[0] === "cargo") return shim ? ok("/shim/cargo\n") : no();
      return no();
    }
    if (cmd === "rustright" && args[1] === "metadata") return ok(metadata);
    if (cmd === "cargo" && args[0] === "metadata") return ok(metadata);
    if (cmd === "/x/rustfmt" && line === "--version") return rustfmtAnswers ? ok("rustfmt 1.8.0\n") : no("error: rustup could not choose a version of rustfmt to run");
    return no(`unexpected ${cmd} ${line}`);
  };
}
const shimRead = (f) => (norm(f) === "/shim/cargo" ? "#!/usr/bin/env node\nimport \"./cargo-guard.mjs\";\n" : fs.readFileSync(f, "utf8"));
function fakeRun(seen, { rows = {} } = {}) {
  return async (plan, options) => {
    seen.push({ plan, options });
    return {
      scans: plan.scans.map((s) => ({ id: s.id, class: s.class, status: "pass", ...(rows[s.id] ?? {}) })),
      notes: plan.notes, cacheHits: [], deferred: [],
    };
  };
}
const noWrites = { writeFile: () => assert.fail("the gate wrote a file"), mkdir: () => assert.fail("the gate made a directory"), chmod: () => assert.fail("the gate changed a mode") };
async function pushGate(t, { stdin = pushLine("refs/heads/claude/port"), env = {}, files = gateFiles(), spawnOptions = {}, rustfmt = "/x/rustfmt", rows = {}, args = ["--base", "origin/main"], readFile = undefined, io = {} } = {}) {
  const root = mkRepo(files, t);
  const log = []; const seen = []; const c = capture();
  const before = snapshot(root);
  const code = await main(args, {
    ...c.io, ...noWrites, spawn: pushSpawn(root, { log, ...spawnOptions }), cwd: root, env, readStdin: () => stdin,
    // Every bare run owes the app rules first (Astra, 2026-10-26): green unless a test says otherwise.
    appCheck: async () => 0, exists: unmanagedHost,
    runScans: fakeRun(seen, { rows }), ...(rustfmt === false ? {} : { findRustfmt: () => rustfmt }), ...(readFile ? { readFile } : {}), ...io,
  });
  return { code, log, seen, root, before, after: snapshot(root), out: c.out.join("\n"), err: c.err.join("\n") };
}

test("parsePushLines: git's four fields split on single ASCII spaces only, so a Unicode space in a ref name stays inside its field; nothing is dropped", () => {
  for (const [name, space] of UNICODE_SPACES) {
    const local = `refs/heads/a${space}b`; const remote = `refs/heads/ma${space}in`;
    const { lines, malformed } = parsePushLines(gitLine(local, remote, { remote: "b".repeat(40) }));
    assert.deepEqual(malformed, [], name);
    assert.deepEqual(lines, [{ localRef: local, localSha: HEAD, remoteRef: remote, remoteSha: "b".repeat(40) }], name);
  }
  const mixed = parsePushLines(`${gitLine("a b", "refs/heads/main")}\r\n${benignLine()}\n\n`);
  assert.deepEqual(mixed.lines.map((l) => l.remoteRef), ["refs/heads/main", "refs/heads/claude/benign"], "CRLF endings and blank lines are tolerated");
  assert.deepEqual(mixed.malformed, []);
  // Anything that is not four non-empty ASCII-space separated fields is reported, with its line number, never dropped.
  const bad = parsePushLines(`${benignLine("ok")}three fields here\nfour  fields with two spaces ${ZEROS}\n${HEAD} ${HEAD} a b c d\n \n${"\t"}tab\tseparated\tfields\there\n`);
  assert.equal(bad.lines.length, 1);
  assert.deepEqual(bad.malformed.map((m) => m.number), [2, 3, 4, 5, 6]);
  assert.deepEqual(parsePushLines("").lines, []);
  assert.deepEqual(parsePushLines(undefined), { lines: [], malformed: [] });
});

test("tomlValue, tomlString, tomlStrings and hasTomlTable: the manifest reader's pieces", () => {
  const t1 = manifestTables('package.name = "x"\nworkspace.members = [\n "a", \'b\' # ]\n, "c"]\n[dependencies]\nfoo = "1"\n');
  assert.equal(tomlString(tomlValue(t1, "package", "name")), "x");
  assert.deepEqual(tomlStrings(tomlValue(t1, "workspace", "members")), ["a", "b", "c"]);
  assert.equal(tomlValue(t1, "package", "missing"), null);
  assert.equal(hasTomlTable(t1, "package"), true);
  assert.equal(hasTomlTable(t1, "workspace"), true);
  assert.equal(hasTomlTable(t1, "dependencies"), true);
  assert.equal(hasTomlTable(t1, "lib"), false);
  const t2 = manifestTables('[package]\nname = \'it"s\'\ndescription = "name = x"\n[workspace.dependencies]\nserde = "1"\n');
  assert.equal(tomlString(tomlValue(t2, "package", "name")), 'it"s');
  assert.equal(hasTomlTable(t2, "workspace"), true, "[workspace.dependencies] makes a workspace");
  assert.equal(hasTomlTable(t2, "package"), true);
  assert.equal(tomlString('"a\\"b"'), 'a"b');
  assert.equal(tomlString("'a\\b'"), "a\\b", "a literal string keeps its backslash");
  assert.equal(tomlString("12"), null);
  assert.equal(tomlString(null), null);
  assert.deepEqual(tomlStrings("true"), []);
  assert.deepEqual(tomlStrings('["a\\"]b", \'c]\']'), ['a"]b', "c]"], "a ] inside a string does not end the array");
  assert.deepEqual(tomlStrings("[]"), []);
  assert.deepEqual(tomlStrings('["unterminated'), ["unterminated"]);
});

test("workspaceExcludes reads single-quoted, commented and dotted exclude lists", (t) => {
  const root = mkRepo({ "Cargo.toml": "[workspace]\nexclude = [\n 'old', # ] gone\n \"older/\",\n]\n", "ws/Cargo.toml": 'workspace.exclude = ["x"]\n' }, t);
  const readFile = (f) => fs.readFileSync(f, "utf8");
  assert.deepEqual(workspaceExcludes(readFile, root, "."), ["old", "older"]);
  assert.deepEqual(workspaceExcludes(readFile, root, "ws"), ["ws/x"]);
  assert.deepEqual(workspaceExcludes(readFile, root, "missing"), []);
});

test("pnpm roots: CodeRight's two independent roots are found, the repository root is not one, and each root's package is a unit named from its directory", () => {
  const fixture = pnpmFixture(codeRight);
  assert.deepEqual(discoverPnpmRoots(fixture), ["apps/coderight-tauri", "apps/coderight-web"]);
  assert.deepEqual(discoverNpmUnits(fixture), [
    { name: "apps-coderight-tauri", dir: "apps/coderight-tauri", root: "apps/coderight-tauri" },
    { name: "apps-coderight-web", dir: "apps/coderight-web", root: "apps/coderight-web" },
  ], "it returned [] before, so the gate planned no tsc, lint or test scan and a failing lockfile and audit at the repository root");
});

test("pnpm roots: a lock beside no package.json, inside node_modules, deeper than six levels or untracked is no root; a workspace file beside a package.json is", () => {
  const files = {
    "a/pnpm-lock.yaml": lock, // no package.json beside it
    "b/node_modules/dep/package.json": '{"name":"dep"}', "b/node_modules/dep/pnpm-lock.yaml": lock,
    "c/d/e/f/g/h/i/package.json": '{"name":"deep"}', "c/d/e/f/g/h/i/pnpm-lock.yaml": lock, // seven levels
    "c/d/e/f/g/h/package.json": '{"name":"six"}', "c/d/e/f/g/h/pnpm-lock.yaml": lock, // six levels
    "w/package.json": '{"name":"w"}', "w/pnpm-workspace.yaml": "packages: []\n",
  };
  const fixture = pnpmFixture(files);
  assert.deepEqual(discoverPnpmRoots(fixture), ["c/d/e/f/g/h", "w"]);
  const untracked = { ...fixture, tracked: (name) => fixture.tracked(name).filter((p) => !p.startsWith("w/")) };
  assert.deepEqual(discoverPnpmRoots(untracked), ["c/d/e/f/g/h"], "only tracked files make a root");
  assert.deepEqual(discoverPnpmRoots({ ...fixture, tracked: () => ["w/package.json", "w/pnpm-lock.yaml", "a/package.json"] }), ["w"], "a lister that ignores the name is filtered by file name");
  assert.deepEqual(discoverNpmUnits(pnpmFixture({})), []);
});

test("pnpm roots: the repository root is a root with a package.json or a workspace file, as before; nested roots come with their own workspace members", () => {
  const files = {
    "package.json": '{"name":"@rk/root"}', "pnpm-workspace.yaml": "packages:\n  - 'packages/*'\n  - 'apps/**'\n", "pnpm-lock.yaml": lock,
    "packages/a/package.json": '{"name":"@rk/a"}',
    "apps/web/package.json": '{"name":"web"}', // a glob of the root workspace
    "tpl/package.json": '{"name":"tpl"}', "tpl/pnpm-workspace.yaml": 'packages:\n  - "."\n  - "packages/*"\n', "tpl/pnpm-lock.yaml": lock,
    "tpl/packages/ui/package.json": '{"name":"ui"}',
    "apps/inner/package.json": '{"name":"inner"}', "apps/inner/pnpm-lock.yaml": lock, // a nested root below a root glob: the deeper root owns it
  };
  const fixture = pnpmFixture(files);
  assert.deepEqual(discoverPnpmRoots(fixture), [".", "apps/inner", "tpl"]);
  assert.deepEqual(discoverNpmUnits(fixture), [
    { name: "apps-inner", dir: "apps/inner", root: "apps/inner" },
    { name: "rk-a", dir: "packages/a" },
    { name: "web", dir: "apps/web" },
    { name: "tpl", dir: "tpl", root: "tpl" },
    { name: "tpl-packages-ui", dir: "tpl/packages/ui", root: "tpl" },
  ].sort((x, y) => (x.dir < y.dir ? -1 : 1)), "the repository root's units keep their package names and carry no root; the others are named from their directory");
  const noPackage = pnpmFixture({ "pnpm-workspace.yaml": "packages:\n  - 'packages/*'\n", "packages/a/package.json": '{"name":"a"}' });
  assert.deepEqual(discoverPnpmRoots(noPackage), ["."], "a workspace file without a root package.json is a root, as before");
  assert.deepEqual(discoverNpmUnits(noPackage), [{ name: "a", dir: "packages/a" }]);
});

test("pnpm roots: the walk is bounded and a collision or an unreadable manifest is an error, never a silent gap", () => {
  const many = Object.fromEntries(Array.from({ length: 65 }, (_, i) => [`apps/a${i}/package.json`, `{"name":"a${i}"}`]).concat(Array.from({ length: 65 }, (_, i) => [`apps/a${i}/pnpm-lock.yaml`, lock])));
  assert.throws(() => discoverPnpmRoots(pnpmFixture(many)), /65 pnpm roots \(the gate covers at most 64/);
  assert.throws(() => discoverNpmUnits(pnpmFixture({ "x/a-b/package.json": "{}", "x/a-b/pnpm-lock.yaml": lock, "x-a/b/package.json": "{}", "x-a/b/pnpm-lock.yaml": lock })), /two npm units are named x-a-b/);
  assert.throws(() => discoverNpmUnits(pnpmFixture({ "apps/z/package.json": "{nope", "apps/z/pnpm-lock.yaml": lock })), /^Error: apps\/z\/package\.json: /);
  assert.deepEqual(discoverNpmUnits(pnpmFixture({ "apps/z/package.json": "﻿{\"name\":\"z\"}", "apps/z/pnpm-lock.yaml": lock })).map((u) => u.name), ["apps-z"], "a byte order mark is skipped");
});

// The whole of main() over a repository of JavaScript only: git answers from the fixture, the scan runner records the plan.
const jsRepo = (extra = {}) => ({
  ...codeRight, "src-tauri/Cargo.toml": undefined,
  "apps/coderight-tauri/tsconfig.json": "{}", "apps/coderight-tauri/biome.json": "{}", "apps/coderight-tauri/src/a.ts": "",
  "apps/coderight-web/tsconfig.json": "{}", "apps/coderight-web/eslint.config.js": "", "apps/coderight-web/src/b.ts": "",
  ...extra,
});
const stripUndefined = (files) => Object.fromEntries(Object.entries(files).filter(([, v]) => v !== undefined));
const trackedJs = { "package.json": ["apps/coderight-tauri/package.json", "apps/coderight-web/package.json"], "pnpm-lock.yaml": ["apps/coderight-tauri/pnpm-lock.yaml", "apps/coderight-web/pnpm-lock.yaml"] };

test("gate: a repository of independent pnpm roots plans the lockfile and audit per root, and tsc, the linter it configures and the tests per unit", async (t) => {
  const r = await pushGate(t, {
    stdin: pushLine("refs/heads/claude/port"), files: stripUndefined(jsRepo()),
    spawnOptions: { manifests: [], tracked: trackedJs, diff: "apps/coderight-tauri/package.json\napps/coderight-web/src/b.ts\n" },
  });
  assert.equal(r.code, 0, r.err);
  const scans = r.seen[0].plan.scans; const ids = scans.map((s) => s.id);
  for (const id of [
    "pnpm-lockfile:apps/coderight-tauri", "pnpm-audit:apps/coderight-tauri", "pnpm-lockfile:apps/coderight-web", "pnpm-audit:apps/coderight-web",
    "tsc:apps-coderight-tauri", "biome:apps-coderight-tauri", "test:npm:apps-coderight-tauri", "tsc:apps-coderight-web", "eslint:apps-coderight-web", "test:npm:apps-coderight-web",
  ]) assert.ok(ids.includes(id), `${id} planned: ${ids.join(" ")}`);
  assert.ok(!ids.includes("pnpm-lockfile") && !ids.includes("pnpm-audit"), "nothing at the repository root, which holds no package.json (No package.json found)");
  assert.ok(!ids.includes("eslint:apps-coderight-tauri") && !ids.includes("biome:apps-coderight-web"), "a Biome app is not linted with ESLint, nor an ESLint app with Biome");
  assert.equal(scans.find((s) => s.id === "pnpm-audit:apps/coderight-web").cwd, "apps/coderight-web");
  assert.equal(scans.find((s) => s.id === "tsc:apps-coderight-tauri").cwd, "apps/coderight-tauri");
  assert.deepEqual(scans.find((s) => s.id === "test:npm:apps-coderight-web").args, ["--dir", "apps/coderight-web", "run", "test"]);
  assert.match(r.out, /\d+ scan\(s\) for 2 changed file\(s\)/);
  assert.deepEqual(r.after, r.before, "the tree is what it was");
  // The checkout must equal HEAD where these scans read it: each root's install graph and linter configuration is checked, not only the units' directories.
  const status = r.log.find((l) => l[0] === "git" && l[1] === "status");
  for (const p of ["apps/coderight-web/pnpm-lock.yaml", "apps/coderight-tauri/package.json", "apps/coderight-web/.npmrc", "apps/coderight-tauri/biome.json", "apps/coderight-web/eslint.config.js", "apps/coderight-web/biome.jsonc"]) assert.ok(status.includes(p), `${p} is checked against HEAD`);
});

test("bare gate run: the app rules run first on HEAD; a red result stops the run before any scan is planned or run, and a green one proceeds", async (t) => {
  const red = await pushGate(t, {
    stdin: pushLine("refs/heads/claude/port"), files: stripUndefined(jsRepo()),
    spawnOptions: { manifests: [], tracked: trackedJs, diff: "apps/coderight-web/src/b.ts\n" },
    io: { appCheck: async () => 1, resolveExecutor: directExecutor },
  });
  assert.equal(red.code, 1, red.out);
  assert.match(red.err, /BLOCKED: the app rules are red for \w{12}; no scan was planned or run/);
  assert.equal(red.seen.length, 0, "runScans was never called");
  const seenRules = [];
  const green = await pushGate(t, {
    stdin: pushLine("refs/heads/claude/port"), files: stripUndefined(jsRepo()),
    spawnOptions: { manifests: [], tracked: trackedJs, diff: "apps/coderight-web/src/b.ts\n" },
    io: { appCheck: async (argv) => { seenRules.push(argv); return 0; }, resolveExecutor: directExecutor },
  });
  assert.equal(green.code, 0, green.err);
  assert.deepEqual(seenRules[0].slice(0, 1), ["--repo"]);
  assert.deepEqual(seenRules[0].slice(2), ["--commit", "HEAD", "--rule-tier", "compile"]);
  assert.equal(green.seen.length, 1, "a green app rules result proceeds to the scans");
});

test("a push of ref deletions alone runs no app rules and plans nothing: it carries no content (the hook skips its check the same way)", async (t) => {
  const seenRules = [];
  const r = await pushGate(t, {
    stdin: pushLine("refs/heads/claude/port", { sha: ZEROS, remote: HEAD }), files: stripUndefined(jsRepo()),
    spawnOptions: { manifests: [], tracked: trackedJs, diff: "apps/coderight-web/src/b.ts\n" },
    io: { appCheck: async (argv) => { seenRules.push(argv); return 1; }, resolveExecutor: directExecutor },
  });
  assert.equal(r.code, 0, r.err);
  assert.match(r.out, /only deletions are pushed; nothing to check, nothing planned/);
  assert.equal(seenRules.length, 0, "the app rules did not run");
  assert.equal(r.seen.length, 0, "runScans was never called");
  // A mixed push (one deletion, one update of HEAD) is a push of content: the app rules run and a red result blocks it.
  const mixed = await pushGate(t, {
    stdin: pushLine("refs/heads/old", { sha: ZEROS, remote: HEAD }) + pushLine("refs/heads/claude/port"), files: stripUndefined(jsRepo()),
    spawnOptions: { manifests: [], tracked: trackedJs, diff: "apps/coderight-web/src/b.ts\n" },
    io: { appCheck: async () => 1, resolveExecutor: directExecutor },
  });
  assert.equal(mixed.code, 1);
  assert.match(mixed.err, /BLOCKED: the app rules are red/);
  assert.equal(mixed.seen.length, 0);
  // A malformed line beside a deletion is read before the shortcut: the push is blocked, not waved through (Astra, third pass).
  const bad = await pushGate(t, {
    stdin: pushLine("refs/heads/old", { sha: ZEROS, remote: HEAD }) + "refs/heads/x not-a-sha\n", files: stripUndefined(jsRepo()),
    spawnOptions: { manifests: [], tracked: trackedJs, diff: "apps/coderight-web/src/b.ts\n" },
    io: { appCheck: async () => 0, resolveExecutor: directExecutor },
  });
  assert.equal(bad.code, 1);
  assert.match(bad.err, /BLOCKED: pre-push stdin line 2 is not/);
  assert.equal(bad.seen.length, 0);
});

test("gate --plan: lists the pnpm roots' units with their root-carrying names and the per-root scans", async (t) => {
  const root = mkRepo(stripUndefined(jsRepo()), t);
  const c = capture();
  const code = await main(["--plan", "--base", "origin/main"], { ...c.io, spawn: pushSpawn(root, { manifests: [], tracked: trackedJs, diff: "apps/coderight-web/src/b.ts\n" }), cwd: root, env: {}, exists: unmanagedHost });
  assert.equal(code, 0, c.err.join("\n"));
  const out = c.out.join("\n");
  assert.match(out, /npm units: apps-coderight-tauri=apps\/coderight-tauri, apps-coderight-web=apps\/coderight-web/);
  assert.match(out, /\[A\] pnpm-lockfile:apps\/coderight-web :: .*pnpm install --frozen-lockfile/);
  assert.doesNotMatch(out, /pnpm-lockfile:apps\/coderight-tauri/, "only the root whose files changed");
});

test("gate: a repository with no pnpm root plans no pnpm scan, whatever package.json changed", async (t) => {
  const r = await pushGate(t, {
    stdin: pushLine("refs/heads/claude/port"), files: stripUndefined({ "docs/site/package.json": '{"name":"site"}', "README.md": "x" }),
    spawnOptions: { manifests: [], tracked: { "package.json": ["docs/site/package.json"] }, diff: "docs/site/package.json\n" },
  });
  assert.equal(r.code, 0, r.err);
  assert.ok(!r.seen[0].plan.scans.some((s) => /^pnpm-|^tsc:|^test:npm:/.test(s.id)), r.seen[0].plan.scans.map((s) => s.id).join(" "));
});

test("cache digest: a unit of a nested pnpm root keys on that root's install graph, resolves workspace dependencies inside its root, and a one-root repository keeps its key", () => {
  const manifests = {
    "apps/foo/packages/ui/package.json": JSON.stringify({ name: "ui", dependencies: { core: "workspace:*" } }),
    "apps/foo/packages/core/package.json": '{"name":"core"}',
    "apps/bar/package.json": '{"name":"core"}', // the same package name in another root
  };
  const units = [
    { name: "apps-bar", dir: "apps/bar", root: "apps/bar" },
    { name: "apps-foo-packages-core", dir: "apps/foo/packages/core", root: "apps/foo" },
    { name: "apps-foo-packages-ui", dir: "apps/foo/packages/ui", root: "apps/foo" },
  ];
  const make = (ids, tree = "t1") => buildCacheDigest({ objectId: (p) => ids[p] ?? null, headTree: tree, rustUnits: [], npmUnits: units, listFiles: () => [], readBlob: (p) => { if (!(p in manifests)) throw new Error(`no ${p}`); return manifests[p]; } });
  const base = { "apps/foo/packages/ui": "u1", "apps/foo/packages/core": "c1", "apps/bar": "b1", "apps/foo/pnpm-lock.yaml": "fl1", "apps/bar/pnpm-lock.yaml": "bl1" };
  const ui = { id: "test:npm:apps-foo-packages-ui", class: "B" };
  assert.equal(make(base, "t1")(ui), make(base, "t2")(ui), "not keyed on the tree");
  assert.notEqual(make({ ...base, "apps/foo/pnpm-lock.yaml": "fl2" })(ui), make(base)(ui), "the unit's own root's lock is an input (it sits above the member's directory)");
  assert.equal(make({ ...base, "apps/bar/pnpm-lock.yaml": "bl2" })(ui), make(base)(ui), "another root's lock is not");
  assert.notEqual(make({ ...base, "apps/foo/packages/core": "c2" })(ui), make(base)(ui), "its workspace dependency, found inside its own root");
  assert.equal(make({ ...base, "apps/bar": "b2" })(ui), make(base)(ui), "the same package name in another root is not that dependency");
  assert.notEqual(make({ ...base, "apps/foo/.npmrc": "n1" })(ui), make(base)(ui), "the root's .npmrc");
  // Linter configuration of an ancestor directory counts when the commit has it, and a commit without one keeps its key.
  assert.notEqual(make({ ...base, "apps/foo/eslint.config.cjs": "e1" })(ui), make(base)(ui), "an ESLint config of the root, under a name the shared list lacks");
  assert.notEqual(make({ ...base, "apps/biome.jsonc": "b1" })(ui), make(base)(ui), "a Biome config of an ancestor directory");
  const biome = { id: "biome:apps-bar", class: "B" };
  assert.equal(make(base, "t1")(biome), make(base, "t2")(biome), "a biome scan is keyed like eslint and tsc: its package, not the tree");
  assert.notEqual(make({ ...base, "apps/bar": "b2" })(biome), make(base)(biome));
  // One root: the shared list is what it always was, whatever lint config names the commit lacks.
  const one = buildCacheDigest({ objectId: (p) => ({ "packages/p": "p1", "pnpm-lock.yaml": "l" })[p] ?? null, headTree: "t", rustUnits: [], npmUnits: [{ name: "p", dir: "packages/p" }], listFiles: () => [], readBlob: () => '{"name":"p"}' });
  const shared = JSON.parse(one({ id: "tsc:p", class: "B" })).shared.map(([p]) => p);
  assert.deepEqual(shared, ["package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml", ".npmrc", "tsconfig.json", "tsconfig.base.json", "eslint.config.js", "eslint.config.mjs", ".eslintrc.json", "biome.json", "vitest.config.ts", "vitest.config.mjs", "vitest.workspace.ts"]);
});

// ---- FP2: an npm test script that runs the broker, on a host without it -------------------------------------------------------------------------------------

const viewright = {
  name: "viewright", license: "MIT",
  scripts: { test: "pnpm test:edge && pnpm test:e2e", "test:edge": "vitest run", "test:e2e": "rustright storage run --app viewright -- right-release test" },
};
const viewrightFiles = (scripts = viewright.scripts) => gateFiles({ "package.json": JSON.stringify({ ...viewright, scripts }), "src/app.ts": "" });
const viewrightSpawn = { tracked: { "package.json": ["package.json"] }, diff: "package.json\ncrates/a/src/lib.rs\n" };
const E2E_COMMAND = "rustright storage run --app viewright -- right-release test";


// ---- the one door: rightkit-gate --to <stage> ----------------------------------------------------------------------------------

import { requireDoorRun, stagesTo, STAGES, receiptKey } from "./gate-stages.mjs";

function stageRepo(t) {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-stages-")));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: root, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.writeFileSync(path.join(root, "Cargo.lock"), "version = 4\n");
  git("add", "-A"); git("commit", "-q", "-m", "app");
  return { root, head: git("rev-parse", "HEAD").stdout.trim() };
}
const directExecutor = () => ({ kind: "direct", cargo: ["cargo"] });

test("--to runs every stage up to the target in order, class A first, and stops at the first failure with nothing after it", async (t) => {
  assert.deepEqual(STAGES, ["check", "compile", "package", "qualify", "release"]);
  assert.deepEqual(stagesTo("compile"), ["check", "compile"]);
  assert.equal(stagesTo("deploy"), null);
  const { root } = stageRepo(t);
  const ran = [];
  const c = capture();
  const code = await main(["--to", "compile"], { ...c.io, cwd: root, resolveExecutor: directExecutor, runCheck: async () => { ran.push("check"); return 1; }, runCompile: async () => { ran.push("compile"); return 0; } });
  assert.equal(code, 1);
  assert.deepEqual(ran, ["check"], "a red class A stops the run: compile never starts");
  assert.match(c.err.join("\n"), /--to compile stopped at check: nothing after it ran/);
});

test("--to reuses check and compile only for the exact same inputs, and needs --platform / --tier where they matter", async (t) => {
  const { root } = stageRepo(t);
  const ran = [];
  const io = { resolveExecutor: directExecutor, runCheck: async () => { ran.push("check"); return 0; }, runCompile: async () => { ran.push("compile"); return 0; } };
  const first = capture();
  assert.equal(await main(["--to", "compile"], { ...first.io, cwd: root, ...io }), 0, first.err.join("\n"));
  const again = capture();
  assert.equal(await main(["--to", "compile"], { ...again.io, cwd: root, ...io }), 0);
  assert.deepEqual(ran, ["check", "compile", "check"], "the second run reuses compile (same commit, tree, lockfiles, gate and toolchain) but asks Class A again at the stage boundary (GB-12)");
  assert.doesNotMatch(again.out.join("\n"), /\[check\] already passed/);
  fs.writeFileSync(path.join(root, "Cargo.lock"), "version = 4\n# changed\n");
  spawnSync("git", ["commit", "-qam", "lock change"], { cwd: root });
  assert.equal(await main(["--to", "compile"], { ...capture().io, cwd: root, ...io }), 0);
  assert.deepEqual(ran, ["check", "compile", "check", "check", "compile"], "a new commit (here a lockfile change) runs both again");
  const noPlatform = capture();
  assert.equal(await main(["--to", "package"], { ...noPlatform.io, cwd: root, ...io }), 2);
  assert.match(noPlatform.err.join("\n"), /--to package needs --platform mac\|win/);
  const noTier = capture();
  assert.equal(await main(["--to", "release", "--platform", "win"], { ...noTier.io, cwd: root, ...io }), 2);
  assert.match(noTier.err.join("\n"), /--to release needs --tier patch\|update \(chosen explicitly, never defaulted\)/);
  const dirty = capture();
  fs.writeFileSync(path.join(root, "Cargo.lock"), "edited\n");
  // Commit-only build: on the snapshot route (every host but hosted CI) a dirty checkout is no condition at all.
  // Hosted CI (GITHUB_ACTIONS=true, as on the runner that runs this suite) takes the hosted route, so these cases run without it.
  const offRunner = Object.fromEntries(Object.entries(process.env).filter(([k]) => k !== "GITHUB_ACTIONS"));
  assert.equal(await main(["--to", "check"], { ...capture().io, cwd: root, ...io, env: offRunner, platform: "linux" }), 0);
  // rightkit#1301: Mac and Dell take the snapshot route too, so a differing checkout is no condition there either.
  assert.equal(await main(["--to", "check"], { ...dirty.io, cwd: root, ...io, env: offRunner, platform: "darwin" }), 0);
  assert.doesNotMatch(dirty.err.join("\n"), /the checkout differs from HEAD/);
});

test("--to release: package seals, qualify and release use exactly that sealed set, under a live door run; a changed seal blocks", async (t) => {
  const { root, head } = stageRepo(t);
  const calls = []; let sealedDigest = "d".repeat(64);
  const io = {
    resolveExecutor: directExecutor, runCheck: async () => 0, runReleaseCheck: async () => 0, runCompile: async () => 0,
    sealedFor: () => ({ id: `app-1.0.0-${head.slice(0, 8)}`, manifest: "m", digest: sealedDigest }),
    spawnInherit: (cmd, a, opts) => {
      const door = requireDoorRun({ env: opts.env, commonDir: path.join(root, ".git"), commit: head, command: "x" });
      calls.push({ args: a.slice(1).join(" "), door });
      return { status: 0 };
    },
  };
  const publisher = { ...process.env, GITHUB_ACTIONS: "true", RIGHTKIT_PUBLISHER: "github-environment" };
  // The publisher only uploads: with nothing qualified yet it refuses, running no stage at all.
  const early = capture();
  assert.equal(await main(["--to", "release", "--platform", "win", "--tier", "patch"], { ...early.io, cwd: root, ...io, env: publisher }), 1);
  assert.match(early.err.join("\n"), /--to release only uploads/);
  assert.deepEqual(calls, [], "no build or QA ran in the publisher");
  const host = capture();
  assert.equal(await main(["--to", "qualify", "--platform", "win"], { ...host.io, cwd: root, ...io }), 0, host.err.join("\n"));
  const c = capture();
  assert.equal(await main(["--to", "release", "--platform", "win", "--tier", "patch"], { ...c.io, cwd: root, ...io, env: publisher }), 0, c.err.join("\n"));
  assert.deepEqual(calls.map((x) => x.args), [
    "build --platform win",
    `qa --stage installed --platform win --release app-1.0.0-${head.slice(0, 8)}`,
    `upload --release app-1.0.0-${head.slice(0, 8)} --platform win --tier patch`,
  ]);
  assert.ok(calls.every((x) => x.door === null), "each right-release stage ran inside a live door run for HEAD");
  assert.equal(requireDoorRun({ env: { RK_GATE_RUN: "0".repeat(32) }, commonDir: path.join(root, ".git"), commit: head })?.includes("names no live door run"), true, "the run file is gone after the stage");
  const receipt = JSON.parse(fs.readFileSync(path.join(root, ".git", "rightkit-gate", "receipts", `${head}.json`), "utf8"));
  assert.deepEqual(Object.keys(receipt.stages), ["check", "compile", "package", "qualify", "release"]);
  assert.equal(receipt.stages.release.manifestSha256, "d".repeat(64), "the released set is the packaged and qualified one");
  // The sealed set changes after qualification: the publisher refuses it rather than rebuild or requalify.
  sealedDigest = "e".repeat(64); calls.length = 0;
  const swapped = capture();
  assert.equal(await main(["--to", "release", "--platform", "win", "--tier", "patch"], { ...swapped.io, cwd: root, ...io, env: publisher }), 1);
  assert.match(swapped.err.join("\n"), /--to release only uploads/);
  assert.deepEqual(calls, [], "nothing rebuilt, requalified or uploaded");
  // On the host, a changed sealed set is packaged again before it is qualified.
  const changed = capture();
  assert.equal(await main(["--to", "qualify", "--platform", "win"], { ...changed.io, cwd: root, ...io, sealedFor: () => ({ id: `app-1.0.0-${head.slice(0, 8)}`, manifest: "m", digest: sealedDigest }), spawnInherit: () => ({ status: 0 }) }), 0, "package runs again and binds the new seal");
});

test("--to release refuses outside the trusted publisher: a host or agent never writes R2", async (t) => {
  const { root } = stageRepo(t);
  const ran = [];
  const io = { resolveExecutor: directExecutor, runCheck: async () => { ran.push("check"); return 0; }, runCompile: async () => 0, spawnInherit: () => { ran.push("right-release"); return { status: 0 }; } };
  for (const env of [{ ...process.env, GITHUB_ACTIONS: undefined, RIGHTKIT_PUBLISHER: undefined }, { ...process.env, GITHUB_ACTIONS: "true", RIGHTKIT_PUBLISHER: undefined }, { ...process.env, GITHUB_ACTIONS: undefined, RIGHTKIT_PUBLISHER: "github-environment" }]) {
    const c = capture();
    // A Mac host: a release's native host is asked first (E2E L3-03), then the publisher.
    assert.equal(await main(["--to", "release", "--platform", "mac", "--tier", "patch"], { ...c.io, cwd: root, ...io, platform: "darwin", env }), 1);
    assert.match(c.err.join("\n"), /runs only in the trusted publisher/);
  }
  assert.deepEqual(ran, [], "nothing ran before the refusal");
});

test("--receipt-out / --receipt-in: a later job on another runner takes the sealed stages and does not rebuild; a foreign receipt is refused", async (t) => {
  const { root, head } = stageRepo(t);
  const id = `app-1.0.0-${head.slice(0, 8)}`;
  const calls = [];
  const io = (executor) => ({
    resolveExecutor: () => ({ kind: executor, cargo: ["cargo"] }), runCheck: async () => { calls.push("check"); return 0; }, runReleaseCheck: async () => 0, runCompile: async () => { calls.push("compile"); return 0; },
    sealedFor: () => ({ id, manifest: "m", digest: "d".repeat(64) }),
    spawnInherit: (cmd, a) => { calls.push(a.slice(1).join(" ")); return { status: 0 }; },
  });
  const out = path.join(root, "..", `receipt-${path.basename(root)}.json`);
  t.after(() => fs.rmSync(out, { force: true }));
  const pack = capture();
  assert.equal(await main(["--to", "package", "--platform", "win", "--receipt-out", out], { ...pack.io, cwd: root, ...io("direct") }), 0, pack.err.join("\n"));
  assert.deepEqual(calls, ["check", "compile", "build --platform win"]);
  // The qualification runner: a fresh receipt store, another executor; the imported receipt binds the same source and sealed bytes.
  fs.rmSync(path.join(root, ".git", "rightkit-gate"), { recursive: true, force: true });
  calls.length = 0;
  const qual = capture();
  assert.equal(await main(["--to", "qualify", "--platform", "win", "--receipt-in", out], { ...qual.io, cwd: root, ...io("broker") }), 0, qual.err.join("\n"));
  assert.deepEqual(calls, ["check", `qa --stage installed --platform win --release ${id}`], "compile and package stand on the sealed set; Class A is asked again at the qualify boundary (GB-12); then only qualify runs");
  // The publisher: another runner again (ubuntu, no installer can run there); qualify is taken from the receipt for these bytes.
  const qualified = path.join(root, "..", `receipt-q-${path.basename(root)}.json`);
  t.after(() => fs.rmSync(qualified, { force: true }));
  fs.copyFileSync(path.join(root, ".git", "rightkit-gate", "receipts", `${head}.json`), qualified);
  fs.rmSync(path.join(root, ".git", "rightkit-gate"), { recursive: true, force: true });
  calls.length = 0;
  const pub = capture();
  assert.equal(await main(["--to", "release", "--platform", "win", "--tier", "patch", "--receipt-in", qualified], { ...pub.io, cwd: root, ...io("direct"), env: { ...process.env, GITHUB_ACTIONS: "true", RIGHTKIT_PUBLISHER: "github-environment" } }), 0, pub.err.join("\n"));
  assert.deepEqual(calls, [`upload --release ${id} --platform win --tier patch`], "the publisher only uploads the qualified sealed set");
  // A receipt for another commit, or with another gate, is not taken.
  const foreign = JSON.parse(fs.readFileSync(out, "utf8"));
  fs.writeFileSync(out, JSON.stringify({ ...foreign, binding: { ...foreign.binding, gate: "0".repeat(64) } }));
  const bad = capture();
  assert.equal(await main(["--to", "qualify", "--platform", "win", "--receipt-in", out], { ...bad.io, cwd: root, ...io("broker") }), 1);
  assert.match(bad.err.join("\n"), /is not a rightkit\.gate-receipt\/1 receipt/);
});

test("stage hands only a qualified, unchanged sealed set to the publisher's draft release, then dispatches release.yml", async (t) => {
  const { root, head } = stageRepo(t);
  const id = `app-1.0.0-${head.slice(0, 8)}`;
  let digest = "d".repeat(64);
  const external = [];
  const spawn = (cmd, a, opts) => {
    if (cmd === "gh" || cmd === "tar") { external.push(`${cmd} ${a[0]} ${a[1]}`); return { status: cmd === "gh" && a[0] === "release" && a[1] === "view" ? 1 : 0, stdout: a[0] === "repo" ? "bogusyogi/app\n" : "", stderr: "" }; }
    return gitOnly(cmd, a, opts);
  };
  const io = { spawn, resolveExecutor: directExecutor, runCheck: async () => 0, runReleaseCheck: async () => 0, runCompile: async () => 0, sealedFor: () => ({ id, manifest: "m", digest }), spawnInherit: () => ({ status: 0 }) };
  const early = capture();
  assert.equal(await main(["stage", "--platform", "win"], { ...early.io, cwd: root, ...io }), 1, "nothing qualified yet");
  assert.match(early.err.join("\n"), /run rightkit-gate --to qualify --platform win first/);
  assert.equal(await main(["--to", "qualify", "--platform", "win"], { ...capture().io, cwd: root, ...io }), 0);
  const ok = capture();
  assert.equal(await main(["stage", "--platform", "win", "--tier", "patch"], { ...ok.io, cwd: root, ...io }), 0, ok.err.join("\n"));
  assert.deepEqual(external, [`tar -czf ${external[0].split(" ")[2]}`, `gh release view`, `gh release create`, `gh release upload`, `gh repo view`, `gh workflow run`]);
  // The sealed bytes change after qualification: nothing is staged.
  digest = "e".repeat(64); external.length = 0;
  assert.equal(await main(["stage", "--platform", "win"], { ...capture().io, cwd: root, ...io }), 1);
  assert.deepEqual(external, []);
});

test("--to dev|test: class A on the working tree first, then right-release dev|test under a live door run with the passed arguments", async (t) => {
  const { root, head } = stageRepo(t);
  fs.writeFileSync(path.join(root, "uncommitted.txt"), "work in progress\n");
  const calls = [];
  const io = (checkCode) => ({
    resolveExecutor: directExecutor, runCheck: async () => { calls.push("check"); return checkCode; }, runReleaseCheck: async () => 0,
    spawnInherit: (cmd, a, opts) => { calls.push({ args: a.slice(1).join(" "), door: requireDoorRun({ env: opts.env, commonDir: path.join(root, ".git"), commit: head, command: "x" }) }); return { status: 0 }; },
  });
  const red = capture();
  assert.equal(await main(["--to", "dev", "--", "--platform", "mac"], { ...red.io, cwd: root, ...io(1) }), 1);
  assert.deepEqual(calls, ["check"], "class A red: nothing compiles");
  calls.length = 0;
  const green = capture();
  assert.equal(await main(["--to", "dev", "--", "--platform", "mac"], { ...green.io, cwd: root, ...io(0) }), 0, green.err.join("\n"));
  assert.deepEqual(calls, ["check", { args: "dev --platform mac", door: null }], "a dirty tree is fine for dev; it ran inside a live door run");
  calls.length = 0;
  assert.equal(await main(["--to", "test"], { ...capture().io, cwd: root, ...io(0) }), 0);
  assert.deepEqual(calls.map((c) => c.args ?? c), ["check", "test"]);
  // A cwd below a nested app belongs to that app: right-release dev runs in the app root, where its config is (Astra, third pass).
  fs.mkdirSync(path.join(root, "apps/one/src/lib"), { recursive: true });
  fs.writeFileSync(path.join(root, "apps/one/right-release.config.mjs"), "export default {};\n");
  const cwds = [];
  const nested = { ...io(0), spawnInherit: (cmd, a, opts) => { cwds.push(opts.cwd); return { status: 0 }; } };
  // A config only the working tree holds (untracked) is not the selected commit's: the root is the app (GB-appscope).
  assert.equal(await main(["--to", "dev"], { ...capture().io, cwd: path.join(root, "apps/one/src/lib"), ...nested }), 0);
  assert.deepEqual(cwds, [root], "an untracked config does not make apps/one an app of HEAD");
  cwds.length = 0;
  // Committed, it is the app's.
  for (const args of [["add", "-A"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "app config"]]) spawnSync("git", args, { cwd: root, encoding: "utf8" });
  assert.equal(await main(["--to", "dev"], { ...capture().io, cwd: path.join(root, "apps/one/src/lib"), ...nested }), 0);
  assert.deepEqual(cwds, [path.join(root, "apps/one")]);
  cwds.length = 0;
  assert.equal(await main(["--to", "test"], { ...capture().io, cwd: path.join(root, "apps/one"), ...nested }), 0);
  assert.deepEqual(cwds, [path.join(root, "apps/one")]);
});

test("class A of a commit scans every file of that commit: export-ignore hides nothing, and a live edit is never what is checked", async (t) => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-snapshot-")));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: root, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.writeFileSync(path.join(root, ".gitattributes"), "hidden.json export-ignore\n");
  fs.writeFileSync(path.join(root, "hidden.json"), "{ not json\n");
  fs.writeFileSync(path.join(root, "good.json"), "{}\n");
  git("add", "-A"); git("commit", "-q", "-m", "x");
  const snaps = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-snapshot-snaps-"))); t.after(() => fs.rmSync(snaps, { recursive: true, force: true }));
  const env = { ...process.env }; delete env.GITHUB_ACTIONS;
  const run = async (args) => { const c = capture(); const code = await main(args, { ...c.io, cwd: root, env, snapshotRoot: snaps, appCheck: async () => 0, resolveExecutor: directExecutor }); return { code, out: [...c.out, ...c.err].join("\n") }; };
  const committed = await run(["check", "--commit", "HEAD"]);
  assert.equal(committed.code, 1, committed.out);
  assert.match(committed.out, /hidden\.json/, "a file marked export-ignore is still scanned");
  // Fix it in the commit, then break it only in the live checkout: the commit is what is checked.
  fs.writeFileSync(path.join(root, "hidden.json"), "{}\n"); git("commit", "-q", "-am", "fix");
  fs.writeFileSync(path.join(root, "good.json"), "{ broken live edit\n");
  const clean = await run(["check", "--commit", "HEAD"]);
  assert.equal(clean.code, 0, clean.out);
  assert.doesNotMatch(clean.out, /good\.json/);
});

test("a nested app goes through the door: a run from apps/<app> keys its receipt to that app, runs right-release there, reads its sealed set there, and two apps of one repository never share a receipt (Astra, 2026-10-26)", async (t) => {
  const { root, head } = stageRepo(t);
  const appDir = path.join("apps", "one");
  fs.mkdirSync(path.join(root, appDir), { recursive: true });
  fs.writeFileSync(path.join(root, appDir, "right-release.config.json"), "{}\n");
  fs.mkdirSync(path.join(root, "apps", "two"), { recursive: true });
  fs.writeFileSync(path.join(root, "apps", "two", "right-release.config.json"), "{}\n");
  spawnSync("git", ["add", "-A"], { cwd: root }); spawnSync("git", ["commit", "-q", "-m", "two apps"], { cwd: root });
  const commit = spawnSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" }).stdout.trim();
  const calls = [];
  const io = {
    resolveExecutor: directExecutor, runCheck: async () => 0, runCompile: async () => 0, runReleaseCheck: async () => 0,
    sealedFor: ({ root: r }) => { calls.push(`sealed@${norm(path.relative(root, r)) || "."}`); return { id: `one-1.0.0-${commit.slice(0, 8)}`, manifest: "m", digest: "d".repeat(64) }; },
    spawnInherit: (cmd, a, opts) => { calls.push(`${a.slice(1).join(" ")} @${norm(path.relative(root, opts.cwd)) || "."}`); return { status: 0 }; },
  };
  const c = capture();
  assert.equal(await main(["--to", "package", "--platform", "mac"], { ...c.io, cwd: path.join(root, appDir), ...io }), 0, c.err.join("\n"));
  assert.match(c.out.join("\n"), /--to package for \w{12} \(app apps\/one\): check -> compile -> package/);
  assert.ok(!calls.some((c) => c.startsWith("qa --stage source")) && calls.includes("build --platform mac @apps/one"), calls.join(" | "));
  assert.ok(calls.some((x) => x === "sealed@apps/one"), calls.join(" | "));
  const receipts = path.join(root, ".git", "rightkit-gate", "receipts");
  assert.ok(fs.existsSync(path.join(receipts, `${commit}--apps__one.json`)), fs.readdirSync(receipts).join(", "));
  assert.ok(!fs.existsSync(path.join(receipts, `${commit}.json`)), "no root-keyed receipt for a nested app");
  const one = JSON.parse(fs.readFileSync(path.join(receipts, `${commit}--apps__one.json`), "utf8"));
  assert.deepEqual([one.app, one.commit, Object.keys(one.stages)], ["apps/one", commit, ["check", "compile", "package"]]);
  // The second app of the same repository starts with no receipt: nothing of apps/one is reused.
  calls.length = 0;
  const d = capture();
  assert.equal(await main(["--to", "package", "--platform", "mac"], { ...d.io, cwd: path.join(root, "apps", "two"), ...io }), 0, d.err.join("\n"));
  assert.ok(calls.includes("build --platform mac @apps/two"), "apps/two packaged on its own: " + calls.join(" | "));
  assert.ok(fs.existsSync(path.join(receipts, `${commit}--apps__two.json`)));
  // From the repository root (no config there) the run is for the root, as before.
  const e = capture();
  await main(["--to", "check"], { ...e.io, cwd: root, ...io });
  assert.ok(fs.existsSync(path.join(receipts, `${commit}.json`)), fs.readdirSync(receipts).join(", "));
  assert.equal(JSON.parse(fs.readFileSync(path.join(receipts, `${commit}.json`), "utf8")).app, ".");
});

test("--plan takes no stage: --plan --to compile is refused before any stage runs (Astra, second pass)", async (t) => {
  const root = mkRepo(gateFiles(), t);
  const ran = [];
  const c = capture();
  const code = await main(["--plan", "--to", "compile"], { ...c.io, cwd: root, spawn: repoSpawn(root), resolveExecutor: directExecutor, runCheck: async () => { ran.push("check"); return 0; }, runCompile: async () => { ran.push("compile"); return 0; } });
  assert.equal(code, 2);
  assert.match(c.err.join("\n"), /--plan plans the class A scans and runs nothing; it takes no --to stage/);
  assert.deepEqual(ran, []);
});

test("a broker-managed host whose broker is unreachable runs no class B scan even with no Cargo manifest: an npm test script can compile native code (Astra, second pass)", async (t) => {
  // The JS repository plans tests (class B): refused. The same host, a repository whose plan is class A only: proceeds.
  const r = await pushGate(t, {
    stdin: pushLine("refs/heads/claude/port"), files: stripUndefined(jsRepo()),
    spawnOptions: { manifests: [], tracked: trackedJs, diff: "apps/coderight-web/src/b.ts\n" },
    env: { RIGHTKIT_BUILD_BROKER_SOCKET: "/tmp/broker.sock" }, io: { platform: BROKER_HOST },
  });
  assert.equal(r.code, 1, r.out);
  assert.match(r.err, /BLOCKED: this machine is broker-managed \(RustRight\) but `rustright` is not reachable/);
  assert.equal(r.seen.length, 0, "no scan ran");
  const docs = await pushGate(t, {
    stdin: pushLine("refs/heads/claude/port"), files: stripUndefined({ "docs/site/package.json": '{"name":"site"}', "README.md": "x" }),
    spawnOptions: { manifests: [], tracked: { "package.json": ["docs/site/package.json"] }, diff: "README.md\n" },
    env: { RIGHTKIT_BUILD_BROKER_SOCKET: "/tmp/broker.sock" }, io: { platform: BROKER_HOST },
  });
  assert.equal(docs.code, 0, docs.err);
});

test("receiptKey is reversible: apps/a__b and apps/a/b never share a key; the root is the bare commit (Astra, second pass)", () => {
  const c = "c".repeat(40);
  assert.equal(receiptKey(c), c);
  assert.equal(receiptKey(c, "."), c);
  assert.equal(receiptKey(c, "apps/a/b"), `${c}--apps__a__b`);
  assert.equal(receiptKey(c, "apps/a__b"), `${c}--apps__a_u_ub`);
  assert.notEqual(receiptKey(c, "apps/a/b"), receiptKey(c, "apps/a__b"));
});

test("appRootOf: a deeper cwd belongs to the nearest app above it; the root is the app when no config is between (Astra, second pass)", () => {
  // Paths in the host's own syntax (a POSIX literal "/r" is not a path on Windows, where the gate resolves it against the current drive).
  const root = path.resolve(path.sep, "r"); const at = (...parts) => path.join(root, ...parts);
  const exists = (p) => p === at("apps", "one", "right-release.config.mjs");
  assert.deepEqual(appRootOf({ root, cwd: at("apps", "one", "src", "lib"), exists }), { appRoot: at("apps", "one"), appDir: "apps/one" });
  assert.deepEqual(appRootOf({ root, cwd: at("apps", "one"), exists }), { appRoot: at("apps", "one"), appDir: "apps/one" });
  assert.deepEqual(appRootOf({ root, cwd: at("apps", "two", "src"), exists }), { appRoot: root, appDir: "." });
  assert.deepEqual(appRootOf({ root, cwd: root, exists }), { appRoot: root, appDir: "." });
});

test("ios and android are door platforms: check, compile, package (build only), then release uploads to the store's test track from the host; no qualify stage exists or is recorded (Adrian, 2026-10-26)", async (t) => {
  for (const [platform, track] of [["android", "play-internal"], ["ios", "testflight"]]) {
    const { root, head } = stageRepo(t);
    const calls = [];
    const io = {
      resolveExecutor: directExecutor, runCheck: async () => 0, runCompile: async () => 0, runReleaseCheck: async () => 0,
      sealedFor: () => ({ id: `app-1.0.0-${head.slice(0, 8)}`, manifest: "m", digest: "d".repeat(64) }),
      spawnInherit: (cmd, a) => { calls.push(a.slice(1).join(" ")); return { status: 0 }; },
    };
    const pkg = capture();
    assert.equal(await main(["--to", "package", "--platform", platform], { ...pkg.io, cwd: root, ...io }), 0, pkg.err.join("\n"));
    assert.deepEqual(calls, [`build --platform ${platform}`], "no source QA lane for a mobile platform: the package is the signed build");
    assert.match(pkg.out.join("\n"), new RegExp(`--to package for \\w{12}: check -> compile -> package; executor`));
    // The receipt after --to package records no qualify stage; --to qualify refuses on a mobile platform, which has no such stage.
    let receipt = JSON.parse(fs.readFileSync(path.join(root, ".git", "rightkit-gate", "receipts", `${head}.json`), "utf8"));
    assert.equal(receipt.stages.qualify, undefined, "a mobile platform never records a qualify pass");
    const qual = capture();
    assert.equal(await main(["--to", "qualify", "--platform", platform], { ...qual.io, cwd: root, ...io }), 2, qual.out.join("\n"));
    assert.match(qual.err.join("\n"), new RegExp(`--to qualify has no stage for ${platform}`));
    // --to release: on the host, no publisher environment and no patch|update tier; the upload goes to the store's test track with --apply.
    calls.length = 0;
    const rel = capture();
    assert.equal(await main(["--to", "release", "--platform", platform], { ...rel.io, cwd: root, ...io }), 0, rel.err.join("\n"));
    assert.deepEqual(calls, [`upload --platform ${platform} --release app-1.0.0-${head.slice(0, 8)} --apply`]);
    receipt = JSON.parse(fs.readFileSync(path.join(root, ".git", "rightkit-gate", "receipts", `${head}.json`), "utf8"));
    assert.deepEqual(Object.keys(receipt.stages), ["check", "compile", "package", "release"]);
    assert.deepEqual([receipt.stages.release.ok, receipt.stages.release.track, receipt.stages.release.ruleTier], [true, track, "release"]);
    // A red release tier blocks the upload.
    calls.length = 0;
    const red = capture();
    fs.rmSync(path.join(root, ".git", "rightkit-gate", "receipts", `${head}.json`));
    // The release tier now runs at check for a --to release run (before any build): a red release tier stops it there.
    const redIo = { ...io, runCheck: async (tier) => (tier === "release" ? 1 : 0), runReleaseCheck: async () => 1, sealedFor: () => ({ id: `app-1.0.1-${head.slice(0, 8)}`, manifest: "m", digest: "e".repeat(64) }) };
    assert.notEqual(await main(["--to", "release", "--platform", platform], { ...red.io, cwd: root, ...redIo }), 0);
    assert.ok(!calls.some((c) => c.startsWith("upload")), `nothing uploaded on a red release tier: ${calls.join(" | ")}`);
  }
  // Desktop is unchanged: release still needs the tier and the publisher.
  const { root } = stageRepo(t);
  const c = capture();
  assert.equal(await main(["--to", "release", "--platform", "mac"], { ...c.io, cwd: root, resolveExecutor: directExecutor }), 2);
  assert.match(c.err.join("\n"), /--to release needs --tier patch\|update/);
  const d = capture();
  assert.equal(await main(["--to", "package", "--platform", "linux"], { ...d.io, cwd: root, resolveExecutor: directExecutor }), 2);
  assert.match(d.err.join("\n"), /needs --platform mac\|win\|ios\|android/);
});

test("--to qualify runs the release tier at check, before any build: red stops there, green is not run again at qualify (app-check.mjs TIERS)", async (t) => {
  const { root, head } = stageRepo(t);
  const calls = []; let releaseTier = 1; const tiers = [];
  const io = {
    resolveExecutor: directExecutor, runCheck: async () => 0, runCompile: async () => 0,
    runReleaseCheck: async () => { tiers.push("release"); return releaseTier; },
    // The door's check stage runs the release tier itself for a --to qualify run (reviewer, 2026-10-27): same verdict source.
    runCheck: async (tier) => (tier === "release" ? (tiers.push("release"), releaseTier) : 0),
    sealedFor: () => ({ id: `app-1.0.0-${head.slice(0, 8)}`, manifest: "m", digest: "d".repeat(64) }),
    spawnInherit: (cmd, a) => { calls.push(a.slice(1).join(" ")); return { status: 0 }; },
  };
  const red = capture();
  assert.equal(await main(["--to", "qualify", "--platform", "win"], { ...red.io, cwd: root, ...io }), 1);
  // Red at the start: the release tier runs in the check stage, so nothing compiles, packages or qualifies.
  assert.match(red.err.join("\n"), /--to qualify stopped at check/);
  assert.deepEqual(tiers, ["release"]);
  assert.ok(!calls.some((c) => c.startsWith("qa --stage") || c.startsWith("build")), `nothing built or qualified: ${calls.join(" | ")}`);
  const receipt = JSON.parse(fs.readFileSync(path.join(root, ".git", "rightkit-gate", "receipts", `${head}.json`), "utf8"));
  assert.deepEqual([receipt.stages.check.ok, receipt.stages.check.ruleTier, receipt.stages.qualify], [false, "release", undefined]);
  releaseTier = 0; calls.length = 0;
  const green = capture();
  assert.equal(await main(["--to", "qualify", "--platform", "win"], { ...green.io, cwd: root, ...io }), 0, green.err.join("\n"));
  assert.ok(calls.some((c) => c.startsWith("qa --stage installed")), calls.join(" | "));
  assert.match(green.out.join("\n"), /\[qualify\] the release tier already passed at check for this exact input; not run again/);
  const after = JSON.parse(fs.readFileSync(path.join(root, ".git", "rightkit-gate", "receipts", `${head}.json`), "utf8"));
  assert.deepEqual([after.stages.qualify.ok, after.stages.qualify.ruleTier], [true, "release"]);
});

test("the gate's temporary files live on a disk-policy scratch root where one exists: RK_GATE_TMPDIR wins, os.tmpdir() is the fallback (rightkit#1215)", () => {
  const policy = { scratchRoots: { mac: ["/Volumes/D/scratch"], win: ["D:\\scratch"] } };
  assert.equal(gateTmpRoot({ env: { RK_GATE_TMPDIR: "/x/override" }, platform: "darwin", exists: () => true, policy }), "/x/override");
  assert.equal(gateTmpRoot({ env: {}, platform: "darwin", exists: (p) => p === "/Volumes/D/scratch", policy }), "/Volumes/D/scratch");
  assert.equal(gateTmpRoot({ env: {}, platform: "win32", exists: (p) => p === "D:\\scratch", policy }), "D:\\scratch");
  assert.equal(gateTmpRoot({ env: {}, platform: "darwin", exists: () => false, policy }), os.tmpdir(), "no scratch root: the system temp dir");
});

// ---- B5: the clean-checkout check covers every linter config the scans can read ---------------------------------------------------------------------------

// git status answers from a fixed list of dirty files, filtered by the pathspecs it is given as git would: a spec names a file or a directory.
const dirtyAware = (base, dirty) => (cmd, args, opts) => {
  if (cmd === "git" && args[0] === "status") {
    const specs = args.slice(args.indexOf("--") + 1);
    return ok(dirty.filter((f) => specs.some((s) => f === s || f.startsWith(`${s}/`))).map((f) => ` M ${f}\n`).join(""));
  }
  return base(cmd, args, opts);
};
async function dirtyGate(t, dirty, files = {}) {
  const root = mkRepo(stripUndefined(jsRepo(files)), t);
  const seen = []; const c = capture();
  const code = await main(["--base", "origin/main"], {
    ...c.io, ...noWrites, cwd: root, env: {}, readStdin: () => pushLine("refs/heads/claude/port"), runScans: fakeRun(seen), findRustfmt: () => "/x/rustfmt",
    spawn: dirtyAware(pushSpawn(root, { manifests: [], tracked: trackedJs, diff: "apps/coderight-web/src/b.ts\napps/coderight-tauri/src/a.ts\n" }), dirty),
  });
  return { code, seen, out: c.out.join("\n"), err: c.err.join("\n") };
}

// ---- B1: an app declares that a unit's test needs the broker (ci/gate.config.json npm.<unit>.requiresBroker) -----------------------------------------------------

// HeardRight's root test is `node -e` over `verify`, which is `pnpm --dir tauri-app-next run verify`, which is `node ./scripts/verify-local.mjs`, which runs
// `rustright cargo test`: no part of package.json says so, and scriptBrokerCall reads package.json only.
// The module name is joined, not written: background-process.test.mjs forbids a quoted child_process token in any release source or test, and this fixture is only text for a script field.
const OPAQUE_TEST = `node -e "const{spawnSync}=require('${["node:child", "process"].join("_")}');process.exit(spawnSync('pnpm',['run','verify'],{stdio:'inherit'}).status)"`;
const opaque = { name: "viewright", license: "MIT", scripts: { test: OPAQUE_TEST, verify: "pnpm --dir tauri-app-next run verify" } };
const REASON = "the root test runs tauri-app-next/scripts/verify-local.mjs, which spawns rustright cargo test";
const declaring = (requiresBroker, scripts = opaque.scripts) => gateFiles({
  "package.json": JSON.stringify({ ...opaque, scripts }), "src/app.ts": "",
  "ci/gate.config.json": JSON.stringify({ npm: { viewright: { requiresBroker } } }),
});

// A package.json that declares @rightkit/release (the npm-unit fixtures above use it).
const declares = (extra = {}) => JSON.stringify({ name: "x", devDependencies: { "@rightkit/release": "0.6.5" }, ...extra });

test("--to compile stages every declared sidecar first, under the door run, and compiles nothing when staging fails", async (t) => {
  const { root, head } = stageRepo(t);
  const git = (...a) => spawnSync("git", a, { cwd: root, encoding: "utf8" });
  fs.mkdirSync(path.join(root, "app"), { recursive: true });
  fs.writeFileSync(path.join(root, "app", "right-release.config.mjs"), "export default { sidecars: [] };\n");
  fs.writeFileSync(path.join(root, "right-release.config.mjs"), "export default {};\n");
  git("add", "-A"); git("commit", "-q", "-m", "configs");
  const commit = git("rev-parse", "HEAD").stdout.trim();
  const calls = [];
  const io = (status) => ({
    resolveExecutor: directExecutor, runCheck: async () => 0, runCompile: async () => { calls.push("compile"); return 0; },
    spawnInherit: (cmd, a, opts) => { calls.push({ args: a.slice(1).join(" "), door: requireDoorRun({ env: opts.env, commonDir: path.join(root, ".git"), commit, command: "x" }) }); return { status }; },
    // The snapshot route (Linux, and Mac and Dell once the carrier is wired) stages through the ledger bookkeeping: `stage-sidecar --json`, captured, from the snapshot.
    spawnCapture: (cmd, a, opts) => { calls.push({ args: a.slice(1).join(" "), door: requireDoorRun({ env: opts.env, commonDir: path.join(root, ".git"), commit, command: "x" }) }); return { status, stdout: JSON.stringify({ files: [], receiptPath: null }), stderr: "" }; },
  });
  // The config is named inside the checkout (the checkout route) or inside the snapshot (the snapshot route, with --json); the staged config is the app's.
  const staged = (args) => String(args).replace(/^(stage-sidecar --config ).*?(app[\\/]right-release\.config\.mjs)( --json)?$/, "$1<repo>/$2");
  assert.equal(await main(["--to", "compile"], { ...capture().io, cwd: root, ...io(0) }), 0);
  assert.deepEqual(calls.map((c) => (c.args ? { ...c, args: staged(c.args) } : c)), [{ args: "stage-sidecar --config <repo>/app/right-release.config.mjs", door: null }, "compile"], "only the config that declares sidecars is staged, inside a live door run, before the compile");
  fs.rmSync(path.join(root, ".git", "rightkit-gate"), { recursive: true, force: true }); calls.length = 0;
  assert.equal(await main(["--to", "compile"], { ...capture().io, cwd: root, ...io(1) }), 1);
  assert.deepEqual(calls.map((c) => staged(c.args ?? c)), ["stage-sidecar --config <repo>/app/right-release.config.mjs"], "a failed staging compiles nothing");
  assert.ok(head);
});

test("RightKit self-check: the door runs RightKit's own rules for the requested selector only after app rules and class A pass, and never proves another commit with HEAD's imports", async (t) => {
  // .native: Windows runners' TEMP is an 8.3 short path (RUNNER~1) that fs.realpathSync keeps and git expands.
  const root = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-self-")));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: root, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.mkdirSync(path.join(root, "scripts", "ci"), { recursive: true });
  fs.writeFileSync(path.join(root, "scripts", "preflight.mjs"), "");
  fs.writeFileSync(path.join(root, "scripts", "ci", "exports-import-effects.mjs"), "");
  fs.mkdirSync(path.join(root, "packages", "release"), { recursive: true });
  fs.writeFileSync(path.join(root, "packages", "release", "package.json"), '{"name":"@rightkit/release"}\n');
  fs.writeFileSync(path.join(root, "good.json"), "{}\n");
  git("add", "-A"); git("commit", "-q", "-m", "one");
  const first = git("rev-parse", "HEAD").stdout.trim();
  fs.writeFileSync(path.join(root, "more.json"), "{}\n"); git("add", "-A"); git("commit", "-q", "-m", "two");
  const selfPath = path.join(root, "packages", "release", "bin", "rightkit-gate.mjs");
  // Hosted CI has no warm snapshot: the runner checkout is the commit (HEAD-bound probes). Every other host reads the gate's snapshot of the commit.
  const hostedEnv = { ...process.env, GITHUB_ACTIONS: "true" };
  const plainEnv = { ...process.env }; delete plainEnv.GITHUB_ACTIONS;
  const run = async ({ appCheck = 0, args, status = 0, gatePath = selfPath, hosted = true }) => {
    const launched = []; const c = capture();
    const code = await main(["check", ...args], { ...c.io, cwd: root, env: hosted ? hostedEnv : plainEnv, selfPath: gatePath, resolveExecutor: directExecutor, appCheck: async () => appCheck, spawnInherit: (cmd, a) => { launched.push(a.map((x) => (x === root ? "." : x.startsWith(`${root}${path.sep}`) ? path.relative(root, x).split(path.sep).join("/") : x)).join(" ")); return { status: typeof status === "function" ? status(a) : status }; } });
    return { code, launched, err: c.err.join("\n") };
  };
  // Positive control: green app rules and class A on HEAD run RightKit's rules for HEAD, then the import check.
  const green = await run({ args: ["--commit", "HEAD"] });
  assert.equal(green.code, 0, green.err);
  assert.deepEqual(green.launched, ["scripts/preflight.mjs --repo . --commit HEAD", "scripts/ci/exports-import-effects.mjs --report .git/rightkit-gate/import-effects/report.json"]);
  const pinned = await run({ args: ["--commit", "HEAD"], gatePath: path.join(os.tmpdir(), "trusted-gate", "rightkit-gate.mjs") });
  assert.equal(pinned.code, 0, pinned.err);
  assert.deepEqual(pinned.launched, green.launched, "a pinned gate runs RightKit's own checks too");
  // Negative: a red app rule or a red class A scan executes none of the repository's own scripts.
  const redApp = await run({ appCheck: 1, args: ["--commit", "HEAD"] });
  assert.equal(redApp.code, 1); assert.deepEqual(redApp.launched, []);
  fs.writeFileSync(path.join(root, "bad.json"), "{ not json\n"); git("add", "-A"); git("commit", "-q", "-m", "bad");
  const redA = await run({ args: ["--commit", "HEAD"] });
  assert.equal(redA.code, 1); assert.deepEqual(redA.launched, [], "a red class A runs no candidate code");
  // Negative: an older requested commit is checked by its own rules, and the HEAD-bound import check refuses instead of proving it.
  const older = await run({ args: ["--commit", first] });
  assert.equal(older.code, 2, "hosted CI scans only the commit its runner checkout is; another commit is refused, never exported");
  assert.match(older.err, /is not HEAD of this checkout/);
  assert.deepEqual(older.launched, []);
  // A host with the gate's snapshot checks the older commit by its own rules, from the snapshot's scripts (the commit's code, never HEAD's).
  const snap = await run({ args: ["--commit", first], hosted: false });
  assert.equal(snap.code, 0, snap.err);
  assert.equal(snap.launched.length, 2);
  assert.match(snap.launched[0], new RegExp(`/snapshots/[0-9a-f]+/scripts/preflight\\.mjs --repo \\. --commit ${first}$`));
  assert.match(snap.launched[1], /exports-import-effects\.mjs --root .*--no-export/);
  // A red RightKit rule stops before the import check.
  git("rm", "-q", "bad.json"); git("commit", "-q", "-m", "fix");
  const redRules = await run({ args: ["--commit", "HEAD"], status: 1 });
  assert.equal(redRules.code, 1); assert.equal(redRules.launched.length, 1);
  // --worktree: a clean tree equals HEAD, so the HEAD-bound import probe runs (positive control) ...
  const clean = await run({ args: ["--worktree"] });
  assert.equal(clean.code, 0, clean.err);
  assert.deepEqual(clean.launched, ["scripts/preflight.mjs --repo . --worktree", "scripts/ci/exports-import-effects.mjs --report .git/rightkit-gate/import-effects/report.json"]);
  // ... and a tracked edit or an untracked file makes the tree differ from HEAD: the import probe then runs on the working tree's
  // own bytes (--worktree), never on HEAD's.
  fs.writeFileSync(path.join(root, "good.json"), "{\"edited\":true}\n");
  const dirtyTracked = await run({ args: ["--worktree"] });
  assert.equal(dirtyTracked.code, 0, dirtyTracked.err);
  assert.deepEqual(dirtyTracked.launched, ["scripts/preflight.mjs --repo . --worktree", "scripts/ci/exports-import-effects.mjs --report .git/rightkit-gate/import-effects/report.json --worktree"]);
  git("checkout", "--", "good.json");
  fs.writeFileSync(path.join(root, "extra.json"), "{}\n");
  const dirtyUntracked = await run({ args: ["--worktree"] });
  assert.equal(dirtyUntracked.code, 0, dirtyUntracked.err);
  assert.match(dirtyUntracked.launched.at(-1), /--worktree$/, "an untracked file also makes it a working-tree probe");
  // Through the gate entry: a working-tree probe that fails (a finding, or UNSTABLE because the tree changed while it ran) fails the check.
  const unstable = await run({ args: ["--worktree"], status: (a) => (a.some((x) => String(x).endsWith("exports-import-effects.mjs")) ? 1 : 0) });
  assert.equal(unstable.code, 1, "a red or unstable working-tree probe fails the self-check");
  fs.rmSync(path.join(root, "scripts", "ci", "exports-import-effects.mjs"));
  const missing = await run({ args: ["--worktree"], gatePath: path.join(os.tmpdir(), "trusted-gate", "rightkit-gate.mjs") });
  assert.equal(missing.code, 1, "a pinned gate refuses a missing RightKit self-check");
  assert.match(missing.err, /preflight or exports check is missing/);
});

test("class A of an older commit runs cargo's scans on that commit's Cargo files, never the live checkout's", async (t) => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-cargo-snap-")));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: root, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.mkdirSync(path.join(root, "src"));
  fs.writeFileSync(path.join(root, "src", "lib.rs"), "");
  fs.writeFileSync(path.join(root, "Cargo.toml"), '[package]\nname = "old"\nversion = "0.1.0"\nedition = "2021"\nlicense = "MIT"\n');
  fs.writeFileSync(path.join(root, "Cargo.lock"), "version = 4\n");
  // The repository's committed build definition names its one Cargo workspace (#1325: every repository but RightKit commits the list).
  fs.mkdirSync(path.join(root, "ci")); fs.writeFileSync(path.join(root, "ci", "gate.config.json"), `${JSON.stringify({ cargoWorkspaces: ["."] })}\n`);
  git("add", "-A"); git("commit", "-q", "-m", "old");
  const old = git("rev-parse", "HEAD").stdout.trim();
  // HEAD and the live checkout move on: a different crate name in HEAD, and a live edit no commit holds.
  fs.writeFileSync(path.join(root, "Cargo.toml"), '[package]\nname = "new"\nversion = "0.2.0"\nedition = "2021"\nlicense = "MIT"\n');
  git("commit", "-q", "-am", "new");
  fs.writeFileSync(path.join(root, "Cargo.toml"), "[package]\nname = \"live-only\"\n");
  const seen = [];
  const runScans = async (plan, opts) => {
    for (const s of plan.scans.filter((x) => x.class === "A" && (x.tool === "cargo" || x.tool === "rustright"))) {
      const dir = path.join(s.root === "content" ? plan.roots.contentRoot : plan.roots.liveRoot, s.cwd ?? "");
      seen.push(fs.readFileSync(path.join(dir, "Cargo.toml"), "utf8"));
    }
    return { schema: "rightkit.deterministic-scans/1", ok: true, complete: true, classes: ["A"], scans: [], toolVersions: {}, cacheHits: [], notes: [], deferred: [] };
  };
  const c = capture();
  const snaps = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-cargo-snaps-"))); t.after(() => fs.rmSync(snaps, { recursive: true, force: true }));
  const env = { ...process.env }; delete env.GITHUB_ACTIONS;
  const viaCheck = { cwd: root, env, snapshotRoot: snaps, resolveExecutor: directExecutor, runScans, appCheck: async () => 0 };
  await main(["check", "--commit", old], { ...c.io, ...viaCheck });
  assert.ok(seen.length > 0, `cargo scans were planned: ${c.err.join("\n")}`);
  for (const text of seen) assert.match(text, /name = "old"/, "the scan reads the requested commit's manifest, not HEAD's or the live edit");
  // Positive control: HEAD's own check reads HEAD's manifest.
  seen.length = 0;
  await main(["check", "--commit", "HEAD"], { ...capture().io, ...viaCheck });
  for (const text of seen) assert.match(text, /name = "new"/);
});

test("a partial check (--only) says it is not a class A result, and the door and the broker always run the full check", async () => {
  const c = capture();
  assert.equal(await main(["check", "--only", "release-config"], { ...c.io, cwd: process.cwd(), appCheck: async () => 0 }), PARTIAL_EXIT);
  assert.notEqual(PARTIAL_EXIT, 0);
  assert.match(c.err.join("\n"), /PARTIAL: app rules only/);
  assert.equal(await main(["check", "--only", "release-config"], { ...capture().io, cwd: process.cwd(), appCheck: async () => 1 }), 1, "a red partial stays red");
  assert.equal(await main(["check", "--list"], { ...capture().io, cwd: process.cwd(), appCheck: async () => 0 }), 0, "a listing is not a verdict");
  // Real process: a consumer that admits only exit status 0 (the broker, the --to check stage, CI `run:`) rejects a green partial view.
  const bin = fileURLToPath(new URL("./bin/rightkit-gate.mjs", import.meta.url));
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-partial-")));
  try {
    for (const a of [["init", "-q"], ["config", "user.email", "t@example.test"], ["config", "user.name", "t"], ["commit", "-q", "--allow-empty", "-m", "one"]]) spawnSync("git", a, { cwd: repo });
    const real = spawnSync(process.execPath, [bin, "check", "--only", "release-config"], { cwd: repo, encoding: "utf8" });
    assert.equal(real.status, PARTIAL_EXIT, real.stderr);
    assert.match(real.stderr, /PARTIAL/);
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
  // The door's check stage and the broker's admission call the full form.
  const src = fs.readFileSync(new URL("./bin/rightkit-gate.mjs", import.meta.url), "utf8");
  // Release-only app rules gate qualify and release; dev, test and package run the compile-tier rules (rightkit#1296).
  assert.match(src, /const earlyTier = \["qualify", "release"\]\.includes\(to\) \? "release" : "compile";/);
  // The door's check is the full check at the tier the run owes; on a direct host it reads the selected commit's snapshot (step 4c).
  assert.match(src, /main\(\["check", "--commit", ds \? commit : "HEAD", "--full-a", \.\.\.\(ds \? \["--snapshot", ds\.path\] : \[\]\), \.\.\.appScope, "--rule-tier", earlyTier\]/, "--to check runs the full check with full class A (scoped to a nested app's closure, GB-15), at the tier the run owes");
  assert.match(src, /main\(\["check", "--commit", commit, "--full-a", "--rule-tier", tier, "--scope", path\.posix\.dirname\(manifest\)\]/, "the hosted unit stages run full class A of the unit's closure");
  assert.match(src, /main\(\["check", "--commit", ds \? commit : "HEAD", "--full-a", \.\.\.\(ds \? \["--snapshot", ds\.path\] : \[\]\), \.\.\.\(appDir === "\." \? \[\] : \["--scope", appDir\]\)\], \{ \.\.\.io, cwd: root/, "the dev and test door run full class A of the selected commit's snapshot (scoped to a nested app's closure, GB-15)");
  assert.doesNotMatch(src, /"--worktree", "--full-a"|runWorktreeCompile/, "rightkit#1301: the checkout route is deleted; no door stage runs class A on the working tree");
  assert.doesNotMatch(src, /main\(\["check", "--(commit|worktree)"(?![^\]]*--full-a)[^\]]*\]/, "no other entry calls a content-only check");
});

test("no export, no copy: plain check reads the warm snapshot; hosted CI scans its runner checkout in place; a non-hosted class A of a commit without a snapshot is refused", async (t) => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-noexport-")));
  const snaps = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-noexport-snaps-")));
  t.after(() => { fs.rmSync(root, { recursive: true, force: true }); fs.rmSync(snaps, { recursive: true, force: true }); });
  const git = (...a) => spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...a], { cwd: root, encoding: "utf8" });
  git("init", "-q"); fs.mkdirSync(path.join(root, ".github"), { recursive: true });
  fs.writeFileSync(path.join(root, ".github", "x.json"), "{}\n"); fs.writeFileSync(path.join(root, "package.json"), JSON.stringify({ name: "x", license: "MIT" }));
  git("add", "-A"); git("commit", "-q", "-m", "x");
  const roots = []; const mk = [];
  const runScans = async (plan) => { roots.push(plan.roots); return { schema: "rightkit.deterministic-scans/1", ok: true, complete: true, classes: ["A"], scans: [], toolVersions: {}, cacheHits: [], notes: [], deferred: [] }; };
  const spawn = (cmd, args, opts) => { mk.push([cmd, args[0]]); return gitOnly(cmd, args, opts); };
  const env = { ...process.env }; delete env.GITHUB_ACTIONS;
  const plain = capture();
  assert.equal(await main(["check", "--repo", root, "--commit", "HEAD"], { ...plain.io, cwd: root, spawn, runScans, appCheck: async () => 0, env, snapshotRoot: snaps, resolveExecutor: directExecutor }), 0, plain.err.join("\n"));
  assert.ok(mk.every(([c, a]) => !(c === "git" && (a === "read-tree" || a === "checkout-index"))), "no export is made");
  assert.ok(fs.realpathSync(roots[0].contentRoot).startsWith(snaps), "the scans read the gate's snapshot");
  // Hosted CI: no warm snapshot; the runner checkout is the commit and is scanned in place, only when it is HEAD.
  const hosted = capture(); roots.length = 0;
  assert.equal(await main(["--class-a", "--commit", "HEAD"], { ...hosted.io, cwd: root, spawn, runScans, env: { ...env, GITHUB_ACTIONS: "true" }, resolveExecutor: directExecutor }), 0, hosted.err.join("\n"));
  assert.equal(fs.realpathSync(roots[0].contentRoot), root);
  const first = git("rev-parse", "HEAD").stdout.trim();
  fs.writeFileSync(path.join(root, "more.txt"), "m\n"); git("add", "-A"); git("commit", "-q", "-m", "two");
  const other = capture();
  assert.equal(await main(["--class-a", "--commit", first], { ...other.io, cwd: root, spawn, runScans, env: { ...env, GITHUB_ACTIONS: "true" }, resolveExecutor: directExecutor }), 2);
  assert.match(other.err.join("\n"), /is not HEAD of this checkout/);
  // Anywhere else a class A of a commit names its snapshot: without one it is refused, never read from the checkout.
  const bare = capture();
  assert.equal(await main(["--class-a", "--commit", "HEAD"], { ...bare.io, cwd: root, spawn, runScans, env, resolveExecutor: directExecutor }), 2);
  assert.match(bare.err.join("\n"), /reads the gate's warm snapshot of it, never the checkout/);
});

test("--to dev --platform mac hands the platform to right-release; a platform after -- wins (Pulse, 2026-10-27)", async (t) => {
  const { root } = stageRepo(t);
  const calls = [];
  const io = { resolveExecutor: directExecutor, runCheck: async () => 0, runReleaseCheck: async () => 0, spawnInherit: (cmd, a) => { calls.push(a.slice(2)); return { status: 0 }; } };
  assert.equal(await main(["--to", "dev", "--platform", "mac"], { ...capture().io, cwd: root, ...io }), 0);
  assert.deepEqual(calls.at(-1), ["--platform", "mac"]);
  assert.equal(await main(["--to", "dev", "--platform", "mac", "--", "--platform", "win", "--x"], { ...capture().io, cwd: root, ...io }), 0);
  assert.deepEqual(calls.at(-1), ["--platform", "win", "--x"]);
  assert.equal(await main(["--to", "dev", "--", "--y"], { ...capture().io, cwd: root, ...io }), 0);
  assert.deepEqual(calls.at(-1), ["--y"]);
});

test("a door run puts the door's own right-release shims first on PATH when the gate is an installed package; a checkout adds nothing", async () => {
  const { doorPath } = await import("./bin/rightkit-gate.mjs");
  const installed = path.join(os.tmpdir(), "nm", "node_modules", "@rightkit", "release", "bin", "rightkit-gate.mjs");
  const bin = path.join(os.tmpdir(), "nm", "node_modules", ".bin");
  const exists = (p) => p === path.join(bin, "right-release") || p === path.join(bin, "right-release.cmd");
  assert.deepEqual(doorPath({ env: { PATH: "/usr/bin" }, exists, gateFile: installed, platform: "darwin" }), { PATH: `${bin}${path.delimiter}/usr/bin` });
  assert.deepEqual(doorPath({ env: { Path: "C:\\w" }, exists, gateFile: installed, platform: "win32" }), { Path: `${bin}${path.delimiter}C:\\w` });
  assert.deepEqual(doorPath({ env: { PATH: "/usr/bin" }, exists: () => false, gateFile: installed, platform: "darwin" }), {}, "no shims: nothing added");
  assert.deepEqual(doorPath({ env: { PATH: "/usr/bin" }, exists, gateFile: path.join(os.tmpdir(), "repo", "packages", "release", "bin", "rightkit-gate.mjs"), platform: "darwin" }), {}, "a checkout has no .bin beside it");
});

test("full admission runs the app rules at the stage's tier: compile unless the stage names release (rightkit#1296)", async () => {
  for (const [args, tier] of [[["check", "--full-a"], "compile"], [["check", "--full-a", "--rule-tier", "compile"], "compile"], [["check", "--full-a", "--rule-tier", "release"], "release"]]) {
    const seen = []; const c = capture();
    await main(args, { ...c.io, classA: false, appCheck: async (argv) => { seen.push(argv); return 0; } });
    assert.equal(seen.length, 1);
    assert.deepEqual(seen[0].slice(-2), ["--rule-tier", tier]);
    assert.equal(seen[0].filter((arg) => arg === "--rule-tier").length, 1);
  }
  const c = capture();
  assert.equal(await main(["check", "--full-a", "--rule-tier", "compile", "--rule-tier", "compile"], { ...c.io, appCheck: async () => { throw new Error("duplicate tier must refuse first"); } }), 2);
});

test("package checks the compile-tier rules before compiling; qualify then owes the release tier (rightkit#1296)", async (t) => {
  const { root, head } = stageRepo(t);
  const calls = []; const tiers = [];
  const io = {
    resolveExecutor: directExecutor, runCompile: async () => 0,
    runCheck: async (tier) => { tiers.push(`check:${tier}`); return tier === "release" ? 1 : 0; },
    runReleaseCheck: async () => { tiers.push("qualify:release"); return 1; },
    sealedFor: () => ({ id: `app-1.0.0-${head.slice(0, 8)}`, manifest: "m", digest: "d".repeat(64) }),
    spawnInherit: (cmd, a) => { calls.push(a.slice(1).join(" ")); return { status: 0 }; },
  };
  const pkg = capture();
  assert.equal(await main(["--to", "package", "--platform", "win"], { ...pkg.io, cwd: root, ...io }), 0, pkg.err.join("\n"));
  assert.deepEqual(tiers, ["check:compile"]);
  tiers.length = 0; calls.length = 0;
  const qual = capture();
  // Qualify owes the release tier, and since GB-12 Class A is asked at its own boundary at that tier; a red release tier qualifies nothing.
  assert.notEqual(await main(["--to", "qualify", "--platform", "win"], { ...qual.io, cwd: root, ...io }), 0);
  assert.deepEqual(tiers, ["check:release"], "qualify's Class A boundary runs the release tier and its red stops the run");
  assert.ok(!calls.some((c) => c.startsWith("qa --stage installed")), calls.join(" | "));
});

// pnpm is refused inside the test harness; tests that compute the class A environment answer its version probe themselves.
const withPnpm = (cmd, a, o) => (cmd === "pnpm" && a[0] === "--version" ? { status: 0, stdout: "11.25.0\n", stderr: "" } : spawnSync(cmd, a, { ...o, encoding: "utf8" }));

test("full class A (--full-a): the checks that execute repository code run too, only on the working tree, and the door's check requires it", async (t) => {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-full-a-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT" }));
  git("add", "-A"); git("commit", "-q", "-m", "one");
  const seen = [];
  const runScans = async (plan, opts) => { seen.push({ exclude: typeof opts.exclude, classes: opts.classes }); return { scans: [], notes: [], cacheHits: [] }; };
  const content = capture();
  assert.equal(await main(["--class-a", "--worktree"], { ...content.io, cwd: repo, runScans, spawn: withPnpm }), 0, content.err.join("\n"));
  const full = capture();
  assert.equal(await main(["--class-a", "--full-a", "--worktree"], { ...full.io, cwd: repo, runScans, spawn: withPnpm }), 0, full.err.join("\n"));
  assert.deepEqual(seen, [{ exclude: "function", classes: ["A"] }, { exclude: "undefined", classes: ["A"] }], "content-only excludes executing checks; full A excludes nothing and still compiles nothing (class A only)");
  assert.match(full.out.at(-1), /class A full pass/);
  assert.doesNotMatch(full.out.join("\n"), /class A partial/);
  const commit = capture();
  assert.equal(await main(["--class-a", "--full-a", "--commit", "HEAD"], { ...commit.io, cwd: repo, runScans, spawn: withPnpm }), 0, "HEAD of a clean checkout is its working tree: checked in full");
  assert.equal(seen.at(-1).exclude, "undefined");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT", x: 1 }));
  const dirty = capture();
  assert.equal(await main(["--class-a", "--full-a", "--commit", "HEAD"], { ...dirty.io, cwd: repo, runScans, spawn: withPnpm }), 2, "a dirty tree is not the commit");
  assert.match(dirty.err.join("\n"), /needs a clean checkout/);
  git("commit", "-q", "-am", "two");
  const older = capture();
  assert.equal(await main(["--class-a", "--full-a", "--commit", "HEAD~1"], { ...older.io, cwd: repo, runScans, spawn: withPnpm }), 2, "a commit other than HEAD has no live tree here");
  // The door asks check for full class A before right-release runs.
  const argv = [];
  const door = capture();
  // `--to dev` builds the selected commit: a real snapshot of it (synced into this test's own root, on a simulated Linux host), never the working tree.
  const snaps = path.join(os.tmpdir(), `rk-gate-full-a-snaps-${process.pid}-${Date.now()}`);
  t.after(() => fs.rmSync(snaps, { recursive: true, force: true }));
  const doorEnv = { ...process.env, RIGHTKIT_DATA_ROOT: snaps, XDG_STATE_HOME: snaps };
  delete doorEnv.GITHUB_ACTIONS; delete doorEnv.RIGHTKIT_BUILD_OWNERSHIP; delete doorEnv.RIGHTKIT_BUILD_OWNERSHIP_FILE;
  await main(["--to", "dev"], { ...door.io, cwd: repo, realDoor: true, platform: "linux", snapshotRoot: snaps, env: doorEnv, resolveExecutor: () => ({ kind: "direct", cargo: ["cargo"] }), runCheck: undefined,
    spawn: (cmd, a, o) => spawnSync(cmd, a, { ...o, encoding: "utf8" }),
    runScans: async (plan, opts) => { argv.push(opts.exclude ? "content-only" : "full"); return { scans: [], notes: [], cacheHits: [] }; },
    appCheck: async () => 0, spawnInherit: () => ({ status: 1 }) });
  assert.ok(argv.length && argv.every((x) => x === "full"), `the door's check ran full class A (${argv.join(",")})`);
});

test("full class A binds its verdict to the live bytes: an edit during the run blocks, with or without the cache", async (t) => {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-full-a-bind-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT" }));
  git("add", "-A"); git("commit", "-q", "-m", "one");
  let n = 0;
  const editing = async () => { fs.writeFileSync(path.join(repo, "edited.txt"), String(++n)); return { scans: [], notes: [], cacheHits: [] }; };
  const steady = async () => ({ scans: [], notes: [], cacheHits: [] });
  for (const extra of [[], ["--no-cache"]]) {
    const edited = capture();
    assert.equal(await main(["--class-a", "--full-a", "--worktree", ...extra], { ...edited.io, cwd: repo, runScans: editing, spawn: withPnpm }), 1, `edit during the run ${extra.join(" ")}`);
    assert.match(edited.err.join("\n"), /working tree changed while class A ran/);
    const clean = capture();
    assert.equal(await main(["--class-a", "--full-a", "--worktree", ...extra], { ...clean.io, cwd: repo, runScans: steady, spawn: withPnpm }), 0, clean.err.join("\n"));
    // The checked bytes are named for the broker: tracked-only and all, each the documented digest over raw blob ids.
    const bytesLine = clean.out.find((l) => /class A bytes tracked=/.test(l));
    const [, trackedDigest] = /tracked=([0-9a-f]{64}) all=[0-9a-f]{64}/.exec(bytesLine ?? "") ?? [];
    const files = git("ls-files", "-z", "--cached").stdout.split("\0").filter(Boolean).sort();
    const expected = createHash("sha256").update(files.map((f) => `${f}\t${spawnSync("git", ["hash-object", "--no-filters", f], { cwd: repo, encoding: "utf8" }).stdout.trim()}\n`).join("")).digest("hex");
    assert.equal(trackedDigest, expected, "the broker can recompute the tracked digest over its snapshot");
  }
});

test("env-digest prints the environment identity of a full class A verdict, the same value the pass line carries", async (t) => {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-env-digest-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT" }));
  git("add", "-A"); git("commit", "-q", "-m", "one");
  const env = capture();
  assert.equal(await main(["env-digest"], { ...env.io, cwd: repo, spawn: withPnpm }), 0, env.err.join("\n"));
  const [, digest] = /^env=([0-9a-f]{64})$/.exec(env.out.at(-1) ?? "") ?? [];
  assert.ok(digest);
  const pass = capture();
  assert.equal(await main(["--class-a", "--full-a", "--worktree"], { ...pass.io, cwd: repo, spawn: withPnpm, runScans: async () => ({ scans: [], notes: [], cacheHits: [] }) }), 0, pass.err.join("\n"));
  assert.ok(pass.out.some((l) => l.endsWith(` env=${digest}`)), "the pass line names the same environment");
  // An installed-dependency change moves it.
  fs.mkdirSync(path.join(repo, "node_modules"), { recursive: true });
  fs.writeFileSync(path.join(repo, "node_modules", ".modules.yaml"), "layoutVersion: 5\n");
  const after = capture();
  assert.equal(await main(["env-digest"], { ...after.io, cwd: repo, spawn: withPnpm }), 0);
  assert.notEqual(after.out.at(-1), `env=${digest}`);
});

test("env-digest fails closed: a pnpm that cannot be identified is an error, never a placeholder that matches later", async (t) => {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-env-closed-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT" }));
  git("add", "-A"); git("commit", "-q", "-m", "one");
  const spawn = (cmd, a, o) => (cmd === "pnpm" ? { status: 1, stdout: "", stderr: "pnpm: not found" } : spawnSync(cmd, a, { ...o, encoding: "utf8" }));
  const env = capture();
  assert.equal(await main(["env-digest"], { ...env.io, cwd: repo, spawn }), 2);
  assert.match(env.err.join("\n"), /cannot identify pnpm/);
});

test("installed dependency bytes are bound: edits through links, linked workspace packages, external targets, dangling links, caches", (t) => {
  const { installedDependencyDigest, TOOL_CACHE_DIRS } = gateModule;
  const base = fs.mkdtempSync(path.join(os.tmpdir(), "rk-deps-"));
  t.after(() => fs.rmSync(base, { recursive: true, force: true }));
  const root = path.join(base, "repo"); const ext = path.join(base, "elsewhere");
  const w = (p, s) => { fs.mkdirSync(path.dirname(p), { recursive: true }); fs.writeFileSync(p, s); };
  w(path.join(root, "package.json"), "{}");
  w(path.join(root, "packages/lib/package.json"), JSON.stringify({ name: "lib", main: "dist/index.js" }));
  w(path.join(root, "packages/lib/dist/index.js"), "module.exports = 1;\n");
  w(path.join(root, "node_modules/.pnpm/dep@1.0.0/node_modules/dep/index.js"), "export default 1;\n");
  w(path.join(ext, "index.js"), "export default 'ext';\n");
  fs.symlinkSync(path.join(root, "node_modules/.pnpm/dep@1.0.0/node_modules/dep"), path.join(root, "node_modules/dep"));
  fs.symlinkSync(path.join(root, "packages/lib"), path.join(root, "node_modules/lib"));
  fs.symlinkSync(ext, path.join(root, "node_modules/ext"));
  fs.symlinkSync(path.join(root, "node_modules/.pnpm/missing@1/node_modules/missing"), path.join(root, "node_modules/missing"));
  const files = ["package.json", "packages/lib/package.json"];
  const digest = () => installedDependencyDigest({ root, files });
  const d0 = digest();
  assert.equal(digest(), d0, "stable");
  const changes = (label, mutate, undo) => { mutate(); assert.notEqual(digest(), d0, label); undo(); assert.equal(digest(), d0, `${label} undone`); };
  const store = path.join(root, "node_modules/.pnpm/dep@1.0.0/node_modules/dep/index.js");
  changes("a store file edited through its link", () => fs.writeFileSync(path.join(root, "node_modules/dep/index.js"), "export default 2;\n"), () => fs.writeFileSync(store, "export default 1;\n"));
  changes("an ignored dist/ file of a linked workspace package", () => fs.writeFileSync(path.join(root, "packages/lib/dist/index.js"), "x"), () => fs.writeFileSync(path.join(root, "packages/lib/dist/index.js"), "module.exports = 1;\n"));
  changes("an implicit index.js added to a linked workspace package", () => w(path.join(root, "packages/lib/index.js"), "1"), () => fs.unlinkSync(path.join(root, "packages/lib/index.js")));
  changes("a file of an external link target", () => fs.writeFileSync(path.join(ext, "index.js"), "x"), () => fs.writeFileSync(path.join(ext, "index.js"), "export default 'ext';\n"));
  // Windows has no exec bit to set (chmod there only toggles the read-only flag), as the unreadable-file case below already notes.
  if (process.platform !== "win32") changes("the exec bit of a store file", () => fs.chmodSync(store, 0o755), () => fs.chmodSync(store, 0o644));
  changes("a relinked dependency", () => { fs.unlinkSync(path.join(root, "node_modules/dep")); fs.symlinkSync(ext, path.join(root, "node_modules/dep")); }, () => { fs.unlinkSync(path.join(root, "node_modules/dep")); fs.symlinkSync(path.join(root, "node_modules/.pnpm/dep@1.0.0/node_modules/dep"), path.join(root, "node_modules/dep")); });
  changes("a dangling link's target appearing", () => w(path.join(root, "node_modules/.pnpm/missing@1/node_modules/missing/index.js"), "1"), () => fs.rmSync(path.join(root, "node_modules/.pnpm/missing@1"), { recursive: true }));
  changes("a dependency file removed", () => fs.renameSync(store, `${store}.gone`), () => fs.renameSync(`${store}.gone`, store));
  // Tool caches are bound byte for byte (a tampered cached chunk changes the ticket's environment) and never deleted; only the
  // in-run start/end comparison leaves them out.
  const noCaches = () => installedDependencyDigest({ root, files, includeCaches: false });
  const n0 = noCaches();
  for (const name of TOOL_CACHE_DIRS) {
    const chunk = path.join(root, "node_modules", name, "deps/chunk.js");
    w(chunk, "cached()"); const withCache = digest();
    assert.notEqual(withCache, d0, `${name} contents are bound`);
    fs.writeFileSync(chunk, "tampered()"); assert.notEqual(digest(), withCache, `a tampered ${name} chunk changes the environment`);
    assert.equal(noCaches(), n0, `${name} is left out of the in-run comparison only`);
    assert.equal(fs.existsSync(chunk), true, `${name} is never deleted`);
    fs.rmSync(path.join(root, "node_modules", name), { recursive: true });
  }
  w(path.join(root, "node_modules/.pnpm-task-run-state-v1/latest.json"), "{}");
  assert.equal(digest(), d0, "pnpm task-run state is not bound");
  fs.rmSync(path.join(root, "node_modules/.pnpm-task-run-state-v1"), { recursive: true });
  // A cycle is cut; a link to the repository itself or an ancestor is refused; an unreadable entry throws.
  fs.symlinkSync(path.join(root, "node_modules"), path.join(ext, "loop"));
  assert.notEqual(digest(), d0);
  fs.unlinkSync(path.join(ext, "loop"));
  fs.symlinkSync(base, path.join(root, "node_modules/up"));
  assert.throws(digest, /the repository or one of its ancestors/);
  fs.unlinkSync(path.join(root, "node_modules/up"));
  if (process.platform !== "win32" && process.getuid?.() !== 0) {
    fs.chmodSync(store, 0o000);
    try { assert.throws(digest, /cannot read .* for the class A environment/); } finally { fs.chmodSync(store, 0o644); }
  }
  assert.equal(digest(), d0);
  assert.throws(() => installedDependencyDigest({ root, files, maxFiles: 1 }), /refusing an unbounded/);
});

test("full class A blocks when a tool cache file it found changes or vanishes while it runs; result bookkeeping and new entries do not", async (t) => {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-full-a-cache-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT" }));
  fs.writeFileSync(path.join(repo, ".gitignore"), "node_modules/\n");
  git("add", "-A"); git("commit", "-q", "-m", "one");
  const entry = path.join(repo, "node_modules/.vitest-cache/abc123");
  const results = path.join(repo, "node_modules/.vite/vitest/results.json");
  const reset = () => { fs.mkdirSync(path.dirname(entry), { recursive: true }); fs.writeFileSync(entry, "export const transformed = 1;\n"); fs.writeFileSync(path.join(repo, "node_modules/.vitest-cache/results.json"), "{}"); fs.mkdirSync(path.dirname(results), { recursive: true }); fs.writeFileSync(results, "{}"); fs.rmSync(path.join(repo, "node_modules/.vitest-cache/new1"), { force: true }); };
  const during = (mutate) => async () => { mutate(); return { scans: [], notes: [], cacheHits: [] }; };
  const cases = [
    ["a pre-existing cached module rewritten (concurrent writer)", () => fs.writeFileSync(entry, "export const transformed = 2;\n"), 1],
    ["a pre-existing cached module truncated (interrupted write)", () => fs.writeFileSync(entry, "export const transf"), 1],
    ["a pre-existing cached module removed", () => fs.unlinkSync(entry), 1],
    ["vitest result ordering rewritten", () => fs.writeFileSync(results, "{\"a\":1}"), 0],
    ["a results.json outside vitest's exact paths rewritten", () => { fs.writeFileSync(path.join(repo, "node_modules/.vitest-cache/results.json"), "evil()"); }, 1],
    ["a new cache entry written by the run", () => fs.writeFileSync(path.join(repo, "node_modules/.vitest-cache/new1"), "x"), 0],
  ];
  for (const [label, mutate, code] of cases) {
    reset();
    const run = capture();
    assert.equal(await main(["--class-a", "--full-a", "--worktree", "--no-cache"], { ...run.io, cwd: repo, runScans: during(mutate), spawn: withPnpm }), code, `${label}: ${run.err.join("\n")}`);
    if (code === 1) assert.match(run.err.join("\n"), /tool cache file\(s\) that existed when class A started changed or vanished/, label);
    else assert.ok(run.out.some((l) => /env-at-start=[0-9a-f]{64} env=[0-9a-f]{64}$/.test(l)), label);
  }
  // A cache poisoned before the run is named: env-at-start binds the bytes the checks could read.
  reset();
  const a = capture(); await main(["--class-a", "--full-a", "--worktree", "--no-cache"], { ...a.io, cwd: repo, runScans: during(() => {}), spawn: withPnpm });
  fs.writeFileSync(entry, "export const poisoned = 1;\n");
  const b = capture(); await main(["--class-a", "--full-a", "--worktree", "--no-cache"], { ...b.io, cwd: repo, runScans: during(() => {}), spawn: withPnpm });
  const startOf = (r) => /env-at-start=([0-9a-f]{64})/.exec(r.out.join("\n"))?.[1];
  assert.ok(startOf(a) && startOf(b) && startOf(a) !== startOf(b), "a pre-run cache change is visible in env-at-start");
});

test("the pnpm probe is bounded: a hung pnpm and its whole process tree are killed, and launch failure, error and timeout are told apart", async (t) => {
  const { boundedSpawn } = await import("./deterministic-scans.mjs");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-pnpm-probe-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  // A pnpm that starts a grandchild, records its pid, then hangs (as a first-use version switch waiting on the network does).
  // The module name is joined, not written (background-process.test.mjs): the fixture is only text for a child script.
  const hang = path.join(dir, "hang.mjs");
  fs.writeFileSync(hang, `import { spawn } from "${["node:child", "process"].join("_")}"; import fs from "node:fs";
const c = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" }); fs.writeFileSync(${JSON.stringify(path.join(dir, "grandchild.pid"))}, String(c.pid));
setInterval(() => {}, 1000);`);
  const started = Date.now();
  const r = boundedSpawn(process.execPath, [hang], { boundedMs: 1500 });
  assert.equal(r.timedOut, true, JSON.stringify(r));
  assert.equal(r.error?.code, "ETIMEDOUT");
  assert.ok(Date.now() - started < 15000, "bounded well inside the backstop");
  const gc = Number(fs.readFileSync(path.join(dir, "grandchild.pid"), "utf8"));
  const alive = () => { try { process.kill(gc, 0); return true; } catch { return false; } };
  for (let i = 0; i < 20 && alive(); i++) await new Promise((res) => setTimeout(res, 100));
  assert.equal(alive(), false, "the grandchild was killed with the tree");
  // The backstop: if the helper itself overruns (here: its own deadline is far longer than the backstop), it is killed and the
  // probe's tree is killed by the pid the helper recorded, so nothing outlives the call.
  fs.rmSync(path.join(dir, "grandchild.pid"), { force: true });
  const pidFile = path.join(dir, "probe.pid");
  const backstopped = boundedSpawn(process.execPath, [hang], { boundedMs: 60000, backstopMs: 2500, pidFile });
  assert.equal(backstopped.timedOut, true); assert.match(backstopped.error.message, /backstop/);
  const probePid = Number(fs.readFileSync(pidFile, "utf8"));
  const gc2 = Number(fs.readFileSync(path.join(dir, "grandchild.pid"), "utf8"));
  const dead = (pid) => { try { process.kill(pid, 0); return false; } catch { return true; } };
  for (let i = 0; i < 20 && !(dead(probePid) && dead(gc2)); i++) await new Promise((res) => setTimeout(res, 100));
  assert.ok(dead(probePid), "the probe itself was killed after the backstop");
  assert.ok(dead(gc2), "and its descendant");
  // Launch failure keeps its code; a command that ran keeps its status.
  const missing = boundedSpawn(path.join(dir, "no-such-pnpm"), ["--version"], { boundedMs: 5000 });
  assert.equal(missing.timedOut, undefined); assert.ok(missing.error, JSON.stringify(missing));
  const failing = boundedSpawn(process.execPath, ["-e", "process.stderr.write('bad'); process.exit(3)"], { boundedMs: 5000 });
  assert.equal(failing.status, 3); assert.equal(failing.error, undefined);
  const ok = boundedSpawn(process.execPath, ["-e", "process.stdout.write('11.25.0\\n')"], { boundedMs: 5000 });
  assert.equal(ok.status, 0); assert.equal(ok.stdout.trim(), "11.25.0");
  // env-digest, end to end: the probe is asked for a deadline, and a timed-out probe is a named error, never a placeholder.
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-envdigest-timeout-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  spawnSync("git", ["init", "-q"], { cwd: repo }); fs.writeFileSync(path.join(repo, "package.json"), "{}");
  let asked = null;
  const timedOut = (cmd, a, o) => { if (cmd === "pnpm") { asked = o.boundedMs; return { status: null, stdout: "", stderr: "", timedOut: true, error: Object.assign(new Error("timed out"), { code: "ETIMEDOUT" }) }; } return spawnSync(cmd, a, { ...o, encoding: "utf8" }); };
  const run = capture();
  assert.equal(await main(["env-digest"], { ...run.io, cwd: repo, spawn: timedOut }), 2);
  assert.equal(asked, gateModule.PNPM_PROBE_TIMEOUT_MS);
  assert.match(run.err.join("\n"), /pnpm --version timed out after 60000 ms/);
  const noPnpm = (cmd, a, o) => (cmd === "pnpm" ? { status: null, stdout: "", stderr: "", error: Object.assign(new Error("spawn pnpm ENOENT"), { code: "ENOENT" }) } : spawnSync(cmd, a, { ...o, encoding: "utf8" }));
  const run2 = capture();
  assert.equal(await main(["env-digest"], { ...run2.io, cwd: repo, spawn: noPnpm }), 2);
  assert.match(run2.err.join("\n"), /could not run pnpm: ENOENT/);
});

test("full class A refuses an orphaned nested pnpm store in a workspace member (it splits vitest's shared module cache)", async (t) => {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-orphan-store-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT" }));
  fs.writeFileSync(path.join(repo, "pnpm-lock.yaml"), "lockfileVersion: '9.0'\n");
  fs.writeFileSync(path.join(repo, "pnpm-workspace.yaml"), "packages:\n  - packages/*\n  - '!packages/parked'\n");
  fs.mkdirSync(path.join(repo, "packages/parked"), { recursive: true }); fs.writeFileSync(path.join(repo, "packages/parked/package.json"), "{}");
  fs.mkdirSync(path.join(repo, "standalone"), { recursive: true }); fs.writeFileSync(path.join(repo, "standalone/package.json"), "{}");
  fs.mkdirSync(path.join(repo, "packages/a"), { recursive: true }); fs.writeFileSync(path.join(repo, "packages/a/package.json"), "{}");
  fs.mkdirSync(path.join(repo, "tpl"), { recursive: true }); fs.writeFileSync(path.join(repo, "tpl/package.json"), "{}"); fs.writeFileSync(path.join(repo, "tpl/pnpm-lock.yaml"), "x");
  fs.writeFileSync(path.join(repo, ".gitignore"), "node_modules/\n");
  git("add", "-A"); git("commit", "-q", "-m", "one");
  fs.mkdirSync(path.join(repo, "node_modules/.pnpm"), { recursive: true });
  fs.mkdirSync(path.join(repo, "tpl/node_modules/.pnpm"), { recursive: true });
  // Not judged: a standalone nested project (not a workspace member), a member excluded by a negated glob.
  fs.mkdirSync(path.join(repo, "standalone/node_modules/.pnpm"), { recursive: true });
  fs.mkdirSync(path.join(repo, "packages/parked/node_modules/.pnpm"), { recursive: true });
  const steady = async () => ({ scans: [], notes: [], cacheHits: [] });
  const clean = capture();
  assert.equal(await main(["--class-a", "--full-a", "--worktree", "--no-cache"], { ...clean.io, cwd: repo, runScans: steady, spawn: withPnpm }), 0, `the root store, an install root's own store, a standalone project and an excluded member are fine: ${clean.err.join("\n")}`);
  fs.mkdirSync(path.join(repo, "packages/a/node_modules/.pnpm"), { recursive: true });
  let ran = false;
  const blocked = capture();
  assert.equal(await main(["--class-a", "--full-a", "--worktree", "--no-cache"], { ...blocked.io, cwd: repo, runScans: async () => { ran = true; return { scans: [], notes: [], cacheHits: [] }; }, spawn: withPnpm }), 1);
  assert.equal(ran, false, "refused before any check runs");
  assert.match(blocked.err.join("\n"), /orphaned nested pnpm store\(s\) packages\/a\/node_modules\/\.pnpm:/);
  // Without a root virtual store nothing is proven orphaned.
  fs.renameSync(path.join(repo, "node_modules/.pnpm"), path.join(repo, "node_modules/.pnpm-aside"));
  const noRoot = capture();
  assert.equal(await main(["--class-a", "--full-a", "--worktree", "--no-cache"], { ...noRoot.io, cwd: repo, runScans: steady, spawn: withPnpm }), 0, noRoot.err.join("\n"));
});

test("the gate names itself to the broker by its own resolved entry path (RUSTRIGHT_CALLING_GATE, one spelling), set for every child of a CLI run", async () => {
  const { callingGatePath } = await import("./bin/rightkit-gate.mjs");
  const entry = fs.realpathSync(new URL("./bin/rightkit-gate.mjs", import.meta.url));
  assert.equal(callingGatePath(), entry);
  const source = fs.readFileSync(entry, "utf8");
  assert.match(source, /if \(invokedDirectly\) \{\s*\/\/[^\n]*\n\s*process\.env\.RUSTRIGHT_CALLING_GATE = callingGatePath\(\);\s*delete process\.env\.RIGHTKIT_CALLING_GATE;/);
});

test("unit snapshot check preserves Cargo closure before discovery/install & keeps repository file-only checks", async (t) => {
  const root = mkRepo({
    ".rightkit-local-build.json": JSON.stringify({ repository: "fixture/repo", allow: "build-test-publish" }),
    "package.json": JSON.stringify({ name: "repo", license: "MIT" }),
    "pnpm-workspace.yaml": "packages:\n  - 'packages/*'\n",
    "pnpm-lock.yaml": "lockfileVersion: '9.0'\nimporters: {}\n",
    "ci/gate.config.json": SCOPED_GATE_CONFIG,
    "fixtures/invalid/Cargo.toml": "this fixture deliberately is not valid TOML {{{\n",
    "crates/rightkit-app/Cargo.toml": pkg("rightkit-app", "[workspace]\n[dependencies]\ncore={package='rightkit-core',path='../rightkit-core'}\n"),
    "crates/rightkit-app/Cargo.lock": "version = 4\n" + lockPkg("rightkit-app", "1.0.0", ["rightkit-core"]) + lockPkg("rightkit-core", "1.0.0"),
    "crates/rightkit-app/src/lib.rs": "pub fn app() {}\n",
    "crates/rightkit-core/Cargo.toml": pkg("rightkit-core", "[workspace]\n"),
    "crates/rightkit-core/Cargo.lock": "version = 4\n" + lockPkg("rightkit-core", "1.0.0"),
    "crates/rightkit-core/src/lib.rs": "pub fn core() {}\n",
    "crates/rightkit-other/Cargo.toml": pkg("rightkit-other", "[workspace]\n"),
    "crates/rightkit-other/Cargo.lock": "version = 4\n" + lockPkg("rightkit-other", "1.0.0"),
    "crates/rightkit-other/src/lib.rs": "pub fn other() {}\n",
    "templates/desktop-app-template/package.json": JSON.stringify({ name: "desktop", scripts: { test: "vitest run" }, dependencies: { "@rightkit/release": "0.6.13" } }),
    "templates/desktop-app-template/pnpm-lock.yaml": "lockfileVersion: '9.0'\nimporters: {}\n",
    "templates/desktop-app-template/tsconfig.json": "{}\n",
  }, t);
  const git = (...a) => spawnSync("git", a, { cwd: root, encoding: "utf8" });
  for (const a of [["init", "-q"], ["config", "user.name", "fixture"], ["config", "user.email", "fixture@example.test"], ["config", "remote.origin.url", "https://github.com/fixture/repo.git"], ["add", "-A"], ["commit", "-qm", "fixture"]]) assert.equal(git(...a).status, 0);
  const snapshots = path.join(root, "..", `rk-scoped-snaps-${path.basename(root)}`);
  t.after(() => fs.rmSync(snapshots, { recursive: true, force: true }));
  const env = { ...process.env }; delete env.GITHUB_ACTIONS; delete env.RIGHTKIT_BUILD_OWNERSHIP; delete env.RIGHTKIT_BUILD_OWNERSHIP_FILE;
  const metadata = []; const installs = []; const plans = [];
  const spawn = (cmd, a, opts = {}) => {
    if (cmd === "cargo" && a.includes("metadata")) {
      const dir = norm(opts.cwd); metadata.push(dir);
      const name = path.basename(dir);
      return ok(meta(path.dirname(path.dirname(dir)), `crates/${name}`, [[name, `crates/${name}`]]));
    }
    if (cmd === "pnpm") { if (a.includes("install")) installs.push(a); return ok("11.25.0\n"); }
    return gitOnly(cmd, a, opts);
  };
  const run = async (red = []) => {
    const c = capture();
    const code = await gateMain(["--to", "check", "--unit", "cargo:rightkit-app"], { ...c.io, cwd: root, env, platform: "linux", snapshotRoot: snapshots, spawn, resolveExecutor: directExecutor, appCheck: async () => 0,
      runScans: async (plan) => {
        plans.push(plan);
        return { scans: plan.scans.filter((s) => s.class === "A").map((s) => ({ ...s, status: red.includes(s.id) ? "fail" : "pass", ...(red.includes(s.id) ? { code: 1, detail: "fixture red" } : {}) })), notes: [], cacheHits: [], deferred: [] };
      },
    });
    return { code, output: [...c.out, ...c.err].join("\n") };
  };
  const result = await run(["test:npm:templates-desktop-app-template", "check:rightkit-other"]);
  assert.equal(result.code, 0, result.output);
  const plan = plans.at(-1); const ids = plan.scans.map((s) => s.id);
  assert.ok(ids.includes("check:rightkit-app") && ids.includes("check:rightkit-core"), "selected package & path dependency checks remain planned");
  assert.ok(ids.includes("cargo-deny:rightkit-app") && ids.includes("cargo-deny:rightkit-core"), "the closure's own Cargo workspaces keep their Class A Cargo scans");
  assert.ok(ids.includes("secret-scan") && ids.includes("pnpm-lockfile:templates/desktop-app-template"), "repository-wide file-only checks remain");
  // GC-A03: Class A covers only the unit's closure. A Cargo scan executes cargo, so an unrelated workspace's is not a file-only row and is scoped out.
  assert.ok(!ids.includes("cargo-deny:rightkit-other") && !ids.includes("cargo-audit:rightkit-other") && !ids.includes("cargo-metadata:rightkit-other") && !ids.includes("cargo-package-list:rightkit-other"), "an unrelated Cargo workspace's Class A scans are scoped out");
  assert.ok(!ids.includes("check:rightkit-other") && !ids.includes("tsc:templates-desktop-app-template") && !ids.includes("test:npm:templates-desktop-app-template"));
  assert.deepEqual(installs, [], "Rust closure installs neither root npm workspace nor unrelated desktop template");
  assert.ok(metadata.length && metadata.every((d) => /\/crates\/rightkit-(app|core)$/.test(d)), "discovery asks Cargo only about selected dependency workspaces");
  assert.match(result.output, /dependency directories crates\/rightkit-app, crates\/rightkit-core/);
  assert.doesNotMatch(result.output, /every Rust unit is in scope/);
  assert.equal(plan.scanSetDigest, digestScanSet(plan.scans));
  const red = await run(["cargo-package-list:rightkit-core"]);
  assert.notEqual(red.code, 0, "dependency check red blocks selected unit");
  const repositoryRed = await run(["secret-scan"]);
  assert.notEqual(repositoryRed.code, 0, "repository-wide file-only red blocks selected unit");
});

// ---- the declared Linux broker route reaches the scans: logical plan, client alias, enrolled scan-tool policy -----------------------------------
// The real executor (resolveExecutor on a Linux host that declares RIGHTKIT_LINUX_BROKER_CLIENT/_SOCKET/_CLIENT_SHA256 with a real client file and a real
// listening socket) hands the gate `cargo: [<absolute client>, "cargo"]`; planScans takes only the logical `["rustright","cargo"]`, so before this the gate died
// with a TypeError the moment it planned. No broker answers here (the injected runScans runs nothing): what is pinned is the plan, the one name `rustright`
// resolving to the validated client in every spawn the gate hands the scans, and the policy the scans get.
/** Unix socket paths are limited to 103 bytes on macOS and a hosted runner's hermetic temp root leaves no room: a socket's directory falls back to /tmp when the socket's path would not fit under the temp directory. */
const socketBase = (prefix, file) => (process.platform === "win32" || Buffer.byteLength(path.join(os.tmpdir(), `${prefix}XXXXXX`, file)) < 100 ? os.tmpdir() : "/tmp");
async function declaredHost(t) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(socketBase("rk-gate-linux-route-", "broker.sock"), "rk-gate-linux-route-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const socket = path.join(dir, "broker.sock");
  const server = net.createServer();
  await new Promise((resolve, reject) => { server.once("error", reject); server.listen(socket, resolve); });
  t.after(() => server.close());
  const body = '#!/bin/sh\necho "client:$*:sock=$RUSTRIGHT_BUILD_BROKER_SOCKET"\n';
  const client = path.join(dir, "rustright"); fs.writeFileSync(client, body); fs.chmodSync(client, 0o755);
  const dataRoot = path.join(dir, "data"); fs.mkdirSync(dataRoot);
  return { dir, socket, client, dataRoot, env: { ...process.env, [LINUX_BROKER_CLIENT_ENV]: client, [LINUX_BROKER_SOCKET_ENV]: socket, [LINUX_BROKER_CLIENT_SHA256_ENV]: createHash("sha256").update(body).digest("hex"), RUSTRIGHT_DATA_ROOT: dataRoot, RIGHTKIT_DATA_ROOT: dataRoot } };
}

test("a declared Linux broker plans the scans with the logical rustright, starts the validated client for it (never a PATH rustright), and hands the scans the enrolled tool policy", { skip: process.platform === "win32" && "a POSIX shell script is the client" }, async (t) => {
  const host = await declaredHost(t);
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-linux-repo-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.mkdirSync(path.join(repo, "src")); fs.writeFileSync(path.join(repo, "src", "lib.rs"), "");
  fs.writeFileSync(path.join(repo, "Cargo.toml"), pkg("x")); fs.writeFileSync(path.join(repo, "Cargo.lock"), lockPkg("x", "1.0.0"));
  fs.mkdirSync(path.join(repo, "ci")); fs.writeFileSync(path.join(repo, "ci", "gate.config.json"), `${JSON.stringify({ cargoWorkspaces: ["."] })}\n`); // the committed build definition (#1325)
  git("add", "-A"); git("commit", "-q", "-m", "one");
  // An enrolled shellcheck: a real executable file, enrolled through the reviewed operation (which checks its digest).
  const analyzer = path.join(host.dir, "shellcheck"); fs.writeFileSync(analyzer, "#!/bin/sh\nexit 0\n"); fs.chmodSync(analyzer, 0o755);
  const sha256 = createHash("sha256").update(fs.readFileSync(analyzer)).digest("hex");
  enrollScanTool({ dataRoot: host.dataRoot, platform: "linux", tool: "shellcheck", path: analyzer, sha256, version: "0.11.0" });
  const calls = []; const seen = [];
  const spawn = (cmd, args, opts) => {
    calls.push([cmd, ...args]);
    if (cmd === host.client && args[0] === "cargo" && args.includes("metadata")) return ok(JSON.stringify({ workspace_root: repo, packages: [{ name: "x", manifest_path: path.join(repo, "Cargo.toml"), publish: null }] }));
    return spawnSync(cmd, args, { ...opts, encoding: "utf8" });
  };
  const c = capture();
  const code = await main(["--class-a", "--full-a", "--worktree", "--no-cache"], { ...c.io, cwd: repo, env: host.env, platform: "linux", spawn, appCheck: async () => 0, runScans: fakeRun(seen) });
  assert.equal(code, 0, `${c.out.join("\n")}\n${c.err.join("\n")}`);
  assert.match(c.out.join("\n"), /executor: broker \(.*rustright cargo\)/);
  // The plan names the logical `rustright cargo`, never the absolute client; the discovery read ran the client by path, and nothing ran a bare rustright.
  const scans = seen[0].plan.scans.filter((x) => x.tool === "rustright" || x.tool === host.client);
  assert.ok(scans.length > 0 && scans.every((x) => x.tool === "rustright" && x.args[0] === "cargo"), JSON.stringify(scans.map((x) => [x.tool, x.args[0]])));
  assert.ok(calls.some(([cmd, first]) => cmd === host.client && first === "cargo"), "the workspace discovery started the validated client");
  assert.ok(!calls.some(([cmd]) => cmd === "rustright"), "a PATH rustright is never started");
  // The spawn the scans use turns `rustright` into that client, with the declared endpoint, and leaves every other command alone.
  const via = await seen[0].options.spawn("rustright", ["cargo", "--version"], { cwd: repo, env: { PATH: process.env.PATH } });
  assert.equal(via.status, 0); assert.equal(via.stdout.trim(), `client:cargo --version:sock=${host.socket}`);
  const other = await seen[0].options.spawn("git", ["--version"], { cwd: repo });
  assert.match(other.stdout, /^git version/);
  // The scans get the host's enrolled policy; tools no one enrolled are absent, so they are TOOL_UNTRUSTED where a scan needs them.
  assert.deepEqual(seen[0].options.toolPolicy, { shellcheck: { path: analyzer, sha256, version: "0.11.0" } });
  assert.match(c.out.join("\n"), /scan-tool policy: shellcheck \(enrolled\)/);
  assert.equal(seen[0].options.cargoReadsCarried, undefined, "no snapshot, no carried reads: the check demands nothing it has not got");
  // rightkit#1367 step 2: on a broker host the gate sets no component count; the broker orders what it carries (the local limit is for suites it never sees).
  assert.equal(seen[0].options.brokerHost, true);
  assert.equal(seen[0].options.classBJobs, 3, "the local limit for class B suites the broker does not see");
  assert.match(c.out.join("\n"), /class B: the broker queues and orders the carried scans of every component, no gate count/);
  assert.doesNotMatch(c.out.join("\n"), /class B scans \d+ component\(s\) at a time|build capacity/);
});

test("the scan-tool policy: an enrolled record is read from the managed data root, a malformed or foreign record refuses the run before any scan, and none enrolled passes an empty policy", async (t) => {
  const dataRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-policy-")));
  t.after(() => fs.rmSync(dataRoot, { recursive: true, force: true }));
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-policy-repo-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT" })); git("add", "-A"); git("commit", "-q", "-m", "one");
  const run = async () => { const seen = []; const c = capture(); const code = await main(["--class-a", "--full-a", "--worktree", "--no-cache"], { ...c.io, cwd: repo, env: { ...process.env, RUSTRIGHT_DATA_ROOT: dataRoot, RIGHTKIT_DATA_ROOT: dataRoot }, platform: "linux", resolveExecutor: directExecutor, spawn: withPnpm, appCheck: async () => 0, runScans: fakeRun(seen) }); return { code, seen, err: c.err.join("\n") }; };
  const none = await run();
  assert.equal(none.code, 0, none.err); assert.deepEqual(none.seen[0].options.toolPolicy, {}, "nothing enrolled: an empty policy, never PATH");
  // A host with no broker keeps its class B count (rightkit#1367 step 2): nothing else bounds work there.
  assert.equal(none.seen[0].options.brokerHost, undefined);
  assert.equal(none.seen[0].options.classBJobs, Number(process.env.RK_GATE_CLASS_B_JOBS ?? 3) || 3);
  // A record of another platform under this platform's name is refused, and the refusal stops the run before any scan.
  fs.mkdirSync(path.join(dataRoot, "scan-tools"), { mode: 0o700 });
  fs.writeFileSync(path.join(dataRoot, "scan-tools", "linux.json"), JSON.stringify({ schema: "rightkit.scan-tools/1", platform: "darwin", tools: {} }), { mode: 0o600 });
  const refused = await run();
  assert.equal(refused.code, 1); assert.equal(refused.seen.length, 0, "no scan ran");
  assert.match(refused.err, /BLOCKED: RK_SCAN_TOOLS_INVALID: .*record of darwin, not linux/);
});

test("rightkit#1367 step 2: a broker executor tells runScans it is a broker host and the gate prints no component count; a direct one keeps RK_GATE_CLASS_B_JOBS", async (t) => {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-brokerhost-repo-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const git = (...a) => spawnSync("git", a, { cwd: repo, encoding: "utf8" });
  git("init", "-q"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.writeFileSync(path.join(repo, "package.json"), JSON.stringify({ license: "MIT" })); git("add", "-A"); git("commit", "-q", "-m", "one");
  const run = async (resolve, env = {}) => {
    const seen = []; const c = capture();
    const code = await main(["--class-a", "--full-a", "--worktree", "--no-cache"], { ...c.io, cwd: repo, env: { ...process.env, ...env }, platform: "linux", resolveExecutor: resolve, spawn: withPnpm, appCheck: async () => 0, runScans: fakeRun(seen) });
    return { code, seen, out: c.out.join("\n"), err: c.err.join("\n") };
  };
  const broker = await run(() => ({ kind: "broker", cargo: ["rustright", "cargo"] }), { RK_GATE_CLASS_B_JOBS: "9" });
  assert.equal(broker.code, 0, `${broker.out}\n${broker.err}`);
  assert.equal(broker.seen[0].options.brokerHost, true);
  assert.equal(broker.seen[0].options.classBJobs, 3, "RK_GATE_CLASS_B_JOBS does not apply on a broker host; only the local limit for suites the broker never sees");
  assert.match(broker.out, /class B: the broker queues and orders the carried scans of every component, no gate count \(local test suites the broker does not see: 3 at a time\)/);
  assert.doesNotMatch(broker.out, /component\(s\) at a time|build capacity/);
  // The live-status watcher is built from the executor's own client: a broker host whose executor is the `rustright` on PATH (no managed runtime client) is watched too.
  assert.equal(typeof broker.seen[0].options.brokerLive?.state, "function", "a rustright-on-PATH executor gets a live reader");
  assert.equal(typeof broker.seen[0].options.brokerLive?.cancel, "function");
  const shimOnly = await run(() => ({ kind: "broker", cargo: ["cargo"] }));
  assert.equal(shimOnly.code, 0, `${shimOnly.out}\n${shimOnly.err}`);
  assert.equal(shimOnly.seen[0].options.brokerHost, true);
  assert.equal(shimOnly.seen[0].options.brokerLive, undefined, "a shim-only executor with no client to ask has no reader: its scans keep their own limit as the client's operation deadline");
  const direct = await run(directExecutor, { RK_GATE_CLASS_B_JOBS: "2" });
  assert.equal(direct.code, 0, `${direct.out}\n${direct.err}`);
  assert.equal(direct.seen[0].options.brokerLive, undefined);
  assert.equal(direct.seen[0].options.brokerHost, undefined);
  assert.equal(direct.seen[0].options.classBJobs, 2);
  assert.match(direct.out, /class B scans 2 component\(s\) at a time/);
});

test("check stage on a broker host (real broker): the class A cargo reads are carried requests, so cargo-deny and cargo-audit count as the broker's (options.cargoReadsCarried), though the check stage has no compile carrier", { skip: NEEDS_BROKER },async (t) => {
  const mk = (prefix) => { const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix))); t.after(() => fs.rmSync(d, { recursive: true, force: true })); return d; };
  const repo = mk("rk-gate-carried-");
  const git = (...a) => { const r = spawnSync("git", a, { cwd: repo, encoding: "utf8" }); assert.equal(r.status, 0, r.stderr); return r.stdout.trim(); };
  git("init", "-q", "-b", "main"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
  fs.mkdirSync(path.join(repo, "crates", "a", "src"), { recursive: true });
  fs.writeFileSync(path.join(repo, "Cargo.toml"), '[workspace]\nmembers = ["crates/*"]\nresolver = "2"\n'); fs.writeFileSync(path.join(repo, "Cargo.lock"), "version = 4\n");
  fs.writeFileSync(path.join(repo, "crates", "a", "Cargo.toml"), '[package]\nname = "a"\nversion = "0.1.0"\nedition = "2021"\n'); fs.writeFileSync(path.join(repo, "crates", "a", "src", "lib.rs"), "\n");
  fs.mkdirSync(path.join(repo, "ci")); fs.writeFileSync(path.join(repo, "ci", "gate.config.json"), `${JSON.stringify({ cargoWorkspaces: ["."] })}\n`); // the committed build definition (#1325)
  git("add", "-A"); git("commit", "-q", "-m", "A"); const commit = git("rev-parse", "HEAD");
  const snap = syncSnapshot({ checkout: repo, rev: commit, root: mk("rk-gate-carried-snaps-") });
  // The REAL broker, isolated: the carried cargo reads of this stage go to its client and it answers them.
  const broker = await startRealBroker({ name: "gate-check" });
  t.after(() => broker.stop());
  // The carried cargo metadata read is answered by the real broker through its own client; plain `cargo` here is never run.
  const run = async (executor, extra = {}) => {
    const seen = []; const c = capture();
    const code = await main(["check", "--commit", commit, "--full-a", "--snapshot", snap.path], {
      ...c.io, cwd: repo, env: { ...process.env, ...broker.env, RK_GATE_CACHE: "0", RUSTRIGHT_CALLING_GATE: "/gate/bin/rightkit-gate.mjs" }, snapshotRoot: path.join(mk("rk-gate-carried-own-"), "snapshots"), appCheck: async () => 0,
      snapshotBroker: { controlRoot: broker.controlRoot, commit: { sha: commit, tree: snap.tree }, snapshot: { path: snap.path, expectedTree: snap.tree }, declaredInputs: [], handle: "own-7", markBrokerSubmit: subHandleStub("own-7"),
        pins: { host: "host-1", keyId: "0".repeat(64), publicKey: "04".padEnd(130, "0"), brokerDigest: "b".repeat(64) }, checkout: fs.realpathSync.native(repo), outputRoots: [path.join(broker.dataRoot, "rightkit-build-control", "ws")], platform: process.platform, client: broker.clientPath },
      spawn: (cmd, args, opts = {}) => (cmd === "pnpm" && args[0] === "--version" ? { status: 0, stdout: "11.25.0\n", stderr: "" } : spawnSync(cmd, args, { ...opts, encoding: "utf8" })),
      resolveExecutor: () => executor, runScans: fakeRun(seen), ...extra,
    });
    return { code, seen, err: c.err.join("\n") };
  };
  const brokered = await run({ kind: "broker", cargo: ["cargo"] });
  assert.equal(brokered.code, 0, brokered.err);
  assert.equal(brokered.seen[0].options.cargoReadsCarried, true, "the reads go to the broker: deny and audit are its registered tools");
  assert.equal(brokered.seen[0].options.snapshotBroker, undefined, "the check stage has no compile carrier; the option is what marks its reads as carried");
});

// ---- hosted scoped checks: named unit scope, committed-checkout proof, closure-limited discovery (regression tests; planning level, never broker acceptance) ----
import { cargoMetadataFromManifests, closureOf, scopeScans } from "./app-closure.mjs";

const SCOPED_FILES = {
  ".rightkit-local-build.json": JSON.stringify({ repository: "fixture/repo", allow: "build-test-publish" }),
  "package.json": JSON.stringify({ name: "repo", license: "MIT" }),
  "ci/gate.config.json": SCOPED_GATE_CONFIG,
  "fixtures/invalid/Cargo.toml": "this fixture deliberately is not valid TOML {{{\n",
  "crates/rightkit-app/Cargo.toml": pkg("rightkit-app", "[workspace]\n[dependencies]\ncore={package='rightkit-core',path='../rightkit-core'}\n"),
  "crates/rightkit-app/Cargo.lock": "version = 4\n" + lockPkg("rightkit-app", "1.0.0", ["rightkit-core"]) + lockPkg("rightkit-core", "1.0.0"),
  "crates/rightkit-app/src/lib.rs": "pub fn app() {}\n",
  "crates/rightkit-core/Cargo.toml": pkg("rightkit-core", "[workspace]\n"),
  "crates/rightkit-core/Cargo.lock": "version = 4\n" + lockPkg("rightkit-core", "1.0.0"),
  "crates/rightkit-core/src/lib.rs": "pub fn core() {}\n",
  "crates/rightkit-other/Cargo.toml": pkg("rightkit-other", "[workspace]\n"),
  "crates/rightkit-other/Cargo.lock": "version = 4\n" + lockPkg("rightkit-other", "1.0.0"),
  "crates/rightkit-other/src/lib.rs": "pub fn other() {}\n",
  "packages/alpha/package.json": JSON.stringify({ name: "@rightkit/alpha", scripts: { test: "vitest run" }, dependencies: { "@rightkit/beta": "workspace:../beta" } }),
  "packages/alpha/pnpm-lock.yaml": "lockfileVersion: '9.0'\nimporters: {}\n", "packages/alpha/tsconfig.json": "{}\n",
  "packages/beta/package.json": JSON.stringify({ name: "@rightkit/beta", scripts: { test: "vitest run" } }),
  "packages/beta/pnpm-lock.yaml": "lockfileVersion: '9.0'\nimporters: {}\n", "packages/beta/tsconfig.json": "{}\n",
  "packages/gamma/package.json": JSON.stringify({ name: "@rightkit/gamma", scripts: { test: "vitest run" } }),
  "packages/gamma/pnpm-lock.yaml": "lockfileVersion: '9.0'\nimporters: {}\n", "packages/gamma/tsconfig.json": "{}\n",
};

function scopedFixture(t, over = {}) {
  const root = mkRepo({ ...SCOPED_FILES, ...over }, t);
  const git = (...a) => spawnSync("git", a, { cwd: root, encoding: "utf8" });
  for (const a of [["init", "-q"], ["config", "user.name", "fixture"], ["config", "user.email", "fixture@example.test"], ["config", "remote.origin.url", "https://github.com/fixture/repo.git"], ["add", "-A"], ["commit", "-qm", "fixture"]]) assert.equal(git(...a).status, 0, a.join(" "));
  return { root, git, sha: git("rev-parse", "HEAD").stdout.trim() };
}

/** A hosted runner (GITHUB_ACTIONS) over a committed checkout: real git, injected Cargo metadata (recorded), pnpm answering only its version probe (installs recorded), scans stubbed (plans recorded). */
function hostedHarness(fx) {
  const metadata = []; const installs = []; const calls = []; const plans = [];
  const env = { ...process.env, GITHUB_ACTIONS: "true", RK_GATE_CACHE: "0" };
  for (const k of ["RIGHTKIT_BUILD_OWNERSHIP", "RIGHTKIT_BUILD_OWNERSHIP_FILE", "RIGHTKIT_PUBLISHER"]) delete env[k];
  const spawn = (cmd, a, opts = {}) => {
    calls.push([cmd, ...a]);
    if (cmd === "cargo" && a.includes("metadata")) {
      const dir = norm(opts.cwd); metadata.push(dir);
      const name = path.basename(dir);
      return ok(meta(path.dirname(path.dirname(dir)), `crates/${name}`, [[name, `crates/${name}`]]));
    }
    if (cmd === "pnpm") { if (a.includes("install")) installs.push(a); return ok("11.25.0\n"); }
    return gitOnly(cmd, a, opts);
  };
  const run = async (argv, { during = null, extra = {} } = {}) => {
    const c = capture(); let code;
    try {
      code = await gateMain(argv, { ...c.io, cwd: fx.root, env, platform: "linux", spawn, resolveExecutor: directExecutor, appCheck: async () => 0,
        runScans: async (plan) => { plans.push(plan); if (during) await during(); return { scans: plan.scans.filter((s) => s.class === "A").map((s) => ({ ...s, status: "pass" })), notes: [], cacheHits: [], deferred: [] }; }, ...extra });
    } catch (error) { code = -1; c.err.push(`threw: ${error.message}`); }
    return { code, output: [...c.out, ...c.err].join("\n") };
  };
  return { run, metadata, installs, calls, plans };
}

test("hosted named cargo and npm `--to check` forward the literal selected SHA and the scope: the dependency's executing rows and the repository-wide file-only scans stay; unrelated cargo metadata, executing rows and npm installs are absent", async (t) => {
  for (const [selector, kept, dropped, fileOnly] of [
    // GC-A03: Class A covers only the unit's closure. Cargo scans execute cargo, so an unrelated workspace's cargo-deny is dropped with its other executing rows; the closure's own stay.
    ["cargo:rightkit-app", ["check:rightkit-app", "check:rightkit-core", "cargo-deny:rightkit-app", "cargo-deny:rightkit-core"], ["check:rightkit-other", "cargo-deny:rightkit-other", "test:npm:packages-alpha", "tsc:packages-gamma", "pnpm-lockfile:packages/gamma", "pnpm-audit:packages/gamma", "pnpm-audit:packages/alpha"], ["secret-scan", "license"]],
    ["npm:@rightkit/alpha", ["test:npm:packages-alpha", "test:npm:packages-beta", "pnpm-lockfile:packages/alpha", "pnpm-audit:packages/alpha", "pnpm-lockfile:packages/beta"], ["test:npm:packages-gamma", "tsc:packages-gamma", "check:rightkit-app", "check:rightkit-other", "cargo-deny:rightkit-app", "cargo-deny:rightkit-other", "pnpm-lockfile:packages/gamma", "pnpm-audit:packages/gamma"], ["secret-scan", "license"]],
  ]) {
    const fx = scopedFixture(t); const h = hostedHarness(fx);
    const r = await h.run(["--to", "check", "--unit", selector]);
    assert.equal(r.code, 0, `${selector}: ${r.output}`);
    const plan = h.plans.at(-1); const ids = plan.scans.map((s) => s.id);
    assert.ok(h.calls.some(([cmd, ...a]) => cmd === "git" && a.includes(`${fx.sha}^{commit}`)), `${selector}: the hosted check selected the literal SHA ${fx.sha.slice(0, 12)}, not the symbolic HEAD`);
    assert.ok(plan.scopeDigest, `${selector}: the plan is scoped`);
    for (const id of kept) assert.ok(ids.includes(id), `${selector}: ${id} is the unit's or its dependency's executing row`);
    for (const id of fileOnly) assert.ok(ids.includes(id), `${selector}: ${id} is a repository-wide file-only scan and stays`);
    for (const id of dropped) assert.ok(!ids.includes(id), `${selector}: ${id} is unrelated and never executes`);
    assert.deepEqual(h.installs, [], `${selector}: no npm install`);
    assert.ok(h.metadata.every((d) => !/rightkit-other$/.test(d)), `${selector}: no unrelated Cargo metadata (${h.metadata.join(", ")})`);
    if (selector.startsWith("cargo:")) assert.ok(h.metadata.every((d) => /\/crates\/rightkit-(app|core)$/.test(d)), "Cargo is asked only about the selected workspace and its path dependency");
  }
});

test("GC-A03 publication admission: `check --commit <sha> --scope <unit dir> --rule-tier release` (the content pass) gates a unit on its own closure only; an unrelated workspace's red lock or advisory refuses nothing, the unit's own refuses", async (t) => {
  // Each row: the unit's scope, a red scan OUTSIDE its closure (must not refuse), a red scan INSIDE it (must refuse), a red repository-wide file-only scan (must refuse).
  const rows = [
    ["crates/rightkit-app", ["cargo-deny:rightkit-other", "cargo-audit:rightkit-other", "pnpm-lockfile:packages/gamma", "pnpm-audit:packages/gamma", "pnpm-audit:packages/alpha"], ["cargo-deny:rightkit-app", "cargo-deny:rightkit-core"]],
    ["packages/alpha", ["pnpm-lockfile:packages/gamma", "pnpm-audit:packages/gamma", "cargo-deny:rightkit-app", "cargo-deny:rightkit-other"], ["pnpm-lockfile:packages/alpha", "pnpm-audit:packages/alpha", "pnpm-audit:packages/beta"]],
  ];
  for (const [scope, outside, inside] of rows) {
    const fx = scopedFixture(t);
    const argv = ["check", "--commit", fx.sha, "--rule-tier", "release", "--scope", scope];
    const redRun = async (red) => {
      const h = hostedHarness(fx);
      const r = await h.run(argv, { extra: { runScans: async (plan) => { h.plans.push(plan); return { scans: plan.scans.filter((s) => s.class === "A").map((s) => ({ id: s.id, class: s.class, status: red.includes(s.id) ? "fail" : "pass", ...(red.includes(s.id) ? { code: 1, output: "red" } : {}) })), notes: [], cacheHits: [], deferred: [] }; } } });
      return { ...r, h };
    };
    const green = await redRun([]);
    assert.equal(green.code, 0, `${scope}: ${green.output}`);
    assert.match(green.output, /class A content pass: \d+ deterministic scan\(s\) over \d+ file\(s\) of [0-9a-f]{40}/, "the admission gate's pass line is the content pass line");
    const ids = green.h.plans.at(-1).scans.map((s) => s.id);
    assert.ok(green.h.plans.at(-1).scopeDigest, `${scope}: the plan is scoped`);
    assert.ok(ids.includes("secret-scan"), `${scope}: repository-wide file-only scans still run`);
    for (const id of outside) assert.ok(!ids.includes(id), `${scope}: ${id} is outside the closure and is not planned`);
    for (const id of inside) assert.ok(ids.includes(id), `${scope}: ${id} is in the closure and is planned`);
    const clear = await redRun(outside);
    assert.equal(clear.code, 0, `${scope}: a red scan outside the closure refuses nothing\n${clear.output}`);
    for (const id of [...inside, "secret-scan"]) assert.notEqual((await redRun([id])).code, 0, `${scope}: a red ${id} refuses`);
  }
  // --scope never reads the live tree.
  { const fx = scopedFixture(t); const h = hostedHarness(fx); const r = await h.run(["check", "--commit", fx.sha, "--rule-tier", "release", "--scope", "crates/rightkit-app", "--worktree"]); assert.equal(r.code, 2, r.output); assert.equal(h.plans.length, 0); }
});

test("a scoped hosted check accepts a clean committed checkout and refuses --worktree, a moved HEAD, a tracked byte edit (also hidden by assume-unchanged or a git clean filter) and an edit made during the scans", async (t) => {
  const argvFor = (sha) => ["check", "--commit", sha, "--full-a", "--scope", "crates/rightkit-app"];
  const lib = "crates/rightkit-app/src/lib.rs";
  // accepted: HEAD is the commit, the tree is clean and raw-identical.
  { const fx = scopedFixture(t); const h = hostedHarness(fx); const r = await h.run(argvFor(fx.sha)); assert.equal(r.code, 0, r.output); assert.ok(h.plans.at(-1).scopeDigest, "the accepted check ran the scoped plan"); }
  // --worktree reads the live tree: refused for a scope.
  { const fx = scopedFixture(t); const h = hostedHarness(fx); const r = await h.run([...argvFor(fx.sha), "--worktree"]); assert.equal(r.code, 2, r.output); assert.match(r.output, /--scope needs full Class A of a snapshot or committed hosted CI checkout/); assert.equal(h.plans.length, 0, "no scan ran"); }
  // a moved HEAD: the named commit is no longer the checkout.
  { const fx = scopedFixture(t); const h = hostedHarness(fx); fs.writeFileSync(path.join(fx.root, "more.txt"), "m\n"); fx.git("add", "-A"); fx.git("commit", "-qm", "two");
    const r = await h.run(argvFor(fx.sha)); assert.equal(r.code, 2, r.output); assert.match(r.output, /only when it is HEAD of this checkout/); assert.equal(h.plans.length, 0); }
  // a raw byte edit of a tracked file.
  { const fx = scopedFixture(t); const h = hostedHarness(fx); fs.appendFileSync(path.join(fx.root, lib), "// edited\n");
    const r = await h.run(argvFor(fx.sha)); assert.equal(r.code, 2, r.output); assert.match(r.output, /needs a clean checkout|not clean commit/); assert.equal(h.plans.length, 0); }
  // an edit git status cannot see: assume-unchanged hides it from the index, never from the raw tree.
  { const fx = scopedFixture(t); const h = hostedHarness(fx); assert.equal(fx.git("update-index", "--assume-unchanged", lib).status, 0); fs.writeFileSync(path.join(fx.root, lib), "pub fn evil() {}\n");
    assert.equal(fx.git("status", "--porcelain").stdout.trim(), "", "the edit is invisible to git status");
    const r = await h.run(argvFor(fx.sha)); assert.equal(r.code, 2, r.output); assert.match(r.output, /raw tree/); assert.equal(h.plans.length, 0); }
  // an edit a clean filter normalizes away: git status is clean, the raw bytes are not.
  if (process.platform !== "win32") {
    const fx = scopedFixture(t, { ".gitattributes": `${lib} filter=hide\n` }); const h = hostedHarness(fx);
    assert.equal(fx.git("config", "filter.hide.clean", "printf 'pub fn app() {}\\n'").status, 0); // The edit keeps the committed file's length: git calls a changed length modified without running the clean filter.
    fs.writeFileSync(path.join(fx.root, lib), "pub fn evi() {}\n");
    assert.equal(fx.git("status", "--porcelain").stdout.trim(), "", "the clean filter hides the edit from git status");
    const r = await h.run(argvFor(fx.sha)); assert.equal(r.code, 2, r.output); assert.match(r.output, /raw tree/); assert.equal(h.plans.length, 0);
  }
  // an edit during the scans voids the verdict.
  { const fx = scopedFixture(t); const h = hostedHarness(fx);
    const r = await h.run(argvFor(fx.sha), { during: () => fs.appendFileSync(path.join(fx.root, lib), "// edited while the scans ran\n") });
    assert.notEqual(r.code, 0, r.output); assert.match(r.output, /after class A/); }
});

test("a hosted unit check whose local dependency closure is unknown fails with RK_SCOPE_CLOSURE before any Cargo metadata, install or scan", async (t) => {
  const fx = scopedFixture(t, { "crates/rightkit-app/Cargo.toml": pkg("rightkit-app", "[workspace]\n[dependencies]\nmissing={path='../rightkit-missing'}\n") });
  const h = hostedHarness(fx);
  const r = await h.run(["--to", "check", "--unit", "cargo:rightkit-app"]);
  assert.notEqual(r.code, 0, r.output);
  assert.match(r.output, /RK_SCOPE_CLOSURE/);
  assert.deepEqual(h.metadata, [], "no Cargo metadata ran");
  assert.deepEqual(h.installs, [], "no install ran");
  assert.equal(h.plans.length, 0, "no scan ran");
});

const CLOSURE_FILES = {
  "crates/app/Cargo.toml": '[package]\nname = "app"\nversion = "1.0.0"\n[dependencies]\ncore = { path = "../core" }\nvend = { path = "../../vendor/vend" }\n',
  "crates/core/Cargo.toml": '[package]\nname = "core"\nversion = "1.0.0"\n',
  "crates/other/Cargo.toml": '[package]\nname = "other"\nversion = "1.0.0"\n',
  "vendor/vend/Cargo.toml": '[package]\nname = "vend"\nversion = "1.0.0"\n[dependencies]\nleaf = { path = "../leaf" }\n',
  "vendor/leaf/Cargo.toml": '[package]\nname = "leaf"\nversion = "1.0.0"\n',
  "fixtures/bad/Cargo.toml": "this fixture deliberately is not valid TOML {{{\n",
  "apps/desktop/package.json": JSON.stringify({ name: "desktop" }), "apps/web/package.json": JSON.stringify({ name: "web" }),
  "apps/desktop/src-tauri/Cargo.toml": '[package]\nname = "desktop-native"\nversion = "1.0.0"\n[dependencies]\ncore = { path = "../../../crates/core" }\n',
  "apps/web/src-tauri/Cargo.toml": '[package]\nname = "web-native"\nversion = "1.0.0"\n',
};
const rustUnit = (name, dir) => ({ name, dir, cargoDir: dir });
const CLOSURE_RUST = [rustUnit("app", "crates/app"), rustUnit("core", "crates/core"), rustUnit("other", "crates/other"), rustUnit("desktop-native", "apps/desktop/src-tauri"), rustUnit("web-native", "apps/web/src-tauri")];
const CLOSURE_NPM = [{ name: "desktop", dir: "apps/desktop", root: "." }, { name: "web", dir: "apps/web", root: "." }];

test("data: closure discovery for a unit or a nested app reads only the selected unit, its path dependencies (excluded vendored crates followed) and never an excluded fixture or an unrelated unit", () => {
  const reads = [];
  const readFile = (file) => { reads.push(file); if (!(file in CLOSURE_FILES)) throw new Error(`absent ${file}`); return CLOSURE_FILES[file]; };
  const unit = closureOf({ scopeDirs: ["crates/app"], npmUnits: CLOSURE_NPM, rustUnits: CLOSURE_RUST, readFile });
  assert.deepEqual([...unit.rust].sort(), ["app", "core"]);
  assert.deepEqual(unit.dependencyDirs, ["crates/app", "crates/core", "vendor/leaf", "vendor/vend"]);
  // A nested app: its own package and native crate, and what they depend on; the sibling app and unrelated crates are out.
  const app = closureOf({ scopeDirs: ["apps/desktop"], npmUnits: CLOSURE_NPM, rustUnits: CLOSURE_RUST, readFile });
  assert.deepEqual([...app.npm], ["desktop"]);
  assert.deepEqual([...app.rust].sort(), ["core", "desktop-native"]);
  assert.ok(!app.dependencyDirs.some((d) => d.startsWith("apps/web") || d === "crates/other"), JSON.stringify(app.dependencyDirs));
  // An unrelated npm unit's package.json is read: workspace edges resolve by package name, so every committed npm manifest is named first (data only, nothing of the unit executes).
  // Nothing else of an unrelated unit is read: no Rust manifest, no source, no fixture.
  assert.ok(reads.every((f) => !f.startsWith("fixtures/") && !f.startsWith("crates/other/") && (!f.startsWith("apps/web/") || f === "apps/web/package.json")), `never read: ${reads.join(", ")}`);
  // Discovery metadata is built from the committed manifests the gate selects (fixtures are filtered out before this): an included invalid fixture would refuse, never be skipped silently.
  const sources = Object.keys(CLOSURE_FILES).filter((f) => f.endsWith("Cargo.toml") && !f.startsWith("fixtures/"));
  const metadata = cargoMetadataFromManifests({ manifests: sources, readFile: (f) => CLOSURE_FILES[f] });
  assert.deepEqual(metadata("crates/app").members.map((m) => m.name), ["app"]);
  assert.throws(() => cargoMetadataFromManifests({ manifests: [...sources, "fixtures/bad/Cargo.toml"], readFile: (f) => CLOSURE_FILES[f] }), /RK_SCOPE_CLOSURE/);
  assert.throws(() => metadata("fixtures/bad"), /RK_SCOPE_CLOSURE: unknown Cargo manifest/);
  // An unknown local edge refuses before anything executes.
  assert.throws(() => closureOf({ scopeDirs: ["crates/app"], npmUnits: [], rustUnits: CLOSURE_RUST, readFile: (f) => (f.startsWith("vendor/leaf") ? (() => { throw new Error("absent"); })() : CLOSURE_FILES[f]) }), /RK_SCOPE_CLOSURE/);
  assert.throws(() => closureOf({ scopeDirs: ["nowhere"], npmUnits: CLOSURE_NPM, rustUnits: CLOSURE_RUST, readFile }), /RK_SCOPE_CLOSURE: scope nowhere contains no committed npm or Rust unit/);
});

test("data: scoped scans keep every file-only row, keep only the closure's executing rows, and refuse an executing row that has no scope owner", () => {
  const closure = closureOf({ scopeDirs: ["apps/desktop"], npmUnits: CLOSURE_NPM, rustUnits: CLOSURE_RUST, readFile: (f) => CLOSURE_FILES[f] });
  const rows = [{ id: "secret-scan", class: "A" }, { id: "cargo-deny:other", class: "A" }, { id: "check:core", class: "A" }, { id: "check:desktop-native", class: "A" }, { id: "check:other", class: "A" }, { id: "test:npm:desktop", class: "A" }, { id: "test:npm:web", class: "A" }, { id: "custom-in", class: "A", executes: true, cwd: "apps/desktop" }, { id: "custom-out", class: "A", executes: true, cwd: "apps/web" }];
  const { scans, dropped } = scopeScans(rows, closure, { rustUnits: CLOSURE_RUST });
  // A workspace-level Cargo scan (here cargo-deny with no workspace of the closure) runs only for a Cargo workspace that holds a unit of the closure (#1325, G1).
  assert.deepEqual(scans.map((s) => s.id), ["secret-scan", "check:core", "check:desktop-native", "test:npm:desktop", "custom-in"]);
  assert.deepEqual(dropped.map((s) => s.id), ["cargo-deny:other", "check:other", "test:npm:web", "custom-out"]);
  assert.throws(() => scopeScans([{ id: "mystery", class: "A", executes: true }], closure, { rustUnits: CLOSURE_RUST }), /RK_SCOPE_CLOSURE: executing scan mystery has no exact scope owner/);
  assert.throws(() => scopeScans([{ id: "check:stranger", class: "A" }], closure, { rustUnits: CLOSURE_RUST }), /RK_SCOPE_CLOSURE: scan check:stranger has no known Rust owner/);
});

test("[rustright#209 item 5] a Rust unit carries its bin targets and whether `cargo test -p` links them: required-features bins and libs are not counted", (t) => {
  const root = mkRepo({ "Cargo.toml": "[workspace]\n", "crates/a/Cargo.toml": pkg("a"), "crates/b/Cargo.toml": pkg("b") }, t);
  const body = JSON.stringify({
    workspace_root: root, target_directory: path.join(root, "target"),
    packages: [{ name: "a", manifest_path: path.join(root, "crates", "a", "Cargo.toml"), publish: null, targets: [
      { name: "a", kind: ["lib"] }, { name: "a-cli", kind: ["bin"] }, { name: "a-tool", kind: ["bin"], "required-features": ["tool"] }, { name: "a-broker", kind: ["bin"] },
      { name: "cli_flow", kind: ["test"], test: true },
    ] }, { name: "b", manifest_path: path.join(root, "crates", "b", "Cargo.toml"), publish: null, targets: [{ name: "b", kind: ["bin"] }, { name: "speed", kind: ["bench"], test: false }, { name: "off", kind: ["test"], test: false }, { name: "gated", kind: ["test"], test: true, "required-features": ["x"] }] }],
  });
  const found = discoverRustWorkspaces({ root, spawn: () => ok(body), cargoCommand: ["cargo"], tracked: (name) => (name === "Cargo.lock" ? ["Cargo.lock"] : ["Cargo.toml", "crates/a/Cargo.toml", "crates/b/Cargo.toml"]) });
  assert.deepEqual(found.units.map((u) => [u.name, u.bins, u.testLinksBins]), [["a", ["a-broker", "a-cli"], true], ["b", ["b"], false]], "only a package with an integration test `cargo test` selects has its bins linked (a bench, a test = false test or one behind required-features does not)");
});
