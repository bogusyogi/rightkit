// Fixtures for the gate-owned commit snapshot (snapshot.mjs). Each test names the clause of docs/GATE-CONTRACT.md it holds:
// §1 "Commit-only build" (content sync, mtimes kept, obsolete removed, types/modes, no link into the checkout, the checkout never
// read beyond its commits), §1 "Broker interface" (root, repo-key, the seeded identity of rightkit#1255), E1 (a dirty checkout does
// not block and none of it reaches the snapshot) and E6 (tampered content, types, modes, planted files and links refuse).
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import { needsRealHost } from "./test-support/real-host.mjs";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { spawn, spawnSync } from "./background-process.mjs";
import { SnapshotError, hostManagedRootFor, keyPath, neutralIgnored, repoKey, repositoryOf, requireManagedRoot, resolveCommit, treeEntries, snapshotCommand, snapshotRoot, snapshotTree, syncSnapshot, verifySnapshot, acquireSnapshotLock } from "./snapshot.mjs";
import { HOST_CONFIG_SCHEMA, hostConfigFile, readSnapshotRootConfig } from "./snapshot-root-config.mjs";
import { SEALED_ATTRIBUTES, SEALED_GIT, createSealedGitDir, sealedConfigArgs, sealedEnv } from "./snapshot-git.mjs";
import { pathToFileURL } from "node:url";
import { posixOnly, emptyConfig, git, tmp, write, commitAll, canLink, commitLink, fromRoot, assertNoLinkHost, fixture, mtimes, hostConfig, noConfig, refusesPath, dirLinkType, dependencyFixture, blobOf } from "./test-support/snapshot-fixture.mjs";

// ============================================================================================================================
// Row 5.09d: the stage-output ledger (signed/item7-sage-decisions-2.md Q1, "Ownership: L5S"). An app-shaped fixture: committed
// src-tauri, a .gitignore covering the sidecar directory and gen/, and what a door stage leaves behind.
// ============================================================================================================================
const APP_FILES = {
  ".gitignore": "target/\nnode_modules/\n.right-release/\nsrc-tauri/binaries/\nsrc-tauri/gen/\n*.log\n",
  "package.json": "{\"name\":\"app\",\"private\":true}\n",
  "src-tauri/Cargo.toml": "[package]\nname = \"app\"\nversion = \"0.0.0\"\n",
  "src-tauri/build.rs": "fn main() {}\n",
  "src-tauri/src/main.rs": "fn main() {}\n",
  "src-tauri/tauri.conf.json": "{\"bundle\":{\"externalBin\":[\"binaries/tool\"]}}\n",
};
const TOOL = Buffer.from("not really an executable, but bytes a compile reads\n");
/** What the door's stage-sidecar step and a Tauri build leave in the snapshot: a staged sidecar, its receipt and gen/schemas. */
function stageOutputs(dir) {
  const tool = path.join(dir, "src-tauri", "binaries", "tool-x86_64-unknown-linux-gnu");
  fs.mkdirSync(path.dirname(tool), { recursive: true });
  fs.writeFileSync(tool, TOOL, { mode: 0o755 });
  if (process.platform !== "win32") fs.chmodSync(tool, 0o755);
  write(dir, { "src-tauri/binaries/stage-sidecar.receipt.json": "{\"staged\":1}\n", "src-tauri/gen/schemas/capabilities.json": "{}\n" });
  return tool;
}
const sha = (b) => crypto.createHash("sha256").update(b).digest("hex");
const appFixture = (t) => { const f = fixture(t, APP_FILES); syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root }); return f; };
const endVerify = (f, extra = {}) => verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root, admitNew: true, ...extra });
const startVerify = (f, ledger) => verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root, ledger });
const refusesLedger = (fn, re, name) => assert.throws(fn, (e) => e instanceof SnapshotError && e.code === "mismatch" && re.test(e.message), name);

test("5.09d the end-of-stage verify admits the stage's ignored outputs and returns them as {path, type, size, sha256, execBit}; the tree id stays the commit's", (t) => {
  const f = appFixture(t);
  assert.deepEqual(endVerify(f).ledger, [], "a stage that wrote nothing admits nothing");
  const tool = stageOutputs(f.dir);
  const r = endVerify(f);
  assert.equal(r.tree, git(f.repo, "rev-parse", `${f.commit}^{tree}`), "an ignored output does not change the tree id");
  const byPath = Object.fromEntries(r.ledger.map((e) => [e.path, e]));
  assert.deepEqual(Object.keys(byPath).sort(), [
    "src-tauri/binaries", "src-tauri/binaries/stage-sidecar.receipt.json", "src-tauri/binaries/tool-x86_64-unknown-linux-gnu",
    "src-tauri/gen", "src-tauri/gen/schemas", "src-tauri/gen/schemas/capabilities.json",
  ]);
  assert.deepEqual(byPath["src-tauri/binaries/tool-x86_64-unknown-linux-gnu"], { path: "src-tauri/binaries/tool-x86_64-unknown-linux-gnu", type: "file", size: TOOL.length, sha256: sha(TOOL), execBit: process.platform !== "win32" });
  assert.deepEqual(byPath["src-tauri/gen/schemas/capabilities.json"], { path: "src-tauri/gen/schemas/capabilities.json", type: "file", size: 3, sha256: sha("{}\n"), execBit: false });
  assert.deepEqual(byPath["src-tauri/binaries"], { path: "src-tauri/binaries", type: "dir", size: 0, sha256: null, execBit: false });
  assert.deepEqual(r.ledger.map((e) => e.path), [...r.ledger.map((e) => e.path)].sort(), "sorted by path");
  // The next stage's start verify: exactly tree + ledger passes; its result carries the same entries.
  assert.deepEqual(startVerify(f, r.ledger).ledger, r.ledger);
  // The ledger may list files only: the directories that parent them are implied.
  assert.equal(startVerify(f, r.ledger.filter((e) => e.type === "file")).ledger.length, r.ledger.length);
  // Re-admitting at a later stage's end with the same ledger and a rewritten generated output is fine (generated entries are not in the ledger).
  fs.writeFileSync(path.join(f.dir, "src-tauri", "gen", "schemas", "capabilities.json"), "{\"v\":2}\n");
  const second = endVerify(f, { ledger: r.ledger.filter((e) => e.path.startsWith("src-tauri/binaries")) });
  assert.equal(second.ledger.find((e) => e.path.endsWith("capabilities.json")).sha256, sha("{\"v\":2}\n"));
  // Without a ledger option nothing is admitted: the plain verify (and `snapshot --verify`) stays as strict as the sync.
  assert.throws(() => verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }), (e) => e.code === "mismatch" && /src-tauri\/binaries is not in the commit's tree/.test(e.message));
  assert.equal("ledger" in verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root, dir: f.dir, ledger: [] , admitNew: true }), true);
  // The next sync removes every ledger entry (5.03 is unchanged) and the plain verify holds again.
  const synced = syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  assert.ok(synced.removed >= 1);
  assert.equal(fs.existsSync(tool), false);
  assert.equal(verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }).commit, f.commit);
});

test("5.09d the start verify holds the ledger exactly: a changed staged byte, a missing entry, a new entry and a changed exec bit refuse; so does a staged sidecar changed before the end verify", (t) => {
  const f = appFixture(t);
  const tool = stageOutputs(f.dir);
  const { ledger } = endVerify(f);
  const toolRel = "src-tauri/binaries/tool-x86_64-unknown-linux-gnu";
  // Changed between compile and package (the next stage's start verify).
  fs.appendFileSync(tool, "tampered\n");
  refusesLedger(() => startVerify(f, ledger), new RegExp(`${toolRel} is a ledger entry and changed`), "a ledger byte changed");
  // Staged entries are immutable: the end verify of the same stage refuses too when the staged ledger is passed with admitNew.
  refusesLedger(() => endVerify(f, { ledger }), /ledger entry and changed/, "a staged sidecar changed between staging and the end verify");
  fs.writeFileSync(tool, TOOL, { mode: 0o755 });
  if (process.platform !== "win32") fs.chmodSync(tool, 0o755);
  assert.equal(startVerify(f, ledger).commit, f.commit, "restored");
  if (process.platform !== "win32") {
    fs.chmodSync(tool, 0o644);
    refusesLedger(() => startVerify(f, ledger), /ledger entry and changed/, "the exec bit");
    fs.chmodSync(tool, 0o755);
  }
  // Missing.
  fs.rmSync(tool);
  refusesLedger(() => startVerify(f, ledger), new RegExp(`${toolRel} is a ledger entry .* and is missing`), "a missing entry");
  fs.writeFileSync(tool, TOOL, { mode: 0o755 });
  if (process.platform !== "win32") fs.chmodSync(tool, 0o755);
  // A new entry at the start of a stage is refused (admitNew is for the end of a stage only), ignored or not.
  write(f.dir, { "src-tauri/gen/schemas/new.json": "{}\n" });
  refusesLedger(() => startVerify(f, ledger), /src-tauri\/gen\/schemas\/new\.json is not in the commit's tree and not in the stage-output ledger/, "a new entry at the start");
  fs.rmSync(path.join(f.dir, "src-tauri", "gen", "schemas", "new.json"));
  assert.equal(startVerify(f, ledger).commit, f.commit);
  // An ignored file planted BEFORE a stage: the start verify (no admitNew, empty ledger) stays strict, as does the plain verify.
  const g = appFixture(t);
  write(g.dir, { "planted.log": "ignored by *.log\n" });
  refusesLedger(() => startVerify(g, []), /planted\.log is not in the commit's tree and not in the stage-output ledger/, "planted before a stage");
  assert.throws(() => verifySnapshot({ checkout: g.repo, rev: g.commit, root: g.root }), (e) => e.code === "mismatch" && /planted\.log/.test(e.message));
});

test("5.09d admission refuses: an output at a non-ignored path, one the checkout's info/exclude or a global excludes file ignores, a planted .gitignore, and a planted .rightkit-ledger.json", (t) => {
  const f = appFixture(t);
  const plant = (files) => write(f.dir, files);
  const clean = (...names) => { for (const n of names) fs.rmSync(path.join(f.dir, ...n.split("/")), { recursive: true, force: true }); };
  plant({ "src-tauri/notes.txt": "not ignored\n" });
  refusesLedger(() => endVerify(f), /src-tauri\/notes\.txt is not in the commit's tree and is not ignored by the commit's own ignore rules/, "a non-ignored path");
  plant({ "src-tauri/other/x.bin": "x\n" });
  clean("src-tauri/notes.txt");
  refusesLedger(() => endVerify(f), /src-tauri\/other is not in the commit's tree and is not ignored/, "a non-ignored directory");
  clean("src-tauri/other");
  // Ignored only by the checkout's info/exclude.
  fs.mkdirSync(path.join(f.repo, ".git", "info"), { recursive: true });
  fs.appendFileSync(path.join(f.repo, ".git", "info", "exclude"), "local-only.rs\n");
  plant({ "local-only.rs": "x\n" });
  refusesLedger(() => endVerify(f), /local-only\.rs is not in the commit's tree and is not ignored/, "info/exclude");
  clean("local-only.rs");
  // Ignored only by a global excludes file.
  const globalExcludes = path.join(tmp(t, "rk-snap-gx-"), "excludes");
  fs.writeFileSync(globalExcludes, "*.cache\n");
  git(f.repo, "config", "core.excludesFile", globalExcludes);
  plant({ "src-tauri/x.cache": "x\n" });
  refusesLedger(() => endVerify(f), /x\.cache is not in the commit's tree and is not ignored/, "a global excludes file");
  clean("src-tauri/x.cache");
  // An untracked .gitignore would decide what counts as ignored: it is refused as such, and what it would name is not admitted either.
  plant({ "src-tauri/binaries/.gitignore": "*\n", "src-tauri/binaries/x": "x\n" });
  refusesLedger(() => endVerify(f), /\.gitignore is an ignore file the commit does not have/, "a planted .gitignore in an ignored directory");
  clean("src-tauri/binaries");
  plant({ "evil/.gitignore": "*\n", "evil/payload": "x\n" });
  refusesLedger(() => endVerify(f), /evil\/\.gitignore is an ignore file the commit does not have|evil is not in the commit's tree and is not ignored/, "a planted .gitignore that would ignore its own directory");
  clean("evil");
  // A ledger record planted in the snapshot is just an unledgered extra (a record stored in the tree it attests is invalid).
  plant({ ".rightkit-ledger.json": "{\"entries\":[]}\n" });
  refusesLedger(() => endVerify(f), /\.rightkit-ledger\.json is not in the commit's tree and is not ignored/, "a planted ledger file");
  clean(".rightkit-ledger.json");
  assert.deepEqual(endVerify(f).ledger, [], "the fixture is clean again");
});

test("5.09d admission refuses reserved paths even when ignored: target/, .right-release/, .git, node_modules outside the pnpm roots; a link; a hard link", (t) => {
  const f = appFixture(t);
  const refuse = (rel, body, re, name) => {
    write(f.dir, { [rel]: body });
    refusesLedger(() => endVerify(f), re, name ?? rel);
    fs.rmSync(path.join(f.dir, ...rel.split("/")[0] === "src-tauri" ? ["src-tauri", rel.split("/")[1]] : [rel.split("/")[0]]), { recursive: true, force: true });
  };
  refuse("src-tauri/target/debug/app", "x\n", /src-tauri\/target is under "target", a reserved path/);
  refuse("target/debug/x.o", "x\n", /target is under "target"/);
  refuse(".right-release/state.json", "{}\n", /\.right-release is under "\.right-release"/);
  refuse("src-tauri/sub/.git/config", "x\n", /is under ".git"/, "a .git below the root");
  refuse("node_modules/x/index.js", "x\n", /node_modules is under "node_modules"/, "node_modules where no pnpm root installs");
  // A link of any kind is refused, and a link inside an admitted directory too.
  if (canLink) {
    fs.mkdirSync(path.join(f.dir, "src-tauri", "binaries"), { recursive: true });
    fs.symlinkSync(path.join(f.dir, "src-tauri", "Cargo.toml"), path.join(f.dir, "src-tauri", "binaries", "link"));
    refusesLedger(() => endVerify(f), /binaries\/link is a link/, "a link inside an admitted directory");
    fs.rmSync(path.join(f.dir, "src-tauri", "binaries"), { recursive: true });
    fs.mkdirSync(path.join(f.repo, "outputs"));
    fs.mkdirSync(path.join(f.dir, "src-tauri", "gen"));
    fs.symlinkSync(path.join(f.repo, "outputs"), path.join(f.dir, "src-tauri", "gen", "out"), dirLinkType);
    refusesLedger(() => endVerify(f), /gen\/out is a link/, "a directory link into the checkout");
    fs.rmSync(path.join(f.dir, "src-tauri", "gen"), { recursive: true });
  } else assertNoLinkHost(t);
  // A hard link to a checkout file with equal bytes.
  write(f.repo, { "payload.txt": "bytes\n" });
  fs.mkdirSync(path.join(f.dir, "src-tauri", "binaries"), { recursive: true });
  fs.linkSync(path.join(f.repo, "payload.txt"), path.join(f.dir, "src-tauri", "binaries", "hard"));
  refusesLedger(() => endVerify(f), /binaries\/hard has \d+ hard links/, "a hard link");
  fs.rmSync(path.join(f.dir, "src-tauri", "binaries"), { recursive: true });
  assert.deepEqual(endVerify(f).ledger, []);
});

test("5.09d a generator that rewrites a tracked file is not admitted: the tree id refuses it (genright's tracked gen/schemas shape)", (t) => {
  const f = fixture(t, { ...APP_FILES, "tracked/gen/schemas.json": "{\"v\":1}\n" });
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  stageOutputs(f.dir);
  assert.equal(endVerify(f).commit, f.commit);
  fs.writeFileSync(path.join(f.dir, "tracked", "gen", "schemas.json"), "{\"v\":2}\n");
  assert.throws(() => endVerify(f), (e) => e.code === "mismatch" && /is tree [0-9a-f]+, not tree/.test(e.message));
  fs.rmSync(path.join(f.dir, "tracked", "gen", "schemas.json"));
  assert.throws(() => endVerify(f), (e) => e.code === "mismatch");
});

test("5.09d the neutral ignore oracle: only the snapshot's own .gitignore counts, never the checkout's info/exclude or a global excludes file (on Windows the null device is NUL: this test proves it there)", (t) => {
  const f = appFixture(t);
  fs.mkdirSync(path.join(f.repo, ".git", "info"), { recursive: true });
  fs.appendFileSync(path.join(f.repo, ".git", "info", "exclude"), "*.local\n");
  const globalExcludes = path.join(tmp(t, "rk-snap-gx-"), "excludes");
  fs.writeFileSync(globalExcludes, "*.globalx\n");
  git(f.repo, "config", "core.excludesFile", globalExcludes);
  write(f.dir, { "a.log": "x\n", "src-tauri/binaries/b": "x\n", "c.local": "x\n", "d.globalx": "x\n", "e.txt": "x\n" });
  assert.deepEqual([...neutralIgnored(f.dir, ["a.log", "src-tauri/binaries/b", "c.local", "d.globalx", "e.txt"])].sort(), ["a.log", "src-tauri/binaries/b"]);
  assert.deepEqual([...neutralIgnored(f.dir, [])], []);
  // The control: with the checkout's own git directory the same paths ARE ignored (info/exclude, global excludes), which is why the oracle may not use it.
  const control = (p) => spawnSync("git", [`--git-dir=${path.join(f.repo, ".git")}`, `--work-tree=${f.dir}`, "check-ignore", "--no-index", "-q", p], { cwd: f.dir }).status;
  assert.equal(control("c.local"), 0, "the checkout's info/exclude widens what its own git directory ignores");
  assert.equal(control("d.globalx"), 0, "and so does a global excludes file");
  assert.equal(control("e.txt"), 1);
  // A committed nested .gitignore is the commit's own rule and counts.
  const g = fixture(t, { ...APP_FILES, "sub/.gitignore": "*.gen\n", "sub/keep.txt": "k\n" });
  syncSnapshot({ checkout: g.repo, rev: g.commit, root: g.root });
  write(g.dir, { "sub/x.gen": "x\n", "other.gen": "x\n" });
  assert.deepEqual([...neutralIgnored(g.dir, ["sub/x.gen", "other.gen"])], ["sub/x.gen"]);
});

test("5.09d the CLI `snapshot --verify` has no ledger: it still refuses an added ignored file (5.08 unchanged) while the library admits it at the end of a stage", async (t) => {
  const f = appFixture(t);
  stageOutputs(f.dir);
  const out = [], err = [];
  const io = { cwd: f.repo, env: process.env, snapshotRoot: f.root, out: (m) => out.push(m), err: (m) => err.push(m) };
  assert.equal(await snapshotCommand(io, ["--verify", "--commit", f.commit]), 1);
  assert.match(err.join("\n"), /snapshot mismatch: .*src-tauri\/binaries is not in the commit's tree/);
  assert.equal(await snapshotCommand(io, ["--verify", "--commit", f.commit, "--ledger", "x"]), 2, "no flag turns the CLI's verify into an admitting one");
  assert.equal(endVerify(f).commit, f.commit);
});

// ============================================================================================================================
// Item 5 D3 (signed/item5-sage-decisions-2.md): the sealed git invocation. The checkout's git configuration cannot reach the
// snapshot's identity: no filter driver, no eol conversion, no attributes from info/attributes or an attributes file, no hook, no
// user-level configuration, no replace ref. Each fixture is built in a temporary directory.
// ============================================================================================================================
const fwd = (p) => p.split(path.sep).join("/");
const trueTree = (repo, rev) => spawnSync("git", ["rev-parse", `${rev}^{tree}`], { cwd: repo, encoding: "utf8", env: { ...process.env, GIT_NO_REPLACE_OBJECTS: "1" } }).stdout.trim();

/**
 * A checkout armed against the gate: `variant` names what is planted. The filter writes `marker` and rewrites `hellp` to `hello` (so it
 * would MASK a one-byte tamper); the hook writes `marker` too. Returns { f, marker, env } where env is what the gate process inherits.
 */
function armedCheckout(t, variant) {
  const f = fixture(t, { "Cargo.toml": "[workspace]\n", "a.txt": "hello\n", "lf.txt": "one\ntwo\n", ".gitignore": "target/\n" });
  const work = tmp(t, "rk-snap-armed-");
  const marker = path.join(work, "marker");
  const script = path.join(work, "filter.mjs");
  fs.writeFileSync(script, `import fs from "node:fs";\nfs.appendFileSync(${JSON.stringify(marker)}, "filter ran\\n");\nlet d = "";\nprocess.stdin.setEncoding("utf8");\nprocess.stdin.on("data", (c) => { d += c; });\nprocess.stdin.on("end", () => process.stdout.write(d.replace(/hellp/g, "hello")));\n`);
  const command = `"${fwd(process.execPath)}" "${fwd(script)}"`;
  const cfg = (...a) => git(f.repo, "config", ...a);
  const attributes = (text) => { fs.mkdirSync(path.join(f.repo, ".git", "info"), { recursive: true }); fs.appendFileSync(path.join(f.repo, ".git", "info", "attributes"), text); };
  const env = {};
  if (variant === "filter" || variant === "all") { cfg("filter.evil.clean", command); cfg("filter.evil.smudge", command); cfg("filter.evil.required", "false"); attributes("* filter=evil\n"); }
  if (variant === "autocrlf" || variant === "all") { cfg("core.autocrlf", "true"); attributes("* text eol=crlf\n"); }
  if (variant === "global-attributes" || variant === "all") {
    cfg("filter.evil.clean", command);
    const file = path.join(work, "global-attributes");
    fs.writeFileSync(file, "* filter=evil\n");
    cfg("core.attributesFile", fwd(file));
  }
  if (variant === "user-level" || variant === "all") {
    // The gate's own environment carries a user-level filter and attributes (probe P3b): XDG_CONFIG_HOME / HOME / GIT_CONFIG_GLOBAL.
    const user = path.join(work, "user");
    fs.mkdirSync(path.join(user, "git"), { recursive: true });
    fs.writeFileSync(path.join(user, "git", "config"), `[filter "usr"]\n\tclean = ${command.replace(/\\/g, "\\\\").replace(/"/g, "\\\"")}\n\trequired = false\n`);
    fs.writeFileSync(path.join(user, "git", "attributes"), "* filter=usr\n");
    Object.assign(env, { XDG_CONFIG_HOME: user, HOME: user, GIT_CONFIG_GLOBAL: path.join(user, "git", "config") });
  }
  if (variant === "hook" || variant === "all") {
    const hook = path.join(f.repo, ".git", "hooks", "post-index-change");
    fs.mkdirSync(path.dirname(hook), { recursive: true });
    fs.writeFileSync(hook, `#!/bin/sh\necho hook >> '${fwd(marker)}'\n`, { mode: 0o755 });
    cfg("core.hooksPath", fwd(path.dirname(hook)));
  }
  return { f, marker, env };
}
/** Runs `fn` with `env` merged into this process's environment (the gate process's), then restores it. */
async function withEnv(env, fn) {
  const saved = Object.fromEntries(Object.keys(env).map((k) => [k, process.env[k]]));
  Object.assign(process.env, env);
  try { return await fn(); } finally { for (const [k, v] of Object.entries(saved)) { if (v === undefined) delete process.env[k]; else process.env[k] = v; } }
}
/** The retired invocation (a test double): the checkout's own git directory, the process environment, only fsmonitor and hooks turned off. */
function retiredIdentity(f, dir, baseTree) {
  const index = path.join(tmp(t0, "rk-snap-retired-"), "index");
  const run = (...a) => spawnSync("git", ["-c", "core.fsmonitor=false", "-c", "core.untrackedCache=false", "-c", `core.hooksPath=${os.devNull}`, `--git-dir=${path.join(f.repo, ".git")}`, `--work-tree=${dir}`, ...a], { cwd: dir, env: { ...process.env, GIT_INDEX_FILE: index }, encoding: "utf8" });
  run("read-tree", baseTree); run("add", "-A");
  return run("write-tree").stdout.trim();
}
let t0 = null;

test("D3 sealed identity: no filter driver, eol conversion, attribute file, hook or user-level configuration of the checkout or the gate's environment reaches the id or runs; the exact snapshot verifies and its id is <sha>^{tree}", async (t) => {
  t0 = t;
  for (const variant of ["filter", "autocrlf", "global-attributes", "user-level", "hook", "all", "none"]) {
    const { f, marker, env } = armedCheckout(t, variant);
    const expected = trueTree(f.repo, f.commit);
    await withEnv(env, async () => {
      const r = syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
      assert.equal(r.tree, expected, `${variant}: the id of the synced snapshot is <sha>^{tree}`);
      assert.equal(verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }).tree, expected, variant);
      // The CLI: sync and --verify.
      const out = [], err = [];
      const io = { cwd: f.repo, env: process.env, snapshotRoot: f.root, out: (m) => out.push(m), err: (m) => err.push(m) };
      assert.equal(await snapshotCommand(io, ["--commit", f.commit]), 0, `${variant}: ${err.join("\n")}`);
      assert.equal(await snapshotCommand(io, ["--verify", "--commit", f.commit]), 0, `${variant}: ${err.join("\n")}`);
      assert.equal(fs.existsSync(marker), false, `${variant}: neither the filter nor the hook ever ran`);
      // The masked tamper: the filter would rewrite hellp to hello, hiding a one-byte change; CRLF would be folded to LF by autocrlf.
      if (variant !== "none") {
        fs.writeFileSync(path.join(f.dir, "a.txt"), "hellp\n");
        assert.throws(() => verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }), (e) => e.code === "mismatch", `${variant}: the one-byte tamper is detected`);
        assert.equal(await snapshotCommand(io, ["--verify", "--commit", f.commit]), 1, `${variant}: CLI exit 1 for the one-byte tamper`);
        fs.writeFileSync(path.join(f.dir, "a.txt"), "hello\n");
        fs.writeFileSync(path.join(f.dir, "lf.txt"), "one\r\ntwo\r\n");
        assert.throws(() => verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }), (e) => e.code === "mismatch", `${variant}: the LF-to-CRLF tamper is detected`);
        assert.equal(await snapshotCommand(io, ["--verify", "--commit", f.commit]), 1);
        assert.equal(fs.existsSync(marker), false, `${variant}: still nothing ran`);
      } else assert.equal(verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }).tree, expected, "positive control: a clean checkout agrees");
    });
  }
});

test("D3 negative control: the retired invocation over the same armed checkout runs the filter and hides the tamper (so the sealed test can see the defect)", (t) => {
  t0 = t;
  const { f, marker } = armedCheckout(t, "filter");
  const expected = trueTree(f.repo, f.commit);
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  assert.equal(fs.existsSync(marker), false, "the sealed sync ran nothing");
  fs.writeFileSync(path.join(f.dir, "a.txt"), "hellp\n");
  const masked = retiredIdentity(f, f.dir, expected);
  assert.equal(fs.existsSync(marker), true, "the retired invocation executed the checkout's filter");
  assert.equal(masked, expected, "and the filter hid the one-byte tamper behind the commit's own id");
  assert.throws(() => verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }), (e) => e.code === "mismatch");
});

test("D3 replace refs: `git replace` changes what <sha>^{tree} means for plain git, never for the gate: the sync writes and verifies the true commit's tree", (t) => {
  const f = fixture(t);
  const c1 = f.commit;
  write(f.repo, { "src/lib.rs": "pub fn other() {}\n", "extra.rs": "x\n" });
  const c2 = commitAll(f.repo, "c2");
  git(f.repo, "replace", c1, c2);
  assert.equal(git(f.repo, "rev-parse", `${c1}^{tree}`), git(f.repo, "rev-parse", `${c2}^{tree}`), "plain git reads the replacement's tree");
  const real = trueTree(f.repo, c1);
  assert.notEqual(real, git(f.repo, "rev-parse", `${c2}^{tree}`));
  assert.deepEqual(resolveCommit(f.repo, c1), { commit: c1, tree: real });
  const r = syncSnapshot({ checkout: f.repo, rev: c1, root: f.root });
  assert.equal(r.tree, real);
  assert.equal(fs.readFileSync(path.join(f.dir, "src", "lib.rs"), "utf8"), "pub fn a() {}\n");
  assert.equal(fs.existsSync(path.join(f.dir, "extra.rs")), false);
  assert.equal(verifySnapshot({ checkout: f.repo, rev: c1, root: f.root }).tree, real);
  assert.deepEqual(treeEntries(f.repo, c1).map((e) => e.path).sort(), ["Cargo.toml", ".gitignore", "README.md", "src/lib.rs"].sort());
});

test("D3 committed attributes (probes P3c, P3d): a raw CRLF blob, a raw $Id$ blob and a BOM-less working-tree-encoding blob verify exactly; the $Id$ tamper and the CRLF-to-LF tamper refuse", (t) => {
  const f = fixture(t, { "Cargo.toml": "[workspace]\n", ".gitattributes": "*.txt text eol=lf ident\n*.u16 working-tree-encoding=UTF-16\n", ".gitignore": "target/\n" });
  const raw = { "crlf.txt": "a\r\nb\r\n", "id.txt": "$Id: deadbeef $\n", "x.u16": "abc\n" };
  for (const [name, body] of Object.entries(raw)) git(f.repo, "update-index", "--add", "--cacheinfo", `100644,${blobOf(f.repo, body)},${name}`);
  git(f.repo, "commit", "-q", "-m", "raw blobs");
  const c = git(f.repo, "rev-parse", "HEAD");
  const expected = trueTree(f.repo, c);
  const r = syncSnapshot({ checkout: f.repo, rev: c, root: f.root });
  assert.equal(r.tree, expected);
  for (const [name, body] of Object.entries(raw)) assert.equal(fs.readFileSync(path.join(f.dir, name), "utf8"), body, `${name} holds the blob's raw bytes`);
  assert.equal(verifySnapshot({ checkout: f.repo, rev: c, root: f.root }).tree, expected);
  fs.writeFileSync(path.join(f.dir, "id.txt"), "$Id$\n");
  assert.throws(() => verifySnapshot({ checkout: f.repo, rev: c, root: f.root }), (e) => e.code === "mismatch", "the $Id$ tamper");
  fs.writeFileSync(path.join(f.dir, "id.txt"), raw["id.txt"]);
  fs.writeFileSync(path.join(f.dir, "crlf.txt"), "a\nb\n");
  assert.throws(() => verifySnapshot({ checkout: f.repo, rev: c, root: f.root }), (e) => e.code === "mismatch", "the CRLF-to-LF tamper");
});

const caseHost = process.platform === "darwin" || process.platform === "win32" ? false : "a case-sensitive host: a case-only rename is two different names";
test("D3 case drift (Mac, Dell): a case-only rename planted in the snapshot refuses; a commit that renames a file and a directory by case only, synced over its parent, converges and verifies", { skip: caseHost }, (t) => {
  const f = fixture(t);
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  fs.renameSync(path.join(f.dir, "README.md"), path.join(f.dir, "tmp-case"));
  fs.renameSync(path.join(f.dir, "tmp-case"), path.join(f.dir, "Readme.md"));
  assert.throws(() => verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }), (e) => e.code === "mismatch", "the case drift is part of the id");
  assert.equal(syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root }).commit, f.commit);
  assert.ok(fs.readdirSync(f.dir).includes("README.md") && !fs.readdirSync(f.dir).includes("Readme.md"), "the sync restored the commit's spelling");
  verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  // A commit that renames by case only.
  const readme = git(f.repo, "rev-parse", `${f.commit}:README.md`);
  const lib = git(f.repo, "rev-parse", `${f.commit}:src/lib.rs`);
  git(f.repo, "rm", "-q", "--cached", "README.md", "src/lib.rs");
  git(f.repo, "update-index", "--add", "--cacheinfo", `100644,${readme},Readme.md`);
  git(f.repo, "update-index", "--add", "--cacheinfo", `100644,${lib},Src/lib.rs`);
  git(f.repo, "commit", "-q", "-m", "case-only renames");
  const renamed = git(f.repo, "rev-parse", "HEAD");
  const before = fs.lstatSync(path.join(f.dir, "README.md"), { bigint: true }).mtimeNs;
  const r = syncSnapshot({ checkout: f.repo, rev: renamed, root: f.root });
  assert.ok(r.casesFixed >= 2, `renamed in place: ${r.casesFixed}`);
  assert.ok(fs.readdirSync(f.dir).includes("Readme.md") && fs.readdirSync(f.dir).includes("Src"), "the new spellings are on disk");
  assert.ok(!fs.readdirSync(f.dir).includes("README.md") && !fs.readdirSync(f.dir).includes("src"));
  assert.equal(fs.lstatSync(path.join(f.dir, "Readme.md"), { bigint: true }).mtimeNs, before, "the rename kept the file's mtime");
  assert.equal(verifySnapshot({ checkout: f.repo, rev: renamed, root: f.root }).tree, trueTree(f.repo, renamed));
});

function objectNames(repo) {
  const out = [];
  const walk = (d) => { for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = path.join(d, e.name); if (e.isDirectory()) walk(p); else out.push(path.relative(path.join(repo, ".git", "objects"), p).split(path.sep).join("/")); } };
  walk(path.join(repo, ".git", "objects"));
  return out.sort();
}
test("D3 / 5.13 the checkout's objects/ listing is unchanged by sync, verify and the identity: every object the sealed git writes lands in its private directory", (t) => {
  const f = fixture(t);
  write(f.repo, { "src/lib.rs": "pub fn b() {}\n" });
  const next = commitAll(f.repo, "next");
  const before = objectNames(f.repo);
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  syncSnapshot({ checkout: f.repo, rev: next, root: f.root });
  verifySnapshot({ checkout: f.repo, rev: next, root: f.root });
  write(f.dir, { "src/lib.rs": "tampered, so the identity hashes a blob git has never seen\n" });
  assert.throws(() => verifySnapshot({ checkout: f.repo, rev: next, root: f.root }), (e) => e.code === "mismatch");
  assert.deepEqual(objectNames(f.repo), before, "no loose object, pack or directory was added to the checkout");
});

test("D3 the sealed invocation is one exported constant: the -c flags in order, the attributes, the fixed environment; fileMode per platform; no variable but the allowlist reaches git", () => {
  const T = path.join(os.tmpdir(), "T");
  const args = sealedConfigArgs(T, "linux");
  assert.deepEqual(args.filter((a) => a !== "-c"), [
    "core.autocrlf=false", "core.safecrlf=false", "core.eol=lf", "core.fileMode=true", "core.symlinks=true", "core.ignoreCase=false", "core.precomposeUnicode=false",
    `core.attributesFile=${path.join(T, "empty")}`, `core.excludesFile=${path.join(T, "empty")}`, `core.hooksPath=${path.join(T, "hooks")}`,
    "core.fsmonitor=false", "core.untrackedCache=false", "core.splitIndex=false", "core.sparseCheckout=false", "index.sparse=false", "core.useReplaceRefs=false",
  ]);
  assert.ok(sealedConfigArgs(T, "win32").includes("core.fileMode=false"));
  assert.ok(sealedConfigArgs(T, "darwin").includes("core.fileMode=true"));
  assert.equal(SEALED_GIT.attributes, "* -text -ident -filter -working-tree-encoding !eol\n");
  const hostile = { PATH: "/bin", SystemRoot: "C:\\Windows", GIT_EXEC_PATH: "/evil", GIT_ALTERNATE_OBJECT_DIRECTORIES: "/evil", GIT_CONFIG_PARAMETERS: "'x=y'", GIT_CONFIG_COUNT: "1", GIT_ATTR_SOURCE: "x", GIT_TRACE: "1", GIT_REPLACE_REF_BASE: "x", GIT_OBJECT_DIRECTORY: "/evil", HOME: "/evil", EDITOR: "x" };
  const env = sealedEnv(T, { snapshot: "/snap", platform: "linux", base: hostile });
  assert.deepEqual(Object.keys(env).sort(), ["GIT_ATTR_NOSYSTEM", "GIT_CONFIG_GLOBAL", "GIT_CONFIG_NOSYSTEM", "GIT_DIR", "GIT_INDEX_FILE", "GIT_NO_LAZY_FETCH", "GIT_NO_REPLACE_OBJECTS", "GIT_OPTIONAL_LOCKS", "GIT_TERMINAL_PROMPT", "GIT_WORK_TREE", "HOME", "LC_ALL", "PATH", "XDG_CONFIG_HOME"]);
  assert.equal(env.HOME, T);
  assert.equal(env.GIT_DIR, T);
  assert.equal(env.GIT_WORK_TREE, "/snap");
  const win = sealedEnv(T, { snapshot: "/snap", platform: "win32", base: hostile });
  assert.deepEqual([win.SystemRoot, win.TEMP, win.TMP], ["C:\\Windows", T, T]);
  // The private directory's layout.
  const dir = createSealedGitDir({ commonDir: "/x/.git", objectFormat: "sha1" });
  try {
    assert.equal(fs.readFileSync(path.join(dir, "HEAD"), "utf8"), "ref: refs/heads/none\n");
    assert.equal(fs.readFileSync(path.join(dir, "info", "exclude"), "utf8"), "");
    assert.equal(fs.readFileSync(path.join(dir, "info", "attributes"), "utf8"), SEALED_ATTRIBUTES);
    assert.equal(fs.readFileSync(path.join(dir, "objects", "info", "alternates"), "utf8"), "/x/.git/objects\n");
    assert.match(fs.readFileSync(path.join(dir, "config"), "utf8"), /^\[core\]\n\trepositoryformatversion = 0\n\tbare = false\n$/);
    assert.deepEqual(fs.readdirSync(path.join(dir, "hooks")), []);
    if (process.platform !== "win32") assert.equal(fs.statSync(dir).mode & 0o777, 0o700);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
  const sha256Dir = createSealedGitDir({ commonDir: "/x/.git", objectFormat: "sha256" });
  try { assert.match(fs.readFileSync(path.join(sha256Dir, "config"), "utf8"), /repositoryformatversion = 1\n\tbare = false\n\[extensions\]\n\tobjectFormat = sha256\n/); } finally { fs.rmSync(sha256Dir, { recursive: true, force: true }); }
});

test("5.09e a directory whose every entry is ignored counts as ignored, as git status sees it (HeardRight: only src-tauri/gen/schemas/ is ignored)", (t) => {
  // Only the subdirectory is named by a rule: src-tauri/gen itself is not, exactly HeardRight's root .gitignore.
  const files = { ...APP_FILES, ".gitignore": APP_FILES[".gitignore"].replace("src-tauri/gen/\n", "src-tauri/gen/schemas/\n") };
  const f = fixture(t, files);
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  write(f.dir, { "src-tauri/gen/schemas/acl.json": "{}\n" });
  const admitted = endVerify(f).ledger.map((e) => e.path);
  assert.ok(admitted.includes("src-tauri/gen") && admitted.includes("src-tauri/gen/schemas/acl.json"), admitted.join(", "));
  // One unignored file under the same directory still refuses, naming the directory.
  write(f.dir, { "src-tauri/gen/notes.txt": "not ignored\n" });
  refusesLedger(() => endVerify(f), /src-tauri\/gen is not in the commit's tree and is not ignored/, "a directory with one unignored file");
});
