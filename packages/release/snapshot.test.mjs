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
import { fileURLToPath } from "node:url";
import { posixOnly, emptyConfig, git, tmp, write, commitAll, canLink, commitLink, fromRoot, assertNoLinkHost, fixture, mtimes, hostConfig, noConfig, refusesPath, dirLinkType, dependencyFixture, blobOf } from "./test-support/snapshot-fixture.mjs";

// ============================================================================================================================
// Item 5, lane L5S (docs/GATE-CONTRACT.md §1 "Commit-only build" and "Broker interface" Snapshot root; signed map rows 5.05, 5.07,
// 5.08, 5.09, 5.12, 5.13, 5.15, 5.16 (root rule above), 5.18 and the root-mode half of 5.22). Each title names its row.
// ============================================================================================================================

/** Commits `name` as a plain file, a directory holding `a.rs`, or a link (mode 120000) to `body`, replacing whatever the path was. */
function setEntry(repo, name, kind, body) {
  git(repo, "rm", "-r", "-q", "--cached", "--ignore-unmatch", name);
  fs.rmSync(path.join(repo, name), { recursive: true, force: true });
  if (kind === "file") { write(repo, { [name]: body }); git(repo, "add", name); }
  else if (kind === "dir") { write(repo, { [`${name}/a.rs`]: body }); git(repo, "add", name); }
  else git(repo, "update-index", "--add", "--cacheinfo", `120000,${blobOf(repo, body)},${name}`);
  git(repo, "commit", "-q", "-m", `${name} is a ${kind}`);
  return git(repo, "rev-parse", "HEAD");
}
const kindOf = (p) => { const s = fs.lstatSync(p, { throwIfNoEntry: false }); return !s ? "none" : s.isSymbolicLink() ? "link" : s.isDirectory() ? "dir" : "file"; };

test("5.05 type flips: file, directory, link and file again across commits converge, forward and back, and verify at every step", (t) => {
  const f = fixture(t);
  const steps = [["file", "one\n"], ["dir", "two\n"], ...(canLink ? [["link", "src/lib.rs"], ["link", "src"]] : []), ["file", "three\n"], ["dir", "four\n"]];
  const commits = [{ rev: f.commit, kind: "none" }];
  for (const [kind, body] of steps) commits.push({ rev: setEntry(f.repo, "x", kind, body), kind });
  // Forward, then back through every commit, then forward again: every transition between two kinds is crossed in both directions.
  const order = [...commits, ...[...commits].reverse(), ...commits];
  for (const c of order) {
    const r = syncSnapshot({ checkout: f.repo, rev: c.rev, root: f.root });
    assert.equal(r.commit, c.rev);
    assert.equal(kindOf(path.join(f.dir, "x")), c.kind, `x is a ${c.kind} at ${c.rev.slice(0, 8)}`);
    assert.equal(verifySnapshot({ checkout: f.repo, rev: c.rev, root: f.root }).commit, c.rev);
    assert.equal(fs.existsSync(path.join(f.dir, "x", "a.rs")), c.kind === "dir", "no leftover of the previous type under or beside x");
  }
});

test("5.05 type flips planted in the snapshot refuse at verify, at the start and again at the end, and the next sync converges", (t) => {
  const f = fixture(t);
  const asFile = setEntry(f.repo, "x", "file", "committed\n");
  const asDir = setEntry(f.repo, "x", "dir", "committed\n");
  const asLink = canLink ? setEntry(f.repo, "x", "link", "src/lib.rs") : null;
  const x = path.join(f.dir, "x");
  const plant = {
    "a file where the commit has a directory": () => { fs.rmSync(x, { recursive: true }); fs.writeFileSync(x, "planted\n"); },
    "a link where the commit has a directory": () => { fs.rmSync(x, { recursive: true }); fs.symlinkSync(path.join(f.dir, "src"), x, dirLinkType); },
    "a directory where the commit has a file": () => { fs.rmSync(x); fs.mkdirSync(x); fs.writeFileSync(path.join(x, "a.rs"), "planted\n"); },
    "a link where the commit has a file": () => { fs.rmSync(x); fs.symlinkSync("src/lib.rs", x); },
    "a plain file holding the text of the committed link": () => { fs.rmSync(x); fs.writeFileSync(x, "src/lib.rs"); },
    "a directory where the commit has a link": () => { fs.rmSync(x); fs.mkdirSync(x); },
  };
  const cases = [["a file where the commit has a directory", asDir], ["a link where the commit has a directory", asDir], ["a directory where the commit has a file", asFile], ...(canLink ? [["a link where the commit has a file", asFile], ["a plain file holding the text of the committed link", asLink], ["a directory where the commit has a link", asLink]] : [])];
  for (const [name, rev] of cases) {
    if (name.includes("link") && !canLink) continue;
    syncSnapshot({ checkout: f.repo, rev, root: f.root });
    verifySnapshot({ checkout: f.repo, rev, root: f.root });            // the start verify
    plant[name]();                                                       // planted between the start and the end verify
    assert.throws(() => verifySnapshot({ checkout: f.repo, rev, root: f.root }), (e) => e instanceof SnapshotError && e.code === "mismatch" && /\bx\b/.test(e.message), name);
    assert.equal(syncSnapshot({ checkout: f.repo, rev, root: f.root }).commit, rev, `${name}: the next sync converges`);
    verifySnapshot({ checkout: f.repo, rev, root: f.root });
  }
  if (!canLink) assertNoLinkHost(t);
});

test("5.05 a commit with a gitlink is refused with a named reason before any write, and the snapshot of the previous commit is untouched", (t) => {
  const f = fixture(t);
  assert.deepEqual(fs.readdirSync(f.root), []);
  git(f.repo, "update-index", "--add", "--cacheinfo", `160000,${f.commit},vendor/sub`);
  git(f.repo, "commit", "-q", "-m", "gitlink");
  const withGitlink = git(f.repo, "rev-parse", "HEAD");
  // Nothing exists yet: the refusal creates nothing at all, not even the root's lock, state or birth record.
  assert.throws(() => syncSnapshot({ checkout: f.repo, rev: withGitlink, root: f.root }), (e) => e instanceof SnapshotError && e.code === "refused" && e.reason === "gitlink" && /vendor\/sub/.test(e.message));
  assert.deepEqual(fs.readdirSync(f.root), []);
  // With a snapshot of the previous commit in place: its bytes, mtimes and the root's listing do not change.
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  const before = { names: fs.readdirSync(f.root).sort(), mtimes: mtimes(f.dir), state: fs.readFileSync(`${f.dir}.state.json`, "utf8") };
  const err = [];
  assert.equal(snapshotCommand({ cwd: f.repo, env: process.env, platform: process.platform, snapshotRoot: f.root, out: () => {}, err: (m) => err.push(m) }, ["--commit", withGitlink]), 1);
  assert.match(err.join("\n"), /snapshot refused \(gitlink\)/);
  assert.deepEqual({ names: fs.readdirSync(f.root).sort(), mtimes: mtimes(f.dir), state: fs.readFileSync(`${f.dir}.state.json`, "utf8") }, before);
  verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
});

// Row 5.07: a hard link from the snapshot to a checkout file carries a later checkout edit into the build with the bytes the tree id saw.
test("5.07 hard links: a sync over a hard-linked file ends with nlink 1 and verifies; the checkout file is neither written nor chmod-ed through it", (t) => {
  const f = fixture(t, { "Cargo.toml": "[workspace]\n", "src/lib.rs": "pub fn a() {}\n", "tool.sh": "#!/bin/sh\n", ".gitignore": "target/\n" });
  if (process.platform !== "win32") fs.chmodSync(path.join(f.repo, "tool.sh"), 0o755);
  const c = commitAll(f.repo, "tool");
  syncSnapshot({ checkout: f.repo, rev: c, root: f.root });
  for (const name of ["src/lib.rs", "tool.sh"]) {
    const inSnap = path.join(f.dir, ...name.split("/"));
    const inRepo = path.join(f.repo, ...name.split("/"));
    fs.rmSync(inSnap);
    fs.linkSync(inRepo, inSnap);                                         // equal bytes: the tree id cannot see it
    assert.ok(fs.lstatSync(inSnap).nlink > 1, "the fixture planted a hard link");
  }
  assert.throws(() => verifySnapshot({ checkout: f.repo, rev: c, root: f.root }), (e) => e.code === "mismatch" && /hard link/.test(e.message));
  if (process.platform !== "win32") {
    fs.chmodSync(path.join(f.repo, "tool.sh"), 0o644); // through the link: the snapshot's name now reads 0644 too
    // Hard links are judged after the walk (717200b0b), so the mode is named first; either way the snapshot is refused.
    assert.throws(() => verifySnapshot({ checkout: f.repo, rev: c, root: f.root }), (e) => e.code === "mismatch" && /tool\.sh has mode 644/.test(e.message));
  }
  const r = syncSnapshot({ checkout: f.repo, rev: c, root: f.root });
  assert.equal(r.hardLinksReplaced, 2);
  for (const name of ["src/lib.rs", "tool.sh"]) {
    assert.equal(fs.lstatSync(path.join(f.dir, ...name.split("/"))).nlink, 1, `${name} is a fresh copy`);
    assert.equal(fs.lstatSync(path.join(f.repo, ...name.split("/"))).nlink, 1, `${name} in the checkout lost its other name`);
  }
  if (process.platform !== "win32") {
    assert.equal(fs.statSync(path.join(f.repo, "tool.sh")).mode & 0o777, 0o644, "the checkout file was not chmod-ed through the link");
    assert.equal(fs.statSync(path.join(f.dir, "tool.sh")).mode & 0o111, 0o111, "the snapshot's copy has the committed exec bit");
  }
  verifySnapshot({ checkout: f.repo, rev: c, root: f.root });
  // A later checkout edit does not reach the snapshot.
  write(f.repo, { "src/lib.rs": "pub fn edited_after() {}\n" });
  assert.equal(fs.readFileSync(path.join(f.dir, "src", "lib.rs"), "utf8"), "pub fn a() {}\n");
  assert.equal(syncSnapshot({ checkout: f.repo, rev: c, root: f.root }).hardLinksReplaced, 0);
});

test("5.07 hard links: a hard link planted between the start verify and the end verify, and an extra hard link, refuse; pnpm's own links inside node_modules are not refused", (t) => {
  const f = dependencyFixture(t);
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root });                    // the start verify
  const lib = path.join(f.dir, "src", "lib.rs");
  fs.rmSync(lib);
  fs.linkSync(path.join(f.repo, "src", "lib.rs"), lib);                                  // between start and end
  assert.throws(() => verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }), (e) => e.code === "mismatch" && /src\/lib\.rs has \d+ hard links/.test(e.message));
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  write(f.repo, { "outside.rs": "x\n" });
  fs.linkSync(path.join(f.repo, "outside.rs"), path.join(f.dir, "extra.rs"));            // an extra, hard-linked
  assert.throws(() => verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }), (e) => e.code === "mismatch" && /extra\.rs is not in the commit's tree/.test(e.message));
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  // pnpm hard-links package files out of its store into node_modules; the dependency bytes are bound by the environment digest instead.
  write(f.dir, { "node_modules/.pnpm/dep@1.0.0/node_modules/dep/index.js": "module.exports = 1;\n" });
  fs.linkSync(path.join(f.dir, "node_modules", ".pnpm", "dep@1.0.0", "node_modules", "dep", "index.js"), path.join(f.dir, "node_modules", "store-twin.js"));
  assert.equal(verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }).commit, f.commit);
});

// Row 5.08: the CLI-level negatives of `rightkit-gate snapshot --verify` (the snapshot-check E17 cases are item 6).
test("5.08 snapshot --verify exits 0 on a fresh sync and 1 for each tamper: a byte, an ignored file, an untracked file, an empty directory, an exec bit, a link retarget, a link into a ..x directory, a planted target/", async (t) => {
  const f = fixture(t, { "Cargo.toml": "[workspace]\n", "src/lib.rs": "pub fn a() {}\n", "run.sh": "#!/bin/sh\n", "..x/a.rs": "pub fn x() {}\n", ".gitignore": "target/\n*.log\n" });
  if (process.platform !== "win32") fs.chmodSync(path.join(f.repo, "run.sh"), 0o755);
  commitAll(f.repo, "run.sh");
  const c = canLink ? commitLink(f.repo, "src/alias.rs", "lib.rs") : git(f.repo, "rev-parse", "HEAD");
  const out = [], err = [];
  const io = { cwd: f.repo, env: process.env, snapshotRoot: f.root, out: (m) => out.push(m), err: (m) => err.push(m) };
  const cli = (...a) => { out.length = 0; err.length = 0; return snapshotCommand(io, a); };
  assert.equal(await cli("--commit", c), 0, err.join("\n"));
  assert.equal(await cli("--verify", "--commit", c), 0, err.join("\n"));
  const cases = [
    ["a changed byte", () => fs.appendFileSync(path.join(f.dir, "src", "lib.rs"), "// x\n"), "not tree"],
    ["an added ignored file", () => write(f.dir, { "planted.log": "x\n" }), "planted.log"],
    ["an added untracked file", () => write(f.dir, { "src/planted.rs": "x\n" }), "src/planted.rs"],
    ["an empty directory", () => fs.mkdirSync(path.join(f.dir, "src", "empty")), "src/empty"],
    ["a planted target/", () => write(f.dir, { "target/debug/x.o": "x\n" }), "target"],
    ...(process.platform === "win32" ? [] : [["an exec-bit change", () => fs.chmodSync(path.join(f.dir, "run.sh"), 0o644), "run.sh"]]),
    ...(canLink ? [
      ["a link retarget to a file inside the snapshot", () => { fs.rmSync(path.join(f.dir, "src", "alias.rs")); fs.symlinkSync("../Cargo.toml", path.join(f.dir, "src", "alias.rs")); }, "src/alias.rs"],
      ["a link retarget into the checkout", () => { fs.rmSync(path.join(f.dir, "src", "alias.rs")); fs.symlinkSync(path.join(f.repo, "src", "lib.rs"), path.join(f.dir, "src", "alias.rs")); }, "src/alias.rs"],
      ["a link into a ..x sibling directory inside the snapshot", () => fs.symlinkSync(path.join(f.dir, "..x", "a.rs"), path.join(f.dir, "planted.rs")), "planted.rs"],
    ] : []),
  ];
  for (const [name, tamper, where] of cases) {
    tamper();
    assert.equal(await cli("--verify", "--commit", c), 1, `${name}: ${err.join("\n")}`);
    assert.match(err.join("\n"), /snapshot mismatch/, name);
    assert.ok(err.join("\n").includes(where), `${name} names ${where}: ${err.join("\n")}`);
    assert.equal(await cli("--commit", c), 0, `${name}: the next sync repairs it: ${err.join("\n")}`);
    assert.equal(await cli("--verify", "--commit", c), 0, `${name}: verified again: ${err.join("\n")}`);
  }
  if (!canLink) assertNoLinkHost(t);
});

// Row 5.09: the only extras are the gate's own, and they are bounded.
test("5.09 node_modules is allowed only under a root with a committed pnpm lockfile; a non-pnpm directory under a lockfile root refuses", (t) => {
  const f = fixture(t, { "package.json": "{\"name\":\"root\",\"private\":true}\n", "apps/web/package.json": "{\"name\":\"web\"}\n", "apps/web/pnpm-lock.yaml": "lockfileVersion: '9.0'\n", "apps/web/src/a.js": "x\n", "tools/package.json": "{\"name\":\"tools\"}\n", ".gitignore": "node_modules/\n" });
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  write(f.dir, { "apps/web/node_modules/.pnpm/d@1/node_modules/d/i.js": "x\n" });
  assert.equal(verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }).commit, f.commit, "under the lockfile root");
  for (const offender of ["node_modules", "tools/node_modules", "apps/web/src/node_modules", "apps/web/vendor", "apps/web/.pnpm-store", "apps/web/dist"]) {
    write(f.dir, { [`${offender}/x.js`]: "x\n" });
    refusesPath(f, offender);
    fs.rmSync(path.join(f.dir, ...offender.split("/")), { recursive: true, force: true });
  }
  verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
});

test("5.09 .git/config is allowed only byte-equal to what the gate writes for this checkout's origin: another URL (ext::), another section, another file or no origin refuse", (t) => {
  const f = fixture(t);
  const origin = "git@github.com:example/repo.git";
  git(f.repo, "remote", "add", "origin", origin);
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  const body = `[remote "origin"]\n\turl = ${origin}\n`;
  write(f.dir, { ".git/config": body });
  assert.equal(verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }).commit, f.commit, "the gate's own file");
  for (const [name, bad] of [["another URL", '[remote "origin"]\n\turl = git@evil.example:x/y.git\n'], ["ext::", '[remote "origin"]\n\turl = ext::sh -c id\n'], ["a second section", `${body}[core]\n\tfsmonitor = /bin/sh\n`], ["a trailing space", body.replace(/\n$/, " \n")], ["CRLF", body.replace(/\n/g, "\r\n")], ["no newline", body.replace(/\n$/, "")], ["empty", ""]]) {
    write(f.dir, { ".git/config": bad });
    refusesPath(f, ".git/config");
    assert.ok(name);
  }
  write(f.dir, { ".git/config": body, ".git/hooks/pre-commit": "#!/bin/sh\n" });
  refusesPath(f, ".git");
  fs.rmSync(path.join(f.dir, ".git", "hooks"), { recursive: true });
  write(f.dir, { ".git/HEAD": "ref: refs/heads/main\n" });
  refusesPath(f, ".git");
  fs.rmSync(path.join(f.dir, ".git", "HEAD"));
  fs.rmSync(path.join(f.dir, ".git", "config"));
  fs.mkdirSync(path.join(f.dir, ".git", "config"));                                      // a directory named config
  refusesPath(f, ".git/config");
  fs.rmSync(path.join(f.dir, ".git"), { recursive: true });
  // A checkout with no origin gets no .git at all (the gate writes none).
  git(f.repo, "remote", "remove", "origin");
  write(f.dir, { ".git/config": body });
  refusesPath(f, ".git");
});

// Row 5.12: a failed, unknown-commit or interrupted sync never yields a snapshot reported as a commit it is not.
test("5.12 an unknown revision refuses with exit 1 before any write: the snapshot's bytes, mtimes and the root's listing are unchanged, for sync and for verify", async (t) => {
  const f = fixture(t);
  const out = [], err = [];
  const io = { cwd: f.repo, env: process.env, snapshotRoot: f.root, out: (m) => out.push(m), err: (m) => err.push(m) };
  const cli = (...a) => { out.length = 0; err.length = 0; return snapshotCommand(io, a); };
  const bad = ["0123456789abcdef0123456789abcdef01234567", "no-such-branch", `${f.commit}~50`, git(f.repo, "rev-parse", `${f.commit}^{tree}`), "-x"];
  // No snapshot yet: nothing is created at all.
  for (const rev of bad) assert.equal(await cli("--commit", rev), 1, `${rev}: ${err.join("\n")}`);
  assert.deepEqual(fs.readdirSync(f.root), [], "an unknown revision created nothing in the root");
  assert.equal(await cli("--commit", bad[0]), 1);
  assert.match(err.join("\n"), /snapshot refused \(unknown-revision\)/);
  // A snapshot in place: untouched by each refusal.
  assert.equal(await cli("--commit", f.commit), 0, err.join("\n"));
  const snapshotOf = () => ({ names: fs.readdirSync(f.root).sort(), mtimes: mtimes(f.dir), bytes: fs.readFileSync(path.join(f.dir, "src", "lib.rs"), "utf8"), state: fs.readFileSync(`${f.dir}.state.json`, "utf8") });
  const before = snapshotOf();
  for (const rev of bad.slice(0, 4)) {
    assert.equal(await cli("--commit", rev), 1, `${rev} (sync)`);
    assert.equal(await cli("--verify", "--commit", rev), 1, `${rev} (verify)`);
    assert.match(err.join("\n"), /unknown-revision/);
  }
  assert.deepEqual(snapshotOf(), before);
  assert.equal(await cli("--verify", "--commit", f.commit), 0, err.join("\n"));
});

/** A gate process of its own that syncs `rev` and kills itself (SIGKILL; TerminateProcess on Windows) after its `killAfter`-th rename into the snapshot. */
async function killedSync(t, { repo, rev, root, dir, killAfter }) {
  const work = tmp(t, "rk-snap-kill-");
  const ready = path.join(work, "ready");
  const driver = path.join(work, "driver.mjs");
  fs.writeFileSync(driver, `
import fs from "node:fs";
import path from "node:path";
const a = JSON.parse(process.env.RK_L5S_ARGS);
const { syncSnapshot } = await import(a.snapshot);
let renames = 0;
const rename = fs.renameSync;
fs.renameSync = (from, to) => { const r = rename(from, to); if (String(to).startsWith(a.dir + path.sep) && ++renames === a.killAfter) { fs.writeFileSync(a.ready, String(process.pid)); process.kill(process.pid, "SIGKILL"); } return r; };
syncSnapshot({ checkout: a.checkout, rev: a.rev, root: a.root });
fs.writeFileSync(a.ready + ".completed", "the sync finished before it could be killed");
`);
  const env = { ...process.env, NODE_OPTIONS: "", RK_L5S_ARGS: JSON.stringify({ snapshot: new URL("./snapshot.mjs", import.meta.url).href, checkout: repo, rev, root, dir, killAfter, ready }) };
  delete env.RIGHTKIT_BUILD_OWNERSHIP; delete env.RIGHTKIT_BUILD_OWNERSHIP_FILE;
  const child = spawn(process.execPath, [driver], { env, stdio: ["ignore", "ignore", "inherit"], detached: process.platform !== "win32" });
  await new Promise((res) => child.on("exit", res));
  assert.equal(fs.existsSync(`${ready}.completed`), false, "the sync was killed in its write phase, not after it");
  assert.equal(fs.existsSync(ready), true, "the kill point was reached");
  return { gate: Number(fs.readFileSync(ready, "utf8")) };
}

test("5.12 a sync killed in its write phase leaves a snapshot that --verify refuses for the old commit and for the new one; the next sync converges and verifies", async (t) => {
  const f = fixture(t, { "Cargo.toml": "[workspace]\n", "a.rs": "a1\n", "b.rs": "b1\n", "c.rs": "c1\n", "d.rs": "d1\n", ".gitignore": "target/\n" });
  const first = f.commit;
  write(f.repo, { "a.rs": "a2\n", "b.rs": "b2\n", "c.rs": "c2\n", "d.rs": "d2\n" });
  const second = commitAll(f.repo, "all four change");
  syncSnapshot({ checkout: f.repo, rev: first, root: f.root });
  // A staging directory a dead sync left behind is not accumulated: the next sync removes it.
  fs.mkdirSync(path.join(`${f.dir}.staging`, "dead-sync"), { recursive: true });
  fs.writeFileSync(path.join(`${f.dir}.staging`, "dead-sync", "0"), "half");
  await killedSync(t, { repo: f.repo, rev: second, root: f.root, dir: f.dir, killAfter: 2 });
  const out = [], err = [];
  const cli = (...a) => { out.length = 0; err.length = 0; return snapshotCommand({ cwd: f.repo, env: process.env, snapshotRoot: f.root, out: (m) => out.push(m), err: (m) => err.push(m) }, a); };
  assert.equal(await cli("--verify", "--commit", first), 1, `old commit: ${err.join("\n")}`);
  assert.match(err.join("\n"), /snapshot mismatch/);
  assert.equal(await cli("--verify", "--commit", second), 1, `new commit: ${err.join("\n")}`);
  assert.match(err.join("\n"), /snapshot mismatch/);
  // Neither the old nor the new commit is reported: one file moved to the new commit, the rest stayed.
  const heads = ["a.rs", "b.rs", "c.rs", "d.rs"].map((n) => fs.readFileSync(path.join(f.dir, n), "utf8").trim());
  assert.ok(heads.some((h) => h.endsWith("2")) && heads.some((h) => h.endsWith("1")), `a partial snapshot: ${heads}`);
  assert.equal(await cli("--commit", second), 0, `the next sync converges: ${err.join("\n")}`);
  assert.equal(await cli("--verify", "--commit", second), 0, err.join("\n"));
  assert.equal(fs.existsSync(`${f.dir}.staging`), false, "the dead sync's staging directory is gone");
  assert.equal(fs.existsSync(`${f.dir}.lock`), false, "the dead sync's lock was reclaimed and released");
});

// Row 5.13: the sync never touches the primary checkout.
/** Everything about a checkout's git state a sync must leave alone: every file of `.git` but the object database, and git's own views. */
function checkoutState(repo) {
  const gitDir = path.join(repo, ".git");
  const files = {};
  const walk = (d) => { for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = path.join(d, e.name); const rel = path.relative(gitDir, p).split(path.sep).join("/"); if (rel === "objects") continue; if (e.isDirectory()) walk(p); else files[rel] = crypto.createHash("sha256").update(fs.readFileSync(p)).digest("hex"); } };
  walk(gitDir);
  const g = (...a) => { const r = spawnSync("git", a, { cwd: repo, encoding: "utf8", env: { ...process.env, GIT_OPTIONAL_LOCKS: "0" } }); return `${r.status}:${r.stdout}`; };
  return {
    head: fs.readFileSync(path.join(gitDir, "HEAD"), "utf8"),
    index: crypto.createHash("sha256").update(fs.readFileSync(path.join(gitDir, "index"))).digest("hex"),
    status: g("status", "--porcelain=v2", "--branch", "--untracked-files=all"),
    stash: g("stash", "list"),
    refs: g("for-each-ref", "--format=%(refname) %(objectname)"),
    worktrees: fs.existsSync(path.join(gitDir, "worktrees")) ? fs.readdirSync(path.join(gitDir, "worktrees")).sort() : [],
    files,
  };
}

test("5.13 the sync never touches the checkout: HEAD, index, status, stash, refs, worktrees and every file of .git but objects are byte-equal before and after; the assertion sees each kind of change", (t) => {
  const f = fixture(t);
  const older = f.commit;
  write(f.repo, { "src/lib.rs": "pub fn b() {}\n", "added.rs": "x\n" });
  commitAll(f.repo, "head moves on");
  write(f.repo, { "README.md": "dirty edit\n" });
  git(f.repo, "stash", "push", "-q", "-m", "kept", "--", "README.md");
  write(f.repo, { "README.md": "dirty again\n", "untracked.rs": "u\n" });
  git(f.repo, "add", "untracked.rs");
  git(f.repo, "worktree", "add", "-q", "-b", "side", path.join(tmp(t, "rk-snap-wt-"), "wt"));
  const before = checkoutState(f.repo);
  assert.notDeepEqual(before.worktrees, [], "the fixture has a linked worktree");
  assert.match(before.stash, /kept/);
  // A non-HEAD commit: sync, warm repeat, verify and the CLI, all through the real code.
  const r = syncSnapshot({ checkout: f.repo, rev: older, root: f.root });
  assert.equal(r.commit, older);
  syncSnapshot({ checkout: f.repo, rev: older, root: f.root });
  verifySnapshot({ checkout: f.repo, rev: older, root: f.root });
  assert.equal(snapshotCommand({ cwd: f.repo, env: process.env, platform: process.platform, snapshotRoot: f.root, out: () => {}, err: () => {} }, ["--commit", older]), 0);
  assert.deepEqual(checkoutState(f.repo), before);
  // The assertion can see a change: each double touches the checkout the way a clone, worktree, branch or stash would.
  const doubles = {
    "the index": () => git(f.repo, "add", "-A"),
    "HEAD": () => git(f.repo, "checkout", "-q", "--detach", older),
    "a branch": () => git(f.repo, "branch", "double-branch"),
    "the stash": () => git(f.repo, "stash", "push", "-q", "-m", "double"),
    "a worktree": () => git(f.repo, "worktree", "add", "-q", "--detach", path.join(tmp(t, "rk-snap-wt2-"), "wt"), older),
    "a file of .git": () => fs.writeFileSync(path.join(f.repo, ".git", "rightkit-double"), "x"),
  };
  for (const [name, double] of Object.entries(doubles)) {
    const was = checkoutState(f.repo);
    double();
    assert.notDeepEqual(checkoutState(f.repo), was, `the state check sees a change to ${name}`);
  }
});

// Row 5.15: the gate never creates the managed root, and on the Mac the managed root is on another device than `/`.
// A fixture's managed root is a temporary directory on the boot volume; the Mac device rule is injected away except where it is the subject.
const managedVolume = (p) => (p === "/" ? 1n : 2n);
test("5.15 an absent managed root refuses with a named reason and nothing exists afterwards; sync, verify and the CLI", (t) => {
  const f = fixture(t);
  const parent = tmp(t, "rk-snap-parent-");
  const managed = path.join(parent, ".rightkit-managed");
  const root = path.join(managed, "snapshots");
  const refuses = (fn, reason) => assert.throws(fn, (e) => e instanceof SnapshotError && e.code === "refused" && e.reason === reason, reason);
  refuses(() => syncSnapshot({ checkout: f.repo, rev: f.commit, root, managedRoot: managed, device: managedVolume }), "managed-root-missing");
  refuses(() => verifySnapshot({ checkout: f.repo, rev: f.commit, root, managedRoot: managed, device: managedVolume }), "managed-root-missing");
  assert.deepEqual(fs.readdirSync(parent), [], "nothing was created, not the managed root, not snapshots");
  const err = [];
  assert.equal(snapshotCommand({ cwd: f.repo, env: process.env, platform: process.platform, snapshotRoot: root, managedRoot: managed, device: managedVolume, out: () => {}, err: (m) => err.push(m) }, ["--commit", f.commit]), 1);
  assert.match(err.join("\n"), /snapshot refused \(managed-root-missing\)/);
  assert.deepEqual(fs.readdirSync(parent), []);
  // A managed root that is a file or a link is not a managed root either.
  fs.writeFileSync(managed, "x");
  refuses(() => syncSnapshot({ checkout: f.repo, rev: f.commit, root, managedRoot: managed, device: managedVolume }), "managed-root-missing");
  fs.rmSync(managed);
  // The root's own parent must exist as well: the gate creates `snapshots`, never the directories above it.
  fs.mkdirSync(managed);
  refuses(() => syncSnapshot({ checkout: f.repo, rev: f.commit, root: path.join(managed, "deeper", "snapshots"), managedRoot: managed, device: managedVolume }), "root-parent-missing");
  assert.deepEqual(fs.readdirSync(managed), []);
});

test("5.15 an existing managed root gets snapshots/<repo-key> created beneath it and is itself left alone (its mode and listing)", (t) => {
  const f = fixture(t);
  const managed = path.join(tmp(t, "rk-snap-parent-"), ".rightkit-managed");
  fs.mkdirSync(managed, { mode: 0o755 });
  const before = { mode: fs.statSync(managed).mode, names: fs.readdirSync(managed) };
  const root = path.join(managed, "snapshots");
  const r = syncSnapshot({ checkout: f.repo, rev: f.commit, root, managedRoot: managed, device: managedVolume });
  assert.equal(r.path, path.join(root, repoKey(keyPath(f.repo))));
  assert.deepEqual(fs.readdirSync(managed), ["snapshots"]);
  assert.equal(fs.statSync(managed).mode, before.mode);
  verifySnapshot({ checkout: f.repo, rev: f.commit, root, managedRoot: managed, device: managedVolume });
});

test("5.15 Mac: a managed root on the same device as / refuses (an unmounted volume cannot yield a boot-volume substitute); another device passes; Windows has no device rule", (t) => {
  const managed = tmp(t, "rk-snap-managed-");
  const onBoot = () => 7n;
  const split = (p) => (p === "/" ? 7n : 9n);
  assert.throws(() => requireManagedRoot(managed, { platform: "darwin", device: onBoot }), (e) => e instanceof SnapshotError && e.code === "refused" && e.reason === "managed-root-on-boot-volume");
  assert.equal(requireManagedRoot(managed, { platform: "darwin", device: split }), managed);
  assert.equal(requireManagedRoot(managed, { platform: "win32", device: onBoot }), managed);
  assert.equal(requireManagedRoot(managed, { platform: "linux", device: onBoot }), managed);
  assert.throws(() => requireManagedRoot(managed, { platform: "darwin", device: () => { throw new Error("EIO"); } }), (e) => e.code === "error");
  // Through the sync, where the host really is a Mac: the same refusal, before any write.
  if (process.platform === "darwin") {
    const f = fixture(t);
    const root = path.join(managed, "snapshots");
    assert.throws(() => syncSnapshot({ checkout: f.repo, rev: f.commit, root, managedRoot: managed, device: onBoot }), (e) => e.reason === "managed-root-on-boot-volume");
    assert.deepEqual(fs.readdirSync(managed), []);
    assert.equal(syncSnapshot({ checkout: f.repo, rev: f.commit, root, managedRoot: managed, device: split }).commit, f.commit);
  }
});

test("5.15 the host's snapshot root is guarded by its path, however it is passed: spellings of the real root, and roots under it, find the managed root; no other root does", () => {
  assert.equal(hostManagedRootFor("/Volumes/D/.rightkit-managed/snapshots", { platform: "darwin" }), "/Volumes/D/.rightkit-managed");
  assert.equal(hostManagedRootFor("/volumes/d/.RIGHTKIT-managed/snapshots", { platform: "darwin" }), "/Volumes/D/.rightkit-managed", "a case-variant spelling is the same root on APFS");
  assert.equal(hostManagedRootFor("/Volumes/D/.rightkit-managed/snapshots/../snapshots", { platform: "darwin" }), "/Volumes/D/.rightkit-managed");
  assert.equal(hostManagedRootFor("/Volumes/D/.rightkit-managed/test-only/snapshots", { platform: "darwin" }), "/Volumes/D/.rightkit-managed");
  assert.equal(hostManagedRootFor("D:\\.rightkit-managed\\snapshots", { platform: "win32" }), "D:\\.rightkit-managed");
  assert.equal(hostManagedRootFor("d:\\.RightKit-Managed\\snapshots", { platform: "win32" }), "D:\\.rightkit-managed");
  assert.equal(hostManagedRootFor("/Volumes/D/.rightkit-managed-other/snapshots", { platform: "darwin" }), null, "a sibling is not under it");
  assert.equal(hostManagedRootFor("/Volumes/D/.rightkit-managed/../x/snapshots", { platform: "darwin" }), null);
  assert.equal(hostManagedRootFor("/tmp/x/snapshots", { platform: "darwin" }), null);
  assert.equal(hostManagedRootFor("/home/a/.local/state/rightkit/snapshots", { platform: "linux" }), null);
});

// Native on Mac and Dell: the real managed root. Read-only against the real root, and one write test inside a test-only subdirectory
// of it, removed afterwards. The row's own subject: the gate verifies it can create and write under the real managed root.
const realManaged = resolveManagedRootForHost();
function resolveManagedRootForHost() {
  if (process.platform !== "darwin" && process.platform !== "win32") return null;
  return process.platform === "win32" ? "D:\\.rightkit-managed" : "/Volumes/D/.rightkit-managed";
}
test("5.15 native: the real managed root exists, is a real directory (and on the Mac not on the device of /); the real snapshot root is read back read-only", { skip: realManaged && fs.existsSync(realManaged) ? false : "the host has no real managed root (a Mac or Dell with the managed volume)" }, () => {
  assert.equal(requireManagedRoot(realManaged), realManaged);
  assert.equal(snapshotRoot(), path.join(realManaged, "snapshots"));
  assert.equal(hostManagedRootFor(snapshotRoot()), realManaged);
  const st = fs.lstatSync(realManaged);
  assert.ok(st.isDirectory() && !st.isSymbolicLink());
  if (process.platform === "darwin") assert.notEqual(fs.statSync(realManaged, { bigint: true }).dev, fs.statSync("/", { bigint: true }).dev, "the managed root is on its own volume");
  const real = path.join(realManaged, "snapshots");
  if (fs.existsSync(real) && process.platform !== "win32") assert.equal(fs.statSync(real).mode & 0o077, 0, `the real snapshot root ${real} grants nothing to group or other`);
});

test("5.15 native: sync and verify beneath the real managed root (a test-only subdirectory, removed afterwards); the path is read back, and on the Mac it is on the managed volume", { skip: needsRealHost("syncs a snapshot into a subdirectory of the real managed root") || (realManaged && fs.existsSync(realManaged) ? false : "the host has no real managed root (a Mac or Dell with the managed volume)") }, (t) => {
  const f = fixture(t);
  const sub = path.join(realManaged, `rk-l5s-5-15-${process.pid}-${crypto.randomBytes(4).toString("hex")}`);
  assert.ok(path.basename(sub).startsWith("rk-l5s-5-15-"));
  fs.mkdirSync(sub, { mode: 0o700 });
  t.after(() => fs.rmSync(sub, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }));
  const root = path.join(sub, "snapshots");
  assert.equal(hostManagedRootFor(root), realManaged, "the guard keys on the real managed root for a root beneath it");
  const r = syncSnapshot({ checkout: f.repo, rev: f.commit, root });
  assert.equal(r.path, path.join(root, repoKey(keyPath(f.repo))));
  assert.equal(path.dirname(path.dirname(r.path)), sub);
  assert.equal(verifySnapshot({ checkout: f.repo, rev: f.commit, root }).path, r.path, "the path read back");
  assert.equal(fs.readFileSync(path.join(r.path, "src", "lib.rs"), "utf8"), "pub fn a() {}\n");
  if (process.platform === "darwin") assert.notEqual(fs.statSync(r.path, { bigint: true }).dev, fs.statSync("/", { bigint: true }).dev, "the snapshot sits on the managed volume");
  if (process.platform !== "win32") assert.equal(fs.statSync(root).mode & 0o777, 0o700, "the root the gate created is 0700");
});

// Row 5.16: the Linux root, end to end through the CLI (the resolution rules are tested with the root tests above).
test("5.16 native Linux root: a configured root is honoured by the CLI; with no file, XDG state; with neither, ~/.local/state; RIGHTKIT_SNAPSHOT_ROOT changes nothing", { skip: process.platform === "linux" ? false : "the Linux root rule; the resolution is also asserted for platform linux on every host" }, (t) => {
  const f = fixture(t);
  const home = fs.realpathSync(fs.mkdtempSync(fileURLToPath(new URL("../../../rk-l5s-root-test-", import.meta.url))));
  t.after(() => fs.rmSync(home, { recursive: true, force: true }));
  const run = (o) => { const out = [], err = []; const code = snapshotCommand({ cwd: f.repo, platform: "linux", out: (m) => out.push(m), err: (m) => err.push(m), ...o }, ["--commit", f.commit, "--json"]); return { code, out, err }; };
  const key = repoKey(keyPath(f.repo));
  const configured = path.join(home, "configured-snaps");
  let r = run({ env: { ...process.env, RIGHTKIT_SNAPSHOT_ROOT: path.join(home, "hostile") }, home, configFile: hostConfig(t, { snapshotRoot: configured }) });
  assert.equal(r.code, 0, r.err.join("\n"));
  assert.equal(JSON.parse(r.out.at(-1)).path, path.join(configured, key));
  assert.equal(fs.statSync(configured).mode & 0o777, 0o700, "the root the gate created is 0700");
  const xdg = path.join(home, "xdg");
  r = run({ env: { ...process.env, XDG_STATE_HOME: xdg, RIGHTKIT_SNAPSHOT_ROOT: path.join(home, "hostile") }, home, configFile: noConfig(t) });
  assert.equal(r.code, 0, r.err.join("\n"));
  assert.equal(JSON.parse(r.out.at(-1)).path, path.join(xdg, "rightkit", "snapshots", key));
  r = run({ env: { ...process.env, XDG_STATE_HOME: "", RIGHTKIT_SNAPSHOT_ROOT: path.join(home, "hostile") }, home, configFile: noConfig(t) });
  assert.equal(r.code, 0, r.err.join("\n"));
  assert.equal(JSON.parse(r.out.at(-1)).path, path.join(home, ".local", "state", "rightkit", "snapshots", key));
  assert.equal(fs.existsSync(path.join(home, "hostile")), false, "the variable selected nothing");
});

// Row 5.18: repo-key = sha256(canonical repository path)[:16].
test("5.18 one checkout, one key and one directory, whatever its spelling: a link, a relative path, a trailing separator, a subdirectory and (Mac, Windows) a case variant; distinct repositories have distinct keys", (t) => {
  const f = fixture(t);
  const want = repositoryOf(f.repo);
  assert.equal(want.key, repoKey(keyPath(fs.realpathSync.native(f.repo))));
  const spellings = { "the path itself": f.repo, "a trailing separator": f.repo + path.sep, "a subdirectory of the checkout": path.join(f.repo, "src") };
  const relative = path.relative(process.cwd(), f.repo);
  if (!path.isAbsolute(relative)) spellings["a relative path"] = relative;
  const linkDir = tmp(t, "rk-snap-spell-");
  try { fs.symlinkSync(f.repo, path.join(linkDir, "lnk"), dirLinkType); spellings["a link to it"] = path.join(linkDir, "lnk"); } catch { /* no link privilege: the other spellings still run */ }
  if (spellings["a link to it"]) spellings["a link to it, with a trailing separator"] = path.join(linkDir, "lnk") + path.sep;
  if (process.platform === "darwin" || process.platform === "win32") {
    const base = path.basename(f.repo);
    const swapped = base.replace(/[a-z]/gi, (c) => (c === c.toLowerCase() ? c.toUpperCase() : c.toLowerCase()));
    const variant = path.join(path.dirname(f.repo), swapped);
    if (swapped !== base && fs.existsSync(variant) && fs.statSync(variant).ino === fs.statSync(f.repo).ino) spellings["a case variant"] = variant;
    else t.diagnostic(`no distinct case variant of ${f.repo} resolves to it here`);
    assert.ok(spellings["a case variant"], "the case-insensitive volume resolves a case variant");
  }
  for (const [name, spelled] of Object.entries(spellings)) {
    const got = repositoryOf(spelled);
    assert.equal(got.key, want.key, `${name}: one key`);
    assert.equal(got.checkout, want.checkout, `${name}: one canonical path`);
    const r = syncSnapshot({ checkout: spelled, rev: f.commit, root: f.root });
    assert.equal(r.path, f.dir, `${name}: one directory`);
    assert.equal(r.repoKey, want.key);
  }
  assert.deepEqual(fs.readdirSync(f.root).filter((n) => /^[0-9a-f]{16}$/.test(n)), [want.key], "one snapshot directory for all spellings");
  const other = fixture(t);
  assert.notEqual(repositoryOf(other.repo).key, want.key, "distinct repositories have distinct keys");
  assert.notEqual(other.dir, f.dir);
});

// Row 5.22, root-mode half: a snapshot root is private to this user.
const posixModes = process.platform === "win32" ? "POSIX modes" : false;
test("5.22 a snapshot root the gate creates is 0700, whatever the umask, with every directory it had to create", { skip: posixModes }, (t) => {
  const f = fixture(t);
  const top = path.join(tmp(t, "rk-snap-mode-"), "a", "b");
  const root = path.join(top, "snapshots");
  const umask = process.umask(0);
  try { syncSnapshot({ checkout: f.repo, rev: f.commit, root }); } finally { process.umask(umask); }
  assert.equal(fs.statSync(root).mode & 0o777, 0o700);
  assert.equal(fs.statSync(top).mode & 0o777, 0o700, "a directory made on the way is private too");
  verifySnapshot({ checkout: f.repo, rev: f.commit, root });
});

test("5.22 an existing root that grants group or other any access is refused by sync, verify and the CLI, naming the mode, and nothing in it is touched", { skip: posixModes }, (t) => {
  const f = fixture(t);
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  const before = { names: fs.readdirSync(f.root).sort(), mtimes: mtimes(f.dir) };
  for (const mode of [0o755, 0o750, 0o705, 0o770, 0o707, 0o711, 0o777]) {
    fs.chmodSync(f.root, mode);
    const label = mode.toString(8);
    assert.throws(() => syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root }), (e) => e instanceof SnapshotError && e.code === "refused" && e.reason === "root-open-mode" && e.message.includes(`0${label}`), `sync at ${label}`);
    assert.throws(() => verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root }), (e) => e.reason === "root-open-mode", `verify at ${label}`);
    const err = [];
    assert.equal(snapshotCommand({ cwd: f.repo, env: process.env, platform: process.platform, snapshotRoot: f.root, out: () => {}, err: (m) => err.push(m) }, ["--commit", f.commit]), 1, `CLI at ${label}`);
    assert.match(err.join("\n"), /snapshot refused \(root-open-mode\)/);
    assert.equal(snapshotCommand({ cwd: f.repo, env: process.env, platform: process.platform, snapshotRoot: f.root, out: () => {}, err: () => {} }, ["--verify", "--commit", f.commit]), 1, `CLI verify at ${label}`);
  }
  fs.chmodSync(f.root, 0o700);
  assert.deepEqual({ names: fs.readdirSync(f.root).sort(), mtimes: mtimes(f.dir) }, before, "the refusals wrote nothing and deleted nothing");
  assert.equal(syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root }).commit, f.commit, "a private root works");
  // A root that predates birth records is refused when open, before the migration could empty it.
  fs.chmodSync(f.root, 0o755);
  fs.writeFileSync(path.join(f.root, "0123456789abcdef"), "a snapshot-shaped entry the migration would delete");
  assert.throws(() => syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root }), (e) => e.reason === "root-open-mode");
  assert.equal(fs.existsSync(path.join(f.root, "0123456789abcdef")), true);
});

test("5.13 the temporary index is outside the checkout's .git: it lives in the temp directory (a temp directory that cannot be made fails the identity; .git is not a fallback)", (t) => {
  const f = fixture(t);
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  const before = checkoutState(f.repo);
  const saved = { TMPDIR: process.env.TMPDIR, TEMP: process.env.TEMP, TMP: process.env.TMP };
  const restore = () => { for (const [k, v] of Object.entries(saved)) { if (v === undefined) delete process.env[k]; else process.env[k] = v; } };
  t.after(restore);
  const gone = path.join(f.root, "no-such-temp-directory");
  Object.assign(process.env, { TMPDIR: gone, TEMP: gone, TMP: gone });
  assert.throws(() => snapshotTree({ checkout: f.repo, dir: f.dir, baseTree: git(f.repo, "rev-parse", `${f.commit}^{tree}`) }), (e) => e.code === "ENOENT" || /ENOENT|no such file/i.test(e.message));
  restore();
  assert.equal(snapshotTree({ checkout: f.repo, dir: f.dir, baseTree: git(f.repo, "rev-parse", `${f.commit}^{tree}`) }), git(f.repo, "rev-parse", `${f.commit}^{tree}`));
  assert.deepEqual(checkoutState(f.repo), before, "neither run left anything in .git");
});

test("5.13 a hook of the editable checkout never runs while the gate computes the snapshot's identity (it could write into the snapshot after it was walked)", (t) => {
  const f = fixture(t);
  const marker = path.join(f.root, "..", `hook-ran-${path.basename(f.root)}`);
  t.after(() => fs.rmSync(marker, { force: true }));
  const hook = path.join(f.repo, ".git", "hooks", "post-index-change");
  fs.mkdirSync(path.dirname(hook), { recursive: true });
  fs.writeFileSync(hook, `#!/bin/sh\necho ran >> '${marker.replace(/\\/g, "/")}'\n`, { mode: 0o755 });
  // The hook is real: a plain index write in the checkout runs it (so its absence below is the gate's doing, not a broken fixture).
  write(f.repo, { "probe.txt": "x\n" });
  git(f.repo, "add", "probe.txt");
  assert.equal(fs.existsSync(marker), true, "the fixture's hook runs when git itself writes the checkout's index");
  fs.rmSync(marker);
  syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  verifySnapshot({ checkout: f.repo, rev: f.commit, root: f.root });
  assert.equal(fs.existsSync(marker), false, "the gate's git runs never executed the checkout's hook");
});
