import test from "node:test";
import { withoutGit } from "./test-support/fixture-git.mjs";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { SnapshotError, WINDOWS_JOB_SCHEMA, acquireSnapshotLock, containLockHolder, liveLockChildren, lockHolderRun, queryJobHolder, lockView, recordLockChild, windowsJobLive, repositoryOf, snapshotCommand, syncSnapshot, takeSnapshotLock, acquireSnapshotStagingLock, acquireSnapshotStagingLockAsync, snapshotStagingLockFile, withSnapshotStagingLock } from "./snapshot.mjs";
import { spawn as spawnAsync } from "node:child_process";

const GIT_ENV = { GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t", GIT_CONFIG_GLOBAL: process.platform === "win32" ? "NUL" : "/dev/null", GIT_CONFIG_NOSYSTEM: "1" };

function fixture() {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), "rk-snaplock-"));
  const repo = path.join(base, "repo");
  fs.mkdirSync(repo);
  const git = (...args) => {
    if (withoutGit(repo, args)) return "";
    const r = spawnSync("git", args, { cwd: repo, encoding: "utf8", env: { ...process.env, ...GIT_ENV } });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout.trim();
  };
  git("init", "-q");
  fs.writeFileSync(path.join(repo, "a.txt"), "a\n");
  git("add", "a.txt");
  git("-c", "commit.gpgsign=false", "-c", "maintenance.auto=false", "commit", "-q", "-m", "one");
  const root = path.join(base, "snapshots");
  const checkout = repositoryOf(repo).checkout;
  const lockFile = path.join(root, `${repositoryOf(repo).key}.lock`);
  return { base, repo, root, checkout, lockFile, commit: git("rev-parse", "HEAD") };
}
const take = (f, lock = {}) => takeSnapshotLock({ checkout: f.repo, root: f.root, managedRoot: null, lock });
const sync = (f, lock = {}) => syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root, managedRoot: null, lock });

function deadPid() {
  let pid = 2 ** 22 + 7;
  for (;;) { try { process.kill(pid, 0); pid += 1; } catch (e) { if (e.code === "ESRCH") return pid; pid += 1; } }
}
const seamIdentity = (pid, start = "x") => `${process.platform === "win32" ? "win32" : process.platform}:${pid}:${start}`;
const freshToken = (label) => `${label}-${crypto.randomUUID()}`;
const writeLock = (f, body) => { fs.mkdirSync(f.root, { recursive: true, mode: 0o700 }); fs.writeFileSync(f.lockFile, JSON.stringify(body)); };
const busy = (fn, pattern) => assert.throws(fn, (e) => e instanceof SnapshotError && e.code === "busy" && pattern.test(e.message), `expected a busy refusal matching ${pattern}`);

test("the legacy lock (no broker on the host) is the one lock file, with its token, and is released by its taker only", () => {
  const f = fixture();
  const release = take(f);
  assert.equal(release.lockFile, f.lockFile);
  const body = JSON.parse(fs.readFileSync(f.lockFile, "utf8"));
  assert.equal(body.pid, process.pid); assert.equal(body.host, os.hostname()); assert.equal(body.token, release.token); assert.ok(body.startedAt);
  assert.equal(release.held(), true);
  busy(() => take(f), /held by pid/);
  release();
  assert.equal(fs.existsSync(f.lockFile), false);
  assert.equal(release.held(), false);
  release();
  const again = take(f); assert.notEqual(again.token, release.token); again();
});

test("a legacy lock whose holder is proven gone is reclaimed by the next taker, which names the dead owner and the proof", () => {
  const f = fixture();
  const dead = deadPid();
  writeLock(f, { pid: dead, host: os.hostname(), startedAt: "2026-11-09T00:00:00.000Z", token: "old" });
  const release = take(f);
  assert.deepEqual(Object.keys(release.reclaimed).sort(), ["from", "proof"]);
  assert.equal(release.reclaimed.from, `pid ${dead}`); assert.match(release.reclaimed.proof, /is gone/);
  assert.equal(JSON.parse(fs.readFileSync(f.lockFile, "utf8")).token, release.token);
  assert.equal(fs.existsSync(`${f.lockFile}.reclaim`), false, "the reclaim reservation never outlives the reclaim");
  release();
  assert.equal(release.held(), false, `the taker's release frees the lock (kept for: ${JSON.stringify(release.kept ?? null)})`);
  const fresh = take(f); assert.equal(fresh.reclaimed, undefined, "a free snapshot reclaims nothing"); fresh();
});

test("a legacy lock is never moved when its holder is live, another host's, unreadable or being reclaimed", () => {
  const f = fixture();
  const original = (body) => { writeLock(f, body); return fs.readFileSync(f.lockFile, "utf8"); };
  let text = original({ pid: process.pid, host: os.hostname(), startedAt: "t", token: "live" });
  busy(() => take(f), /held by pid/); assert.equal(fs.readFileSync(f.lockFile, "utf8"), text);
  text = original({ pid: deadPid(), host: `${os.hostname()}-elsewhere`, startedAt: "t", token: "other" });
  busy(() => take(f), /on .*-elsewhere/); assert.equal(fs.readFileSync(f.lockFile, "utf8"), text);
  fs.writeFileSync(f.lockFile, "not json"); busy(() => take(f), /cannot be read as a lock/); assert.equal(fs.readFileSync(f.lockFile, "utf8"), "not json");
  text = original({ pid: -3, host: os.hostname(), token: "bad" }); busy(() => take(f), /cannot be read as a lock/);
  text = original({ pid: deadPid(), host: os.hostname(), startedAt: "t", token: "stale" });
  fs.writeFileSync(`${f.lockFile}.reclaim`, "someone else");
  busy(() => take(f), /being reclaimed by another process/); assert.equal(fs.readFileSync(f.lockFile, "utf8"), text);
});

test("a legacy lock that names its holder's birth identity tells a reused pid from the holder; an unreadable identity proves nothing", () => {
  const f = fixture();
  const identityOf = (answer) => (pid) => (pid === process.pid ? answer : null);
  const stale = { pid: process.pid, host: os.hostname(), startedAt: "t", token: "was-mine", birth: "x:birth-A" };
  writeLock(f, stale);
  busy(() => take(f, { identityOf: identityOf("x:birth-A") }), /held by pid/);
  busy(() => take(f, { identityOf: identityOf(null) }), /held by pid/);
  const reused = take(f, { identityOf: identityOf("x:birth-B") });
  assert.equal(reused.reclaimed.from, `pid ${process.pid}`);
  assert.equal(JSON.parse(fs.readFileSync(f.lockFile, "utf8")).birth, "x:birth-B", "the new lock carries this process's own birth identity");
  reused();
});

test("the seam body is written whole and a dead holder's lock is reclaimed only on the broker's proof", () => {
  const f = fixture();
  const dead = deadPid();
  let body = { pid: process.pid, identity: seamIdentity(process.pid), commit: f.commit, token: freshToken("mine") };
  const old = { pid: dead, identity: seamIdentity(dead, "gone"), commit: f.commit, token: "old" };
  const mine = take(f, { body });
  assert.deepEqual(JSON.parse(fs.readFileSync(f.lockFile, "utf8")), body); mine();
  writeLock(f, old);
  busy(() => take(f, { body }), /reclaimed only on the broker's proof/);
  busy(() => take(f, { body, judge: () => false }), /gave no such proof/);
  assert.deepEqual(JSON.parse(fs.readFileSync(f.lockFile, "utf8")), old, "no proof, no change");
  body = { ...body, token: freshToken("mine") };
  let asked = null;
  const reclaimed = take(f, { body, judge: (holder) => { asked = holder; return true; } });
  assert.deepEqual(asked, old);
  assert.equal(reclaimed.reclaimed.from, old.identity); assert.match(reclaimed.reclaimed.proof, /the broker showed the snapshot idle/);
  assert.deepEqual(JSON.parse(fs.readFileSync(f.lockFile, "utf8")), body);
  reclaimed();
});

test("a live seam holder is never reclaimed, whatever the broker says", () => {
  const f = fixture();
  const live = { pid: process.pid, identity: seamIdentity(process.pid, "birth-A"), commit: f.commit, token: "live" };
  writeLock(f, live);
  busy(() => take(f, { body: { ...live, token: "next" }, judge: () => true, identityOf: () => seamIdentity(process.pid, "birth-A") }), /is held by/);
  assert.equal(JSON.parse(fs.readFileSync(f.lockFile, "utf8")).token, "live");
});

test("the sync joins the lock its caller took: it re-checks it, never releases it, and refuses another snapshot's lock or one that is not held", () => {
  const f = fixture();
  const release = take(f);
  const first = sync(f, { held: lockView(release) });
  assert.equal(first.commit, f.commit); assert.equal(first.release, undefined, "a sync hands back no release");
  assert.equal(fs.readFileSync(path.join(first.path, "a.txt"), "utf8"), "a\n");
  assert.equal(release.held(), true, "the sync did not release the lock it joined");
  const second = sync(f, { held: lockView(release) });
  assert.equal(second.written, 0, "the second sync of an unchanged commit writes nothing");
  assert.equal(release.held(), true);
  assert.throws(() => sync(f, { held: { lockFile: path.join(f.root, "other.lock"), held: () => true } }), (e) => e.code === "error" && /is not the lock of/.test(e.message));
  assert.throws(() => sync(f, { held: { lockFile: f.lockFile } }), (e) => e.code === "error");
  release();
  assert.throws(() => sync(f, { held: { lockFile: f.lockFile, held: () => false } }), (e) => e.code === "busy" && /is not held by this process/.test(e.message));
});

test("a sync that takes its own lock holds it for the sync alone, and a refused sync leaves no lock", () => {
  const f = fixture();
  const plain = sync(f);
  assert.equal(plain.release, undefined); assert.equal(fs.existsSync(f.lockFile), false);
  const other = take(f);
  assert.throws(() => sync(f), (e) => e.code === "busy" && /held by pid/.test(e.message));
  assert.equal(other.held(), true, "a refused sync never touches the lock of its holder");
  other();
  assert.throws(() => syncSnapshot({ checkout: f.repo, rev: "0".repeat(40), root: f.root, managedRoot: null }));
  assert.equal(fs.existsSync(f.lockFile), false, "a refused sync (unknown revision) leaves no lock behind");
});

test("what a nested gate is handed can show that the lock is held and cannot release it", () => {
  const f = fixture();
  const release = take(f);
  const view = lockView(release);
  assert.deepEqual(Object.keys(view).sort(), ["held", "joined", "lockFile", "token"]);
  assert.equal(view.token, release.token); assert.equal(view.lockFile, f.lockFile); assert.equal(view.joined, true); assert.equal(view.held(), true);
  assert.equal(view.release, undefined);
  release();
  assert.equal(view.held(), false, "the view follows the lock");
});

test("`snapshot` syncs under the lock its host route names, refuses when the route refuses, and is busy while another process holds the snapshot", () => {
  const f = fixture();
  const lines = []; const errors = [];
  const o = { cwd: f.repo, snapshotRoot: f.root, managedRoot: null, env: process.env, platform: process.platform, out: (l) => lines.push(l), err: (l) => errors.push(l) };
  let asked = null;
  const body = { pid: process.pid, identity: seamIdentity(process.pid), commit: f.commit, token: freshToken("seam-token") };
  assert.equal(snapshotCommand(o, ["--commit", f.commit], { lockFor: (q) => { asked = q; return { lock: { body } }; } }), 0, errors.join("\n"));
  assert.equal(asked.commit, f.commit); assert.equal(asked.root, f.root); assert.equal(path.resolve(asked.checkout), path.resolve(f.repo));
  assert.match(lines.join("\n"), /snapshot .* commit=[0-9a-f]{40} tree=[0-9a-f]{40} written=\d+/);
  assert.equal(fs.existsSync(f.lockFile), false, "the lock covers the sync alone");
  const refusing = []; fs.rmSync(path.join(f.root, repositoryOf(f.repo).key), { recursive: true, force: true });
  assert.equal(snapshotCommand({ ...o, err: (l) => refusing.push(l) }, [], { lockFor: () => ({ refusal: "rightkit-gate: BLOCKED: RK_SEAM_IDENTITY: no identity; nothing ran" }) }), 1);
  assert.deepEqual(refusing, ["rightkit-gate: BLOCKED: RK_SEAM_IDENTITY: no identity; nothing ran"]);
  assert.equal(fs.existsSync(path.join(f.root, repositoryOf(f.repo).key)), false);
  const holder = take(f);
  const blocked = []; const before = fs.readFileSync(f.lockFile, "utf8");
  assert.equal(snapshotCommand({ ...o, err: (l) => blocked.push(l) }, ["--commit", f.commit]), 1);
  assert.match(blocked.join("\n"), /snapshot busy: .*held by pid/);
  assert.equal(fs.readFileSync(f.lockFile, "utf8"), before);
  holder();
  assert.equal(snapshotCommand(o, ["--commit", f.commit]), 0);
  const verified = []; const hold2 = take(f);
  assert.equal(snapshotCommand({ ...o, out: (l) => verified.push(l) }, ["--commit", f.commit, "--verify"], { lockFor: () => assert.fail("a verify takes no lock") }), 0);
  assert.match(verified.join("\n"), /verified/); hold2();
});

test("a dead holder's lock is not reclaimed while a process group it recorded still runs; it is once the group ends (gate-owned containment outside the broker)", { skip: process.platform === "win32" }, async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-lock-children-"));
  const lockFile = path.join(dir, "repo.lock");
  let dead = 4_000_000; while (dead > 3_000_000) { try { process.kill(dead, 0); dead -= 1; } catch (e) { if (e.code === "ESRCH") break; dead -= 1; } }
  fs.writeFileSync(lockFile, JSON.stringify({ pid: dead, host: os.hostname(), startedAt: new Date().toISOString(), token: "old" }));
  const child = spawnAsync("sleep", ["30"], { detached: true, stdio: "ignore" });
  try {
    fs.mkdirSync(`${lockFile}.children`); fs.writeFileSync(path.join(`${lockFile}.children`, `group-${child.pid}.json`), JSON.stringify({ group: child.pid }));
    assert.deepEqual(liveLockChildren(lockFile), [child.pid]);
    assert.throws(() => acquireSnapshotLock(lockFile), (e) => e instanceof SnapshotError && /process group\(s\) it started still run/.test(e.message));
    assert.ok(fs.existsSync(lockFile), "the lock stays");
  } finally { try { process.kill(-child.pid, "SIGKILL"); } catch {  } }
  await new Promise((r) => child.once("exit", r));
  for (let i = 0; i < 50 && liveLockChildren(lockFile).length; i += 1) await new Promise((r) => setTimeout(r, 20));
  const mine = acquireSnapshotLock(lockFile);
  assert.ok(mine.reclaimed, "reclaimed once the group ended"); assert.equal(fs.existsSync(`${lockFile}.children`), false, "the dead records go with the reclaim");
  mine();
});

test("a recorded launcher that exits while a descendant survives in its group keeps its record and the lock (regression: the record went with the root's exit)", { skip: process.platform === "win32" }, async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-lock-launcher-"));
  const lockFile = path.join(dir, "repo.lock");
  const release = acquireSnapshotLock(lockFile);
  const launcher = recordLockChild(spawnAsync("/bin/sh", ["-c", "sleep 30 </dev/null >/dev/null 2>&1 & exit 0"], { detached: true, stdio: "ignore" }));
  const record = path.join(`${lockFile}.children`, `group-${launcher.pid}.json`);
  try {
    await new Promise((r) => launcher.once("exit", r));
    await new Promise((r) => setImmediate(r));
    assert.ok(fs.existsSync(record), "the record outlives the launcher while its group runs");
    assert.deepEqual(liveLockChildren(lockFile), [launcher.pid]);
    release();
    assert.ok(fs.existsSync(lockFile), "release keeps the lock while the survivor runs");
  } finally { try { process.kill(-launcher.pid, "SIGKILL"); } catch {  } }
  for (let i = 0; i < 100 && liveLockChildren(lockFile).length; i += 1) await new Promise((r) => setTimeout(r, 20));
  assert.deepEqual(liveLockChildren(lockFile), [], "the group is gone");
  release();
  assert.equal(fs.existsSync(lockFile), false, "released once the group ended");
});

test("an unreadable child-record directory counts as a live group: a dead holder's lock is not reclaimed (only ENOENT means no records)", { skip: process.platform === "win32" || process.getuid?.() === 0 }, () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-lock-unreadable-"));
  const lockFile = path.join(dir, "repo.lock");
  assert.deepEqual(liveLockChildren(lockFile), [], "no record directory: no records");
  let dead = 4_000_000; while (dead > 3_000_000) { try { process.kill(dead, 0); dead -= 1; } catch (e) { if (e.code === "ESRCH") break; dead -= 1; } }
  fs.writeFileSync(lockFile, JSON.stringify({ pid: dead, host: os.hostname(), startedAt: new Date().toISOString(), token: "old" }));
  const records = `${lockFile}.children`;
  fs.mkdirSync(records); fs.chmodSync(records, 0o000);
  try {
    const live = liveLockChildren(lockFile);
    assert.equal(live.length, 1); assert.match(String(live[0]), /^unreadable \(EACCES\)$/);
    assert.throws(() => acquireSnapshotLock(lockFile), (e) => e instanceof SnapshotError && e.code === "busy" && /still run \(unreadable/.test(e.message));
    assert.ok(fs.existsSync(lockFile), "the lock stays");
    assert.match(String(liveLockChildren(lockFile, { readdir: () => { throw Object.assign(new Error("io"), { code: "EIO" }); } })[0]), /unreadable \(EIO\)/);
  } finally { fs.chmodSync(records, 0o700); }
});

const jobOfScript = (script) => /\$name = '([^']+)'/.exec(fs.readFileSync(script, "utf8"))[1];
const recordOf = (lockFile) => JSON.parse(fs.readFileSync(path.join(`${lockFile}.children`, "job.json"), "utf8"));
// Off Windows the lock starts no job holder, so there is no record to drain.
const drainFake = (lockFile) => { if (!fs.existsSync(path.join(`${lockFile}.children`, "job.json"))) return; const rec = recordOf(lockFile); fs.writeFileSync(path.join(`${lockFile}.children`, rec.holder), JSON.stringify({ schema: WINDOWS_JOB_SCHEMA, job: rec.job, state: "drained" })); };
const fakeWindowsOps = ({ state = "holding", why = "", check = "IN" } = {}) => ({
  startHolder(script) { const file = script.slice(0, -".ps1".length); assert.ok(fs.existsSync(script), "the holder script is written before the launch"); fs.writeFileSync(file, JSON.stringify({ schema: WINDOWS_JOB_SCHEMA, state, why, job: jobOfScript(script) })); },
  selfCheck: () => check, sleep: () => {},
});

test("Windows: a child that has just exited does not keep the lock: release counts again", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-lock-exit-"));
  const lockFile = path.join(dir, "repo.lock");
  let asked = 0; // the first count still includes the child that exited a moment ago
  const release = acquireSnapshotLock(lockFile, {}, { platform: "win32", windowsOps: { ...fakeWindowsOps(), query: () => ({ active: ++asked === 1 ? 2 : 1 }) } });
  release();
  assert.equal(asked, 2);
  assert.equal(fs.existsSync(lockFile), false, `the lock is freed (kept for: ${JSON.stringify(release.kept ?? null)})`);
  fs.rmSync(dir, { recursive: true, force: true });
});

test("Windows: the new holder is put in its lock's named job before work runs; a holder that cannot contain it refuses the lock and leaves none", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-lock-win-"));
  const lockFile = path.join(dir, "repo.lock");
  const release = acquireSnapshotLock(lockFile, {}, { platform: "win32", windowsOps: fakeWindowsOps() });
  const record = JSON.parse(fs.readFileSync(path.join(`${lockFile}.children`, "job.json"), "utf8"));
  assert.equal(record.contained, true); assert.match(record.job, /^Local\\RightKitSnapshotLock-/);
  assert.equal(fs.readdirSync(`${lockFile}.children`).some((n) => n.endsWith(".ps1")), false, "the script file goes once the holder reported");
  drainFake(lockFile); release();
  const other = path.join(dir, "other.lock");
  assert.throws(() => acquireSnapshotLock(other, {}, { platform: "win32", windowsOps: fakeWindowsOps({ state: "failed", why: "AssignProcessToJobObject failed (5)" }) }), (e) => e instanceof SnapshotError && /could not contain the gate: AssignProcessToJobObject failed/.test(e.message));
  assert.equal(fs.existsSync(other), false, "no lock is kept without containment");
  const third = path.join(dir, "third.lock");
  assert.throws(() => acquireSnapshotLock(third, {}, { platform: "win32", windowsOps: fakeWindowsOps({ check: "OUT" }) }), (e) => e instanceof SnapshotError && /not contained by its job .*self-check OUT.*refused before any work ran/.test(e.message));
  assert.equal(fs.existsSync(third), false, "an uncontained gate keeps no lock");
});

test("Windows: what still runs in a lock's job: a fresh count from the holder; drained or no record is none; uncontained (at release too) or unanswered is live", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-lock-winlive-"));
  const lockFile = path.join(dir, "repo.lock");
  assert.deepEqual(windowsJobLive(lockFile), [], "no job record: no job was made for this lock");
  containLockHolder(lockFile, "tok", { ops: fakeWindowsOps() });
  const at = (active) => ({ query: () => ({ active }) });
  assert.equal(windowsJobLive(lockFile, at(1)).length, 1, "a dead holder's job with a survivor is live");
  assert.deepEqual(windowsJobLive(lockFile, at(0)), []);
  assert.deepEqual(windowsJobLive(lockFile, { self: 1, ...at(1) }), [], "at its own release the holder is the one process");
  assert.equal(windowsJobLive(lockFile, { self: 1, ...at(2) }).length, 1, "a child still running keeps the lock at release");
  assert.match(windowsJobLive(lockFile, { query: () => { throw new Error("no answer"); }, probe: () => { throw new Error("no word from Windows"); } })[0], /unknown \(no answer; no word from Windows\)/);
  const mute = () => { throw new Error("no answer"); };
  assert.deepEqual(windowsJobLive(lockFile, { query: mute, probe: () => ({ exists: false }) }), [], "Windows has no such job: every process of it has ended");
  assert.deepEqual(windowsJobLive(lockFile, { query: mute, probe: () => ({ exists: true, active: 0 }) }), [], "the job exists with no process in it");
  assert.match(windowsJobLive(lockFile, { query: mute, probe: () => ({ exists: true, active: 2 }) })[0], /2 process\(es\); its holder is gone/, "a survivor in the job keeps the lock");
  assert.match(windowsJobLive(lockFile, { self: 1, query: mute, probe: () => assert.fail("a holder never asks Windows about its own job") })[0], /unknown \(no answer\)/);
  const rec = recordOf(lockFile);
  fs.writeFileSync(path.join(`${lockFile}.children`, rec.holder), JSON.stringify({ schema: WINDOWS_JOB_SCHEMA, job: rec.job, state: "drained" }));
  assert.deepEqual(windowsJobLive(lockFile, { query: () => assert.fail("a drained job needs no query") }), []);
  const out = path.join(dir, "out.lock"); containLockHolder(out, "o", { ops: fakeWindowsOps() });
  fs.writeFileSync(path.join(`${out}.children`, "job.json"), JSON.stringify({ ...recordOf(out), contained: false }));
  assert.match(windowsJobLive(out, at(0))[0], /did not contain/); assert.match(windowsJobLive(out, { self: 1, ...at(1) })[0], /did not contain/, "an uncontained record never authorizes the holder's own release");
  fs.writeFileSync(path.join(`${out}.children`, "job.json"), "{");
  assert.equal(liveLockChildren(out, { platform: "win32" }).length, 1, "an unreadable record is live");
});

test("Windows: a fresh count is the holder's answer to this query's own nonce; a stale ack or no answer is never a count", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-lock-winq-"));
  const file = path.join(dir, "job-holder.json");
  const job = "Local\\RightKitSnapshotLock-current";
  fs.writeFileSync(file, JSON.stringify({ schema: WINDOWS_JOB_SCHEMA, job, state: "holding" }));
  fs.writeFileSync(`${file}.ack`, JSON.stringify({ schema: WINDOWS_JOB_SCHEMA, job, nonce: "f".repeat(32), active: 0 }));
  const answer = (active, as = job) => () => { const q = JSON.parse(fs.readFileSync(`${file}.query`, "utf8")); fs.writeFileSync(`${file}.ack`, JSON.stringify({ schema: WINDOWS_JOB_SCHEMA, job: as, nonce: q.nonce, active })); };
  assert.deepEqual(queryJobHolder(file, { job, sleep: answer(3) }), { active: 3 });
  assert.throws(() => queryJobHolder(file, { job, timeoutMs: 30, sleep: () => {} }), /did not answer a fresh count/);
  assert.throws(() => queryJobHolder(file, { job, timeoutMs: 30, sleep: answer(0, "Local\\RightKitSnapshotLock-old") }), /did not answer a fresh count/, "another job's answer to this nonce is no count");
  fs.writeFileSync(file, JSON.stringify({ schema: WINDOWS_JOB_SCHEMA, job: "Local\\RightKitSnapshotLock-old", state: "drained" }));
  assert.throws(() => queryJobHolder(file, { job, timeoutMs: 30, sleep: () => {} }), /did not answer a fresh count/, "another job's drained is not this one's");
  assert.equal(fs.existsSync(`${file}.query`), false);
});

test("Windows: two successive locks of one name: the earlier generation's holder, still alive, can neither answer for nor report drained the current one", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-lock-wingen-"));
  const lockFile = path.join(dir, "repo.lock");
  const first = acquireSnapshotLock(lockFile, {}, { platform: "win32", windowsOps: fakeWindowsOps() });
  const old = recordOf(lockFile);
  drainFake(lockFile); first();
  const second = acquireSnapshotLock(lockFile, {}, { platform: "win32", windowsOps: fakeWindowsOps() });
  const now = recordOf(lockFile);
  assert.notEqual(now.job, old.job); assert.notEqual(now.holder, old.holder, "each generation's holder files are its own");
  const children = `${lockFile}.children`;
  fs.writeFileSync(path.join(children, old.holder), JSON.stringify({ schema: WINDOWS_JOB_SCHEMA, job: old.job, state: "drained" }));
  fs.writeFileSync(path.join(children, now.holder), JSON.stringify({ schema: WINDOWS_JOB_SCHEMA, job: old.job, state: "drained" }));
  const asked = [];
  const live = windowsJobLive(lockFile, { query: (file, { job }) => { asked.push([path.basename(file), job]); return { active: 2 }; } });
  assert.deepEqual(asked, [[now.holder, now.job]], "the count is asked of the current holder, about the current job");
  assert.equal(live.length, 1, "the current job's survivor keeps the lock");
  fs.writeFileSync(path.join(children, now.holder), JSON.stringify({ schema: WINDOWS_JOB_SCHEMA, job: now.job, state: "holding" }));
  assert.match(windowsJobLive(lockFile, { self: 1, query: (file, opts) => queryJobHolder(file, { ...opts, timeoutMs: 30, sleep: () => { const q = `${file}.query`; if (fs.existsSync(q)) fs.writeFileSync(`${file}.ack`, JSON.stringify({ schema: WINDOWS_JOB_SCHEMA, job: old.job, nonce: JSON.parse(fs.readFileSync(q, "utf8")).nonce, active: 1 })); } }) })[0], /unknown/, "an answer naming the old job is no count");
  drainFake(lockFile); second();
  assert.equal(fs.existsSync(lockFile), false, "the current lock is released once its own job drained");
});

test("Windows: a dead holder's job made before the host's last boot is gone (regression: a reboot left the lock busy for good); without a reboot an unanswering holder stays busy", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-lock-winboot-"));
  const lockFile = path.join(dir, "repo.lock");
  containLockHolder(lockFile, "boot", { ops: fakeWindowsOps() });
  const at = recordOf(lockFile).at;
  assert.ok(Number.isFinite(at), "the record names when its job was made");
  const dead = () => { throw new Error("no answer"); };
  assert.deepEqual(windowsJobLive(lockFile, { query: dead, bootTime: () => at + 1 }), [], "rebooted since: nothing of the job survives");
  assert.match(windowsJobLive(lockFile, { query: dead, bootTime: () => at - 1, probe: () => { throw new Error("no word from Windows"); } })[0], /unknown \(no answer/, "no reboot, and Windows cannot say: an unanswered holder is unknown");
  assert.match(windowsJobLive(lockFile, { query: dead, bootTime: () => { throw new Error("cim"); }, probe: () => { throw new Error("no word from Windows"); } })[0], /unknown/, "an unreadable boot time proves nothing");
  assert.equal(windowsJobLive(lockFile, { self: 1, query: () => ({ active: 2 }), bootTime: () => at + 1 }).length, 1, "the live holder's own release never uses the boot time");
});

test("NN22: a sync that removes anything names what it removed (a build output left in the snapshot)", () => {
  const f = fixture();
  const first = sync(f);
  assert.deepEqual(first.removedPaths ?? [], []);
  fs.mkdirSync(path.join(first.path, "app", "dist"), { recursive: true }); fs.writeFileSync(path.join(first.path, "app", "dist", "index.html"), "x");
  fs.writeFileSync(path.join(first.path, "stray.txt"), "x");
  const second = sync(f);
  assert.equal(second.removed, 2);
  assert.deepEqual([...second.removedPaths].sort(), ["app/", "stray.txt"]);
  fs.rmSync(f.base, { recursive: true, force: true });
});

test("GC-A29: takeSnapshotLockForRun and lock wait loops are absent from snapshot.mjs", () => {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const snapSrc = fs.readFileSync(path.join(here, "snapshot.mjs"), "utf8");
  assert.equal(snapSrc.includes("takeSnapshotLockForRun"), false);
  assert.equal(/waiting in line for this repository's snapshot/.test(snapSrc), false);
});

test("GC-A29: same-kind and different-commit overlaps refuse immediately naming holder; different-kind same-commit co-holds without waiting", () => {
  const f = fixture();
  fs.mkdirSync(f.root, { recursive: true, mode: 0o700 });
  const winFake = { windowsOps: fakeWindowsOps() };
  const first = acquireSnapshotLock(f.lockFile, {}, { run: { kind: "compile", commit: f.commit }, ...winFake });
  const holder = lockHolderRun(f.lockFile);
  assert.deepEqual({ kind: holder.kind, commit: holder.commit, token: holder.token, pid: holder.pid }, { kind: "compile", commit: f.commit, token: first.token, pid: process.pid });

  assert.throws(
    () => acquireSnapshotLock(f.lockFile, {}, { run: { kind: "compile", commit: f.commit }, ...winFake }),
    (e) => e instanceof SnapshotError
      && e.code === "busy"
      && e.reason === "RK_RUN_LOCK_BUSY"
      && e.sameKind === true
      && e.message.includes(String(process.pid))
      && e.message.includes(f.commit)
      && e.message.includes("compile"),
  );
  assert.equal(first.held(), true, "refused same-kind run left primary lock untouched");

  const otherCommit = "b".repeat(40);
  assert.throws(
    () => acquireSnapshotLock(f.lockFile, {}, { run: { kind: "clippy", commit: otherCommit }, ...winFake }),
    (e) => e instanceof SnapshotError
      && e.code === "busy"
      && e.reason === "RK_RUN_LOCK_BUSY"
      && e.sameKind === false
      && e.message.includes(String(process.pid))
      && e.message.includes(f.commit)
      && e.message.includes("compile"),
  );

  const second = acquireSnapshotLock(f.lockFile, {}, { run: { kind: "clippy", commit: f.commit }, ...winFake });
  assert.equal(second.coHeld, true);
  assert.notEqual(second.lockFile, f.lockFile);
  assert.equal(path.basename(second.lockFile), `${path.basename(f.lockFile, ".lock")}.${second.token}.lock`);
  assert.equal(second.held(), true);
  assert.equal(first.held(), true);

  const seeded = sync(f, { held: lockView(first) });
  assert.equal(seeded.commit, f.commit);
  const coSync = syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root, managedRoot: null, lock: { held: lockView(second) } });
  assert.equal(coSync.coHeld, true);
  assert.equal(coSync.written, 0);
  assert.equal(coSync.removed, 0);

  drainFake(f.lockFile);
  first();
  assert.equal(fs.existsSync(f.lockFile), false);
  assert.throws(
    () => acquireSnapshotLock(f.lockFile, {}, { run: { kind: "clippy", commit: f.commit }, ...winFake }),
    (e) => e instanceof SnapshotError && e.code === "busy" && e.reason === "RK_RUN_LOCK_BUSY" && e.sameKind === true && e.message.includes("clippy"),
  );

  drainFake(second.lockFile);
  second();
  assert.equal(fs.existsSync(second.lockFile), false);
  fs.rmSync(f.base, { recursive: true, force: true });
});

test("GC-A29: a holder with unknown kind refuses immediately with RK_RUN_LOCK_BUSY", () => {
  const f = fixture();
  fs.mkdirSync(f.root, { recursive: true, mode: 0o700 });
  const winFake = { windowsOps: fakeWindowsOps() };
  const old = acquireSnapshotLock(f.lockFile, {}, winFake);
  assert.equal(lockHolderRun(f.lockFile).kind, null);
  assert.throws(
    () => acquireSnapshotLock(f.lockFile, {}, { run: { kind: "clippy", commit: f.commit }, ...winFake }),
    (e) => e instanceof SnapshotError && e.code === "busy" && e.reason === "RK_RUN_LOCK_BUSY" && e.sameKind === false,
  );
  drainFake(f.lockFile);
  old();
  fs.rmSync(f.base, { recursive: true, force: true });
});

test("same-commit sync does not preserve staged output directories (Step 1C: staging records own them)", () => {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preserve-staged-"));
  const repo = path.join(base, "repo");
  fs.mkdirSync(repo);
  const git = (...args) => {
    if (withoutGit(repo, args)) return "";
    const r = spawnSync("git", args, { cwd: repo, encoding: "utf8", env: { ...process.env, ...GIT_ENV } });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout.trim();
  };
  git("init", "-q");
  fs.writeFileSync(path.join(repo, ".gitignore"), "dist/\nsrc-tauri/binaries/\nsrc-tauri/gen/\nsrc-tauri/resources/\nsrc-tauri/windows/identity/dist/\n");
  fs.writeFileSync(path.join(repo, "a.txt"), "a\n");
  git("add", ".gitignore", "a.txt");
  git("-c", "commit.gpgsign=false", "-c", "maintenance.auto=false", "commit", "-q", "-m", "one");
  const commit1 = git("rev-parse", "HEAD");
  const root = path.join(base, "snapshots");

  const first = syncSnapshot({ checkout: repo, rev: commit1, root, managedRoot: null });
  const stagedFiles = [
    "dist/index.html",
    "src-tauri/binaries/sidecar.exe",
    "src-tauri/gen/schemas/cap.json",
    "src-tauri/resources/data.bin",
    "src-tauri/windows/identity/dist/id.msix",
  ];
  for (const rel of stagedFiles) {
    const target = path.join(first.path, ...rel.split("/"));
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, `staged:${rel}`);
  }
  fs.writeFileSync(path.join(first.path, "stray-ignored.tmp"), "remove me");
  const second = syncSnapshot({ checkout: repo, rev: commit1, root, managedRoot: null });
  assert.equal(second.removed, 3, "staged output dirs and the stray file are removed (no preserved dirs)");
  assert.deepEqual(second.preservedDirs, []);
  for (const rel of stagedFiles) {
    assert.equal(fs.existsSync(path.join(second.path, ...rel.split("/"))), false, `${rel} not preserved`);
  }
  assert.equal(second.preservedEntries.length, 0);

  fs.writeFileSync(path.join(repo, "a.txt"), "b\n");
  git("add", "a.txt");
  git("-c", "commit.gpgsign=false", "-c", "maintenance.auto=false", "commit", "-q", "-m", "two");
  const commit2 = git("rev-parse", "HEAD");
  const third = syncSnapshot({ checkout: repo, rev: commit2, root, managedRoot: null });
  assert.equal(fs.existsSync(path.join(third.path, "dist")), false);
  fs.rmSync(base, { recursive: true, force: true });
});

test("L5/NN-28: a co-holder arriving mid-sync waits for the primary's sync, then proves the finished snapshot", () => {
  const f = fixture();
  fs.mkdirSync(f.root, { recursive: true, mode: 0o700 });
  const winFake = { windowsOps: fakeWindowsOps() };
  const first = acquireSnapshotLock(f.lockFile, {}, { run: { kind: "compile", commit: f.commit }, ...winFake });
  const second = acquireSnapshotLock(f.lockFile, {}, { run: { kind: "clippy", commit: f.commit }, ...winFake });
  assert.equal(second.coHeld, true);
  const dir = f.lockFile.slice(0, -".lock".length);
  // The primary is mid-sync: its marker names the exact lock text it holds.
  fs.writeFileSync(`${dir}.syncing`, JSON.stringify({ schema: 1, pid: process.pid, commit: f.commit, lock: fs.readFileSync(f.lockFile, "utf8") }));
  const co = (coHoldWait) => syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root, managedRoot: null, lock: { held: lockView(second) }, coHoldWait });
  // Still syncing after the bounded wait: a clean busy refusal, nothing written, no mismatch crash.
  assert.throws(() => co({ waitMs: 20, pollMs: 1, sleep: () => {} }), (e) => e instanceof SnapshotError && e.code === "busy" && /still syncing/.test(e.message));
  assert.equal(fs.existsSync(dir), false, "the co-holder wrote nothing");
  // The primary finishes while the co-holder waits: it then verifies and returns without writing.
  let slept = 0;
  const waited = co({ waitMs: 5000, pollMs: 1, sleep: () => { slept += 1; if (slept === 1) sync(f, { held: lockView(first) }); } });
  assert.equal(waited.coHeld, true);
  assert.equal(waited.written, 0);
  assert.ok(slept >= 1);
  assert.equal(fs.existsSync(`${dir}.syncing`), false, "the primary removed its marker when its sync ended");
  drainFake(f.lockFile); first();
  drainFake(second.lockFile); second();
  fs.rmSync(f.base, { recursive: true, force: true });
});

test("L5/NN-28: a stale sync marker (its primary is gone) is ignored; an unsynced snapshot is a clean mismatch", () => {
  const f = fixture();
  fs.mkdirSync(f.root, { recursive: true, mode: 0o700 });
  const winFake = { windowsOps: fakeWindowsOps() };
  const first = acquireSnapshotLock(f.lockFile, {}, { run: { kind: "compile", commit: f.commit }, ...winFake });
  const second = acquireSnapshotLock(f.lockFile, {}, { run: { kind: "clippy", commit: f.commit }, ...winFake });
  const dir = f.lockFile.slice(0, -".lock".length);
  fs.writeFileSync(`${dir}.syncing`, JSON.stringify({ schema: 1, pid: 1, commit: f.commit, lock: "{\"some\":\"other lock\"}" }));
  assert.throws(
    () => syncSnapshot({ checkout: f.repo, rev: f.commit, root: f.root, managedRoot: null, lock: { held: lockView(second) }, coHoldWait: { graceMs: 10, pollMs: 1, sleep: () => {} } }),
    (e) => e instanceof SnapshotError && e.code === "mismatch",
  );
  drainFake(f.lockFile); first();
  drainFake(second.lockFile); second();
  fs.rmSync(f.base, { recursive: true, force: true });
});

test("L5/NN-28: the snapshot staging lock is re-entrant, recovers a dead holder and refuses a live one", async () => {
  const f = fixture();
  fs.mkdirSync(f.root, { recursive: true, mode: 0o700 });
  const snap = path.join(f.root, "snap");
  const lockFile = snapshotStagingLockFile(snap);
  assert.equal(lockFile, `${path.resolve(snap)}.staging.lck`);
  const a = acquireSnapshotStagingLock(snap);
  assert.throws(() => acquireSnapshotStagingLock(snap), (e) => e instanceof SnapshotError && e.code === "busy" && /already held by this process/.test(e.message));
  const b = acquireSnapshotStagingLock(snap, { reentrant: true });
  assert.equal(a.held(), true);
  b();
  assert.equal(fs.existsSync(lockFile), true, "the outer holder still holds it");
  a();
  assert.equal(fs.existsSync(lockFile), false);
  // A holder whose process is gone is reclaimed.
  fs.writeFileSync(lockFile, JSON.stringify({ schema: 1, pid: deadPid(), host: os.hostname(), startedAt: "2026-01-01T00:00:00Z", token: "dead" }));
  const c = acquireSnapshotStagingLock(snap, { timeoutMs: 1000, pollMs: 1, sleep: () => {} });
  assert.equal(JSON.parse(fs.readFileSync(lockFile, "utf8")).pid, process.pid);
  c();
  // A live holder (this pid on another host cannot be judged gone) is waited for, then refused with busy.
  fs.writeFileSync(lockFile, JSON.stringify({ schema: 1, pid: process.pid, host: `other-${os.hostname()}`, startedAt: "2026-01-01T00:00:00Z", token: "live" }));
  assert.throws(() => acquireSnapshotStagingLock(snap, { timeoutMs: 20, pollMs: 1, sleep: () => {} }), (e) => e instanceof SnapshotError && e.code === "busy");
  await assert.rejects(acquireSnapshotStagingLockAsync(snap, { timeoutMs: 20, pollMs: 1 }), (e) => e instanceof SnapshotError && e.code === "busy");
  assert.equal(JSON.parse(fs.readFileSync(lockFile, "utf8")).token, "live", "a live holder's lock is never touched");
  fs.rmSync(lockFile, { force: true });
  assert.equal(await withSnapshotStagingLock(snap, async () => fs.existsSync(lockFile)), true);
  assert.equal(fs.existsSync(lockFile), false);
  fs.rmSync(f.base, { recursive: true, force: true });
});
