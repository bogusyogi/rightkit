import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { main } from "./bin/rightkit-gate.mjs";
import { classASnapshotRoot, takeSnapshotLock } from "./snapshot.mjs";

// bogusyogi/rightkit#2089: Class A (`--to check`) never takes, waits on or co-holds the lock a compile holds.
const GIT = ["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"];

function checkout(t) {
  const base = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-class-a-lock-")));
  t.after(() => fs.rmSync(base, { recursive: true, force: true }));
  const dir = path.join(base, "checkout");
  fs.mkdirSync(path.join(dir, "crates", "rightkit-one", "src"), { recursive: true });
  fs.writeFileSync(path.join(dir, "crates", "rightkit-one", "Cargo.toml"), "[package]\nname = \"rightkit-one\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
  fs.writeFileSync(path.join(dir, "crates", "rightkit-one", "src", "lib.rs"), "");
  fs.writeFileSync(path.join(dir, ".rightkit-local-build.json"), "{}\n");
  const git = (...args) => { const r = spawnSync("git", [...GIT, ...args], { cwd: dir, encoding: "utf8" }); assert.equal(r.status, 0, `git ${args.join(" ")}: ${r.stderr}`); return r.stdout.trim(); };
  git("init", "-q", "-b", "main"); git("add", "-A"); git("commit", "-q", "-m", "one unit");
  return { dir, commit: git("rev-parse", "HEAD"), base };
}

function harness(f, to) {
  const lines = []; const roots = [];
  const io = {
    cwd: f.dir, platform: process.platform,
    env: Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(GITHUB_ACTIONS|TAURI_CONFIG|RK_|RIGHTKIT_|RUSTRIGHT_)/i.test(name))),
    out: (m) => lines.push(String(m)), err: (m) => lines.push(String(m)),
    spawn: (cmd, args, options = {}) => (cmd === "git" ? spawnSync("git", args, { cwd: options.cwd ?? f.dir, encoding: "utf8", input: options.input }) : { status: 1, stdout: "", stderr: `${cmd} is not started by this test`, signal: null }),
    resolveExecutor: () => ({ kind: "direct", cargo: ["cargo"], env: {} }),
    snapshotRoot: path.join(f.base, "snapshots"),
    takeSnapshotLock: (args) => { roots.push(args.root); return takeSnapshotLock({ ...args, managedRoot: null }); },
    syncSnapshot: ({ root }) => { roots.push(`sync:${root}`); throw Object.assign(new Error(`stopped by the test (${to})`), { code: "busy" }); },
  };
  return { io, lines, roots };
}

test("#2089: a unit --to check locks and syncs the Class A root, not the build root a compile holds", async (t) => {
  const f = checkout(t);
  const buildRoot = path.join(f.base, "snapshots");
  const compile = takeSnapshotLock({ checkout: f.dir, root: buildRoot, managedRoot: null, run: { kind: "compile cargo:other", commit: "0".repeat(40) } });
  t.after(() => compile());
  const h = harness(f, "check");
  await main(["--to", "check", "--unit", "cargo:rightkit-one", "--commit", f.commit], h.io);
  const log = h.lines.join("\n");
  assert.doesNotMatch(log, /RK_RUN_LOCK_BUSY/, log);
  assert.deepEqual(h.roots, [classASnapshotRoot(buildRoot), `sync:${classASnapshotRoot(buildRoot)}`], log);
  assert.equal(compile.held(), true, "the compile's lock is untouched");
});

test("#2089: a unit --to compile still locks the build root", async (t) => {
  const f = checkout(t);
  const h = harness(f, "compile");
  await main(["--to", "compile", "--unit", "cargo:rightkit-one", "--commit", f.commit], h.io);
  assert.equal(h.roots[0], path.join(f.base, "snapshots"), h.lines.join("\n"));
});
