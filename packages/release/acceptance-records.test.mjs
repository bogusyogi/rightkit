// The readers of a gate run's own records and the launcher that writes them (acceptance-lines.mjs, acceptance-launch.mjs, acceptance-cases.mjs), as the
// real-app acceptance uses them. These tests were part of the twelve-line fixture acceptance's test file; the tests of its judge went with it on 30 Nov 2026.
import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";
import os from "node:os";
import path from "node:path";
import { parseCommandLine, processesFromWindowsEvents, readRunDir } from "./acceptance-lines.mjs";
import { execFileSync } from "node:child_process";
import { launch, takeLaunchLock } from "./acceptance-launch.mjs";
import * as LINESMOD from "./acceptance-lines.mjs";

// ---- the records of one good compile run ------------------------------------------------------------------------------------------------------
// Class A: rustfmt:2021 changed (one of its two files changed) and ran; deny is unchanged and reused. Class B: clippy of crate a is unchanged and
// reused, an earlier failure; clippy of crate b changed and ran, as one broker compile. Every record agrees with every other.
// ---- the evidence of one good compile run --------------------------------------------------------------------------------------------------------
// Nothing here is written by the gate (Adrian, 2026-11-21: the test takes nothing from the gate's own reporting): no log, no run record, no row history,
// no cache entry, no forecast, coverage or verdict text. It is what the operating system recorded (programs, parents, times, exits), what the broker signed
// (one clippy job for crate b), what git says (the selected commit's files and the launcher's baseline commit's), the launcher's own record, and the
// previous launched run's own evidence. The row inventory (which rows exist and the files each reads) and when each row became ready are inputs from
// outside the gate; the real sources for them do not exist yet, so on a real run they are null and the lines that need them say so.
// Class A: rustfmt:2021 reads src/a.rs and src/b.rs; src/a.rs changed since the baseline, so rustfmt is owed src/a.rs; deny is unchanged.
// Class B: clippy of crate a is unchanged and failed in the previous run; clippy of crate b changed and was built by one broker job.
const C = "a".repeat(40); const P = "9".repeat(40); const T = "b".repeat(40); const SNAP = "D:\\snap\\k1"; const GATE = 100; const LAUNCHER = 50;
const T0 = Date.UTC(2026, 10, 20, 6, 0, 0);
const at = (s) => new Date(T0 + s * 1000).toISOString();
const GIT = "C:\\Program Files\\Git\\cmd\\git.exe"; const RUSTFMT = "C:\\rust\\bin\\rustfmt.exe"; const RUSTRIGHT = "D:\\managed\\agent-bin\\rustright.exe"; const DENY = "C:\\cargo\\bin\\cargo-deny.exe";
const VERDICT = "D:\\verdicts\\v.json";
const job = (id, argv, { cwd = `${SNAP}\\ws`, start = 6.1, end = 8, waits = { admission: 50, queue: 0, bind: 50 }, gate = { commit: C, tree: T, snapshotUnchanged: true, classA: VERDICT }, extra = {} } = {}) => ({
  file: `R-${id}.json`, verified: { ok: true, problems: [] },
  doc: { provenance: { payload: { jobId: id, request: { requestedArgv: argv, workspace: cwd, adapter: null }, startedAt: start === null ? undefined : at(start), terminalAt: end === null ? undefined : at(end), timingsMs: waits, gate, ...extra } } },
});
const inv = (entries) => new Map(entries.map(([id, stage, files]) => [id, { stage, files }]));
// Both witnesses describe one call: the observed client and the signed job change together.
const same = (r, argv, cwd = `${SNAP}\\ws`) => { const c = r.procs.find((p) => p.exe === RUSTRIGHT); c.args = ["cargo", ...argv]; c.cwd = cwd; const p = r.receipts[0].doc.provenance.payload; p.request.requestedArgv = argv; p.request.workspace = cwd; };
// ---- the evidence readers ---------------------------------------------------------------------------------------------------------------------------
test("a Windows command line is read as its program reads it", () => {
  assert.deepEqual(parseCommandLine('"C:\\Program Files\\Git\\cmd\\git.exe" rev-parse --verify a^{commit}'), ["C:\\Program Files\\Git\\cmd\\git.exe", "rev-parse", "--verify", "a^{commit}"]);
  assert.deepEqual(parseCommandLine('x "a b" c\\\\"d e" "f\\"g"'), ["x", "a b", 'c\\d e', 'f"g']);
  assert.deepEqual(parseCommandLine('x ""'), ["x", ""]);
});
test("Windows start and exit events become programs, an exit joined to the latest start of its pid", () => {
  const ps = processesFromWindowsEvents([
    { id: 4688, time: at(0), pid: 10, ppid: 1, exe: "C:\\a.exe", commandLine: '"C:\\a.exe" x' }, { id: 4689, time: at(1), pid: 10, exit: 0 },
    { id: 4688, time: at(2), pid: 10, ppid: 1, exe: "C:\\b.exe", commandLine: "b y" }, { id: 4689, time: at(3), pid: 10, exit: 3 },
  ]);
  assert.deepEqual(ps.map((p) => [p.exe, p.args, p.end - p.start, p.exit, p.cwd]), [["C:\\a.exe", ["x"], 1000, 0, null], ["C:\\b.exe", ["y"], 1000, 3, null]]);
});
test("no gate-written input is read: a history, a cache entry or the gate's output changes no verdict", () => {
  const src = fs.readFileSync(new URL("./acceptance-lines.mjs", import.meta.url), "utf8");
  for (const word of ["gateOutput", "cacheWrites", "cacheBefore", "history.json", "gate.log", "RK_CACHE_DIVERGENCE"]) assert.equal(src.includes(word), false, `${word} is a gate-written input and the judge must not read it`);
});
test("the launcher's lock: a live holder refuses, a dead one is taken over by exactly one successor and named", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-launch-"));
  const lock = path.join(dir, "l");
  fs.writeFileSync(lock, `${JSON.stringify({ runId: "r", pid: process.pid })}\n`);
  assert.match(takeLaunchLock(lock, { runId: "s", pid: 1 }).refused, /holds/);
  fs.writeFileSync(lock, `${JSON.stringify({ runId: "k", pid: 999999, out: "o" })}\n`);
  const first = takeLaunchLock(lock, { runId: "s", pid: process.pid });
  assert.deepEqual(first.previous, { runId: "k", out: "o", pid: 999999, reclaimed: true });
  // The same dead holder cannot be taken twice: the lock is now live (ours), so a second launcher is refused.
  assert.match(takeLaunchLock(lock, { runId: "t", pid: 1 }, { isAlive: () => true }).refused, /holds/);
  // A takeover racing the first: the lock was already moved aside, so a rename of a missing lock is refused, not taken.
  const ghost = path.join(dir, "ghost"); fs.writeFileSync(ghost, `${JSON.stringify({ runId: "d", pid: 999998 })}\n`);
  const fsRace = { ...fs, renameSync: (a, b) => { fs.rmSync(a); return fs.renameSync(a, b); } };
  assert.match(takeLaunchLock(ghost, { runId: "u", pid: process.pid }, { fsApi: fsRace }).refused, /taken over before this launcher moved it/);
});
test("5.1 the launcher's takeover is one exclusive claim per dead holder: of two contenders that saw the same dead holder exactly one starts, in either interleaving", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-claim-"));
  const lock = path.join(dir, "l");
  fs.writeFileSync(lock, `${JSON.stringify({ runId: "dead", pid: 999999 })}\n`);
  // B inspects the dead holder; before B acts, A completes its whole takeover. B then finds the claim taken and does not start.
  let a = null;
  const isAlive = (pid) => { if (a === null) { a = takeLaunchLock(lock, { runId: "A", pid: process.pid }, { isAlive: (p) => p === process.pid }); } return pid === process.pid; };
  const b = takeLaunchLock(lock, { runId: "B", pid: 4242 }, { isAlive });
  assert.equal(a.previous?.runId, "dead"); assert.ok(b.refused, "the second contender must be refused");
  assert.equal(JSON.parse(fs.readFileSync(lock, "utf8")).runId, "A");
  // Another dead holder is claimed once by whoever comes first, and the claim files are one per dead holder with none left by a loser.
  fs.rmSync(lock); fs.writeFileSync(lock, `${JSON.stringify({ runId: "dead2", pid: 999998 })}\n`);
  const first = takeLaunchLock(lock, { runId: "C", pid: process.pid }, { isAlive: (p) => p === process.pid });
  assert.equal(first.previous.runId, "dead2");
  assert.equal(fs.readdirSync(dir).filter((n) => n.includes(".successor.")).length, 2);
  // Two different dead holders whose ids and pids have the same length are two claims, not one: the claim name keeps the characters of the identity.
  fs.rmSync(lock); fs.writeFileSync(lock, `${JSON.stringify({ runId: "dead3", pid: 999997 })}\n`);
  const third = takeLaunchLock(lock, { runId: "D", pid: process.pid }, { isAlive: (p) => p === process.pid });
  assert.equal(third.previous?.runId, "dead3", `a later dead holder of the same shape must be takeable: ${third.refused ?? ""}`);
  const claims = fs.readdirSync(dir).filter((n) => n.includes(".successor."));
  assert.equal(claims.length, 3); assert.ok(claims.some((n) => n.includes("dead3")) && claims.some((n) => n.includes("dead2")), `claim names keep the holder's identity: ${claims.join(", ")}`);
});

test("6.11 a handed-in inventory can add rows and files but never remove or narrow the test's own enumeration; the predecessor's Class B outcomes are unknown (Opus R-7, Sonnet F5, Astra SO-02, Sol IP-02, Fable UO-9; Opus R-11, Fable UO-8)", () => {
  const sh = (cwd, ...a) => execFileSync("git", ["-C", cwd, ...a], { encoding: "utf8", windowsHide: true });
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-inv-repo-")); const out = fs.mkdtempSync(path.join(os.tmpdir(), "rk-inv-out-")); const prevOut = fs.mkdtempSync(path.join(os.tmpdir(), "rk-inv-prev-"));
  sh(repo, "init", "-q"); sh(repo, "config", "user.email", "t@t"); sh(repo, "config", "user.name", "t");
  fs.mkdirSync(path.join(repo, "a", "src"), { recursive: true });
  fs.writeFileSync(path.join(repo, "Cargo.toml"), '[workspace]\nmembers = ["a"]\n'); fs.writeFileSync(path.join(repo, "a", "Cargo.toml"), '[package]\nname = "a"\nedition = "2021"\n'); fs.writeFileSync(path.join(repo, "a", "src", "lib.rs"), "fn a() {}\n");
  sh(repo, "add", "-A"); sh(repo, "commit", "-q", "-m", "x"); const commit = sh(repo, "rev-parse", "HEAD").trim(); const tree = sh(repo, "rev-parse", "HEAD^{tree}").trim();
  const events = [{ id: 4688, pid: 100, ppid: 50, exe: "C:\\n.exe", commandLine: "n", time: at(0) }, { id: 4689, pid: 100, exit: 0, time: at(1) }];
  fs.writeFileSync(path.join(prevOut, "launch.json"), JSON.stringify({ runId: "p".repeat(64), endedAt: at(-5) })); fs.writeFileSync(path.join(prevOut, "processes.json"), JSON.stringify({ kind: "windows-security", events, continuous: true, problems: [] }));
  fs.writeFileSync(path.join(out, "launch.json"), JSON.stringify({ runId: "r".repeat(64), commit, startedAt: at(0), baseline: { commit, out: prevOut, runId: "p".repeat(64) } })); fs.writeFileSync(path.join(out, "processes.json"), JSON.stringify({ kind: "windows-security", events }));
  const own = readRunDir(out, { repo });
  assert.ok(own.inventory.has("rustfmt:2021") && own.inventory.has("clippy:.:a"), `the test's own enumeration finds the rows: ${[...own.inventory.keys()].join(", ")}`);
  // a hand-written file that names the right tree and states no rows
  const file = path.join(out, "inv.json"); fs.writeFileSync(file, JSON.stringify({ tree, rows: {}, uncovered: [] }));
  const handed = readRunDir(out, { repo, inventoryFile: file });
  assert.deepEqual([...handed.inventory.keys()].sort(), [...own.inventory.keys()].sort(), "an empty hand-written inventory removed nothing");
  assert.ok(handed.inventoryUncovered.length >= own.inventoryUncovered.length, "it did not claim a kind covered");
  fs.writeFileSync(file, JSON.stringify({ tree, rows: { "x:extra": { stage: "A", files: ["a/src/lib.rs"] }, "rustfmt:2021": { stage: "A", files: ["more.rs"] } } }));
  const added = readRunDir(out, { repo, inventoryFile: file });
  assert.ok(added.inventory.has("x:extra")); assert.deepEqual(added.inventory.get("rustfmt:2021").files.includes("more.rs"), true); assert.ok(added.inventory.get("rustfmt:2021").files.includes("a/src/lib.rs"), "own files stay");
  // the predecessor's broker outcomes are not read, so no Class B row is known to have passed or failed
  assert.ok(own.prior.unknownRows.has("clippy:.:a"), "a Class B row's prior outcome is unknown"); assert.equal(own.prior.failedRows.has("clippy:.:a"), false);
  // a predecessor whose process export failed, or was empty, or broke, is not evidence that nothing failed
  for (const bad of [{ kind: "windows-security", events: [], continuous: false, problems: ["the Security log could not be read"] }, { kind: "windows-security", events, continuous: true, problems: ["x"] }, { kind: "windows-security", events, continuous: false, problems: [] }]) { fs.writeFileSync(path.join(prevOut, "processes.json"), JSON.stringify(bad)); assert.equal(readRunDir(out, { repo }).prior, null, "an unusable predecessor record yields no prior outcomes"); }
  // a predecessor Class A tool with no recorded end is unknown, not passed
  const open = [{ id: 4688, pid: 100, ppid: 50, exe: "C:\\tools\\rustfmt.exe", commandLine: "rustfmt --check --edition 2021 a.rs", time: at(-9) }];
  fs.writeFileSync(path.join(prevOut, "processes.json"), JSON.stringify({ kind: "windows-security", events: open, continuous: true, problems: [] }));
  assert.ok(readRunDir(out, { repo }).prior.unknownRows.has("rustfmt:2021"), "a tool start with no end leaves its row unknown");
});

test("6.14 the reader names only the files of the launcher's record, the process record and the receipts list; a source scan fails if it ever names a file the gate writes", () => {
  const names = new Set([...readRunDir.toString().matchAll(/"([\w.-]+\.(?:json|txt|log|ndjson|jsonl))"/g)].map((m) => m[1]));
  // the launcher's own record, the OS process record, the receipts list, and the launcher's own listings (the cache store before and after, the snapshot stat record)
  assert.deepEqual([...names].sort(), ["cache-store-after.json", "cache-store.json", "launch.json", "processes.json", "receipts.txt", "snapshot-stat.json"], "the production reader's file names");
});

test("10.7 the receipt verifier gets everything the installed rustright verify-receipt asks for: pinned key, key id, host and broker digest, and the receipt's own job id, nonce and request digest (run8: 7 receipts 'did not verify' for want of arguments)", () => {
  const body = JSON.stringify({ provenance: { payload: { jobId: "job-1", nonce: "ab".repeat(32), requestDigest: "cd".repeat(32) }, schema: "rustright.provenance.v1", signature: {} } });
  const argv = LINESMOD.verifierArgv({ file: "R.json", body, key: "04aa", keyId: "k1", host: "BOGUS-DELL", brokerDigest: "bd" });
  assert.deepEqual(argv, ["verify-receipt", "--receipt", "R.json", "--public-key", "04aa", "--key-id", "k1", "--host", "BOGUS-DELL", "--broker-digest", "bd", "--nonce", "ab".repeat(32), "--request-digest", "cd".repeat(32), "--job-id", "job-1"]);
  // a pin missing, or a receipt that names no nonce, request digest or job id, is not verified, never verified on less
  assert.equal(LINESMOD.verifierArgv({ file: "R.json", body, key: "04aa", keyId: "k1", host: "H", brokerDigest: "" }), null);
  for (const drop of ["jobId", "nonce", "requestDigest"]) { const p = JSON.parse(body); delete p.provenance.payload[drop]; assert.equal(LINESMOD.verifierArgv({ file: "R.json", body: JSON.stringify(p), key: "04aa", keyId: "k1", host: "H", brokerDigest: "bd" }), null, drop); }
  assert.equal(LINESMOD.verifierArgv({ file: "R.json", body: "not json", key: "04aa", keyId: "k1", host: "H", brokerDigest: "bd" }), null);
});


// ---- the run facts the real-app judge counts by (acceptance-cases.mjs) -----------------------------------------------------------------------------------
test("the group of a broker job is its workspace, verb, targets and feature flags; a Class A program is a row's tool, never a version probe", async () => {
  const { groupOf, isClassAProgram } = await import("./acceptance-cases.mjs");
  const HOST = "x86_64-pc-windows-msvc"; const SNAP = "D:\\data\\snapshots\\k1";
  const job = (ws, verb, targets, features) => {
    const args = [verb, ...(features ? features.split(" ") : []), ...[].concat(targets).flatMap((x) => ["--target", x]), "--locked"];
    return { args, sub: verb, cwd: ws === "." ? SNAP : `${SNAP}\\${ws.replaceAll("/", "\\")}`, gate: { snapshot: `\\\\?\\${SNAP}` } };
  };
  const prog = (program, args) => ({ program, exe: program, args, at: 0, end: 1, exit: 0, argsKnown: true, ambiguous: false, pid: 101, ppid: 7 });
  const j = job("app/src-tauri", "clippy", "x86_64-unknown-linux-gnu", "--all-features");
  assert.deepEqual(groupOf(j, HOST), { workspace: "app/src-tauri", verb: "clippy", targets: ["x86_64-unknown-linux-gnu"], features: "--all-features", crates: [] });
  assert.deepEqual(groupOf({ ...j, args: ["test", "--locked"] }, HOST).targets, [HOST], "no --target is the host");
  assert.deepEqual(groupOf({ ...job(".", "clippy", HOST, ""), args: ["clippy", "-p", "a", "--package", "b", "--locked"] }, HOST).crates, ["a", "b"]);
  assert.equal(groupOf(job(".", "doc", HOST, "--features x,y"), HOST).workspace, ".");
  assert.equal(isClassAProgram(prog("C:\\t\\rustfmt.exe", ["--version"])), false);
  assert.equal(isClassAProgram(prog("C:\\t\\node.exe", ["--check", "a.js"])), true);
  assert.equal(isClassAProgram(prog("C:\\t\\node.exe", ["--check", "D:\\snap\\app\\dist\\main.js"])), false, "a build output checked after the web build is not a Class A row");
  assert.equal(isClassAProgram(prog("C:\\t\\cargo.exe", ["metadata", "--no-deps"])), false);
  assert.equal(isClassAProgram(prog("C:\\t\\cargo.exe", ["deny", "check"])), true);
});
