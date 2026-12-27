// Fixture repositories and helpers shared by the snapshot test files. Three files because every Windows snapshot lock nests its
// process one job deeper: one process holds at most 98 of them, and the whole suite takes more.
import assert from "node:assert/strict";
import { withoutGit } from "./fixture-git.mjs";
import crypto from "node:crypto";
import { needsRealHost } from "./real-host.mjs";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { spawn, spawnSync } from "../background-process.mjs";
import { SnapshotError, hostManagedRootFor, keyPath, neutralIgnored, repoKey, repositoryOf, requireManagedRoot, resolveCommit, treeEntries, snapshotCommand, snapshotRoot, snapshotTree, syncSnapshot, verifySnapshot, acquireSnapshotLock } from "../snapshot.mjs";
import { HOST_CONFIG_SCHEMA, hostConfigFile, readSnapshotRootConfig } from "../snapshot-root-config.mjs";
import { SEALED_ATTRIBUTES, SEALED_GIT, createSealedGitDir, sealedConfigArgs, sealedEnv } from "../snapshot-git.mjs";
import { pathToFileURL } from "node:url";

export const posixOnly = process.platform === "win32" ? "POSIX process semantics (pid 1)" : false;
export const emptyConfig = path.join(fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-snap-cfg-"))), "gitconfig");
fs.writeFileSync(emptyConfig, "[maintenance]\n\tauto = false\n"); // no background repack in a fixture that is being deleted
// Fixture repositories see no global or system git configuration (no user excludes file, no fsmonitor): the results are the method's.
Object.assign(process.env, { GIT_CONFIG_GLOBAL: emptyConfig, GIT_CONFIG_NOSYSTEM: "1", GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" });

export function git(cwd, ...args) {
  if (withoutGit(cwd, args)) return "";
  const r = spawnSync("git", args, { cwd, encoding: "utf8" });
  if (r.status !== 0) throw new Error(`git ${args.join(" ")}: ${r.stderr}`);
  return r.stdout.trim();
}
export function tmp(t, prefix) {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
  t.after(() => fs.rmSync(d, { recursive: true, force: true }));
  return d;
}
export function write(root, files) {
  for (const [name, body] of Object.entries(files)) {
    const p = path.join(root, ...name.split("/"));
    fs.mkdirSync(path.dirname(p), { recursive: true });
    fs.writeFileSync(p, body);
  }
}
export function commitAll(repo, message = "c") { git(repo, "add", "-A"); git(repo, "commit", "-q", "--allow-empty", "-m", message); return git(repo, "rev-parse", "HEAD"); }
// Links. Windows creates symbolic links only with Developer Mode or elevation. Where it can, every link case below runs for real
// (the Dell session is elevated); where it cannot, the asserted behaviour is that a commit holding a link fails closed: the sync
// refuses (SnapshotError "error") and the snapshot it leaves is not reported as the commit's (verification refuses it).
export const canLink = (() => {
  let d = null;
  try { d = fs.mkdtempSync(path.join(os.tmpdir(), "rk-snap-link-")); fs.writeFileSync(path.join(d, "a"), "x"); fs.symlinkSync("a", path.join(d, "l")); return true; }
  catch { return false; }
  finally { if (d) fs.rmSync(d, { recursive: true, force: true }); }
})();
/** Commits a symbolic link (mode 120000) through the index, so the fixture does not depend on the host git's core.symlinks (the Dell's is false). */
export function commitLink(repo, name, to, message = "link") {
  git(repo, "update-index", "--add", "--cacheinfo", `120000,${blobOf(repo, to)},${name}`);
  git(repo, "commit", "-q", "-m", message);
  return git(repo, "rev-parse", "HEAD");
}
/** The repository path as a link target reaches it from the filesystem root: no drive, forward slashes (a chain of `..` ends at the root). */
export const fromRoot = (p) => (process.platform === "win32" ? p.slice(2).replace(/\\/g, "/").replace(/^\//, "") : p.slice(1));
/** Without symlink privilege: a commit with a link refuses the sync and what is left behind is not the commit. */
export function assertNoLinkHost(t) {
  const f = fixture(t);
  const c = commitLink(f.repo, "src/alias.rs", "lib.rs");
  assert.throws(() => syncSnapshot({ checkout: f.repo, rev: c, root: f.root }), (e) => e instanceof SnapshotError && e.code === "error" && /alias\.rs/.test(e.message) && /symbolic links/.test(e.message));
  assert.equal(fs.existsSync(path.join(f.dir, "src", "alias.rs")), false);
  assert.throws(() => verifySnapshot({ checkout: f.repo, rev: c, root: f.root }), (e) => e.code === "mismatch");
}

export function fixture(t, files = { "Cargo.toml": "[workspace]\n", "src/lib.rs": "pub fn a() {}\n", "README.md": "x\n", ".gitignore": "target/\nnode_modules/\n*.log\n" }) {
  const repo = tmp(t, "rk-snap-repo-");
  git(repo, "init", "-q", "-b", "main");
  write(repo, files);
  const commit = commitAll(repo);
  const root = path.join(tmp(t, "rk-snap-own-"), "root");
  fs.mkdirSync(root, { mode: 0o700 });
  return { repo, root, commit, dir: path.join(root, repoKey(keyPath(repo))) };
}
export function mtimes(dir) {
  const out = {};
  const walk = (d) => { for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = path.join(d, e.name); if (e.isDirectory()) walk(p); else out[path.relative(dir, p)] = fs.lstatSync(p, { bigint: true }).mtimeNs; } };
  walk(dir);
  return out;
}

/** A per-user host configuration file naming `snapshotRoot` (or any body), in its own temporary home; returns the file's path. */
export function hostConfig(t, body, { home = tmp(t, "rk-snap-home-") } = {}) {
  const file = path.join(home, ".config", "rightkit", "gate.json");
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, typeof body === "string" ? body : JSON.stringify({ schema: HOST_CONFIG_SCHEMA, ...body }));
  return file;
}
/** A configuration file location that holds nothing. */
export const noConfig = (t) => path.join(tmp(t, "rk-snap-noconfig-"), ".config", "rightkit", "gate.json");

export const refusesPath = (f, name, rev = f.commit) => assert.throws(() => verifySnapshot({ checkout: f.repo, rev, root: f.root }), (e) => e instanceof SnapshotError && e.code === "mismatch" && e.message.includes(name), `verify refuses ${name}`);
export const dirLinkType = process.platform === "win32" ? "junction" : "dir";
export const dependencyFixture = (t) => fixture(t, { "package.json": "{\"name\":\"root\",\"private\":true}\n", "pnpm-lock.yaml": "lockfileVersion: '9.0'\n", "apps/web/package.json": "{\"name\":\"web\"}\n", "tools/package.json": "{\"name\":\"tools\"}\n", "src/lib.rs": "x\n", ".gitignore": "target/\nnode_modules/\n" });
export function blobOf(repo, text) {
  const r = spawnSync("git", ["hash-object", "-w", "--stdin"], { cwd: repo, input: text, encoding: "utf8" });
  if (r.status !== 0) throw new Error(r.stderr);
  return r.stdout.trim();
}
