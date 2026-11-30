import assert from "node:assert/strict";
import test from "node:test";
import { aa03, aa04, aa05, aa06, aa07, aa08, aa09, aa10, aa11, aa12, aa13, aa14, aa15, FAIL, judge, LINE_IDS, LINES, NOT_MEASURED, PASS, pkgs, worst } from "./app-acceptance-lines.mjs";
import { ownerTracer } from "./app-acceptance-run.mjs";

const HOST = "x86_64-pc-windows-msvc";
const SNAP = "D:/m/snapshots/52cd6e2910aa0001";
let n = 0;
/** A broker job as the driver hands it to the judges. Times are milliseconds. */
const job = (verb, crates, { ws = "engine", submitted = 0, spawned = submitted, ended = spawned + 1000, extra = [], blockers = [], status = "SUCCEEDED", ...rest } = {}) => {
  const args = ["--profile", "release", ...crates.flatMap((c) => ["-p", c]), ...extra];
  return { file: `r${n++}.json`, verified: true, jobId: `j${n}`, argv: ["cargo", verb, ...args], sub: verb, args, cwd: `${SNAP}/${ws}`, gate: { snapshot: SNAP, commit: "c".repeat(40) }, submitted, started: spawned, spawned, ended, blockers, status, ...rest };
};
const run = (app, phase, jobs, more = {}) => ({ app, phase, jobs, commit: "c".repeat(40), exit: 0, log: "", starts: [], cacheWritten: [], startMs: 0, endMs: 100_000, durationMs: 100_000, record: { status: "passed", endedAt: "2026-11-30T00:00:00Z", end: { by: "the gate itself", reason: null } }, ...more });

test("every line has an id, a sentence and the words it comes from", () => {
  assert.equal(LINE_IDS.length, 15);
  for (const l of LINES) { assert.match(l.id, /^AA\d\d$/); assert.ok(l.line.length > 20); assert.ok(l.words.length > 10); }
});

test("pkgs reads -p in each spelling", () => {
  assert.deepEqual(pkgs({ args: ["-p", "a", "--package", "b", "--package=c", "-pd"] }), ["a", "b", "c", "d"]);
});

test("AA03: the 29 Nov shape, one crate per request and other machines' targets, fails; one request per workspace and stage passes", () => {
  const perCrate = run("coderight", "first", [job("clippy", ["coderight-config"]), job("clippy", ["coderight-hooks"]), job("clippy", ["coderight-media"], { extra: ["--target", "aarch64-apple-darwin"] })]);
  const r = aa03(perCrate, { hostTarget: HOST });
  assert.equal(r.status, FAIL); assert.match(r.detail, /2 requests for one workspace, stage, feature set and target/); assert.match(r.detail, /another machine's target \(aarch64-apple-darwin\)/);
  const together = run("coderight", "first", [job("clippy", ["coderight-config", "coderight-hooks", "coderight-media"]), job("doc", ["coderight-config", "coderight-hooks"]), job("clippy", ["coderight-tauri"], { ws: "apps/coderight-tauri/src-tauri" }), job("build", ["coderight"], { extra: ["--bin", "coderight"] })]);
  assert.equal(aa03(together, { hostTarget: HOST }).status, PASS);
  const featureSets = run("pulse", "first", [job("clippy", ["pulse-windows"]), job("clippy", ["pulse-windows"], { extra: ["--features", "qa-views"] })]);
  assert.equal(aa03(featureSets, { hostTarget: HOST }).status, PASS, "a feature set is its own request");
  const twoPhase = run("heardright", "first", [
    job("clippy", ["hr-core", "hr-audio"], { ws: "." }),
    job("clippy", ["heardright-tauri"], { ws: "." }),
  ]);
  assert.equal(aa03(twoPhase, { hostTarget: HOST, sidecarBoundCrates: new Set(["heardright-tauri"]) }).status, PASS, "2-phase clippy split isolating sidecar-bound crate passes");
  assert.equal(aa03(twoPhase, { hostTarget: HOST }).status, FAIL, "without sidecarBound designation, splitting clippy in one workspace fails");
  const splitTest = run("heardright", "first", [
    job("test", ["hr-core"], { ws: ".", extra: ["--no-run"] }),
    job("test", ["heardright-tauri"], { ws: ".", extra: ["--no-run"] }),
  ]);
  assert.equal(aa03(splitTest, { hostTarget: HOST, sidecarBoundCrates: new Set(["heardright-tauri"]) }).status, FAIL, "test builds never split for sidecarBound");
});

test("AA04: a request sent after the broker finished everything before it means the gate held it back", () => {
  const held = run("a", "first", [job("clippy", ["x"], { submitted: 0, ended: 10_000 }), job("doc", ["x"], { submitted: 60_000, ended: 70_000 })]);
  assert.equal(aa04(held).status, FAIL);
  const together = run("a", "first", [job("clippy", ["x"], { submitted: 0, ended: 10_000 }), job("doc", ["x"], { submitted: 500, spawned: 10_100, ended: 20_000 })]);
  assert.equal(aa04(together).status, PASS);
});

test("AA05: a waiting request must start within the limit of the previous end, unless the broker says the host was full", () => {
  const slow = run("a", "first", [job("clippy", ["x"], { submitted: 0, ended: 10_000 }), job("doc", ["x"], { submitted: 100, spawned: 25_000, ended: 30_000 })]);
  const r = aa05(slow, { gapMs: 2000 });
  assert.equal(r.status, FAIL); assert.match(r.detail, /15 s between/);
  const full = run("a", "first", [job("clippy", ["x"], { submitted: 0, ended: 10_000 }), job("doc", ["x"], { submitted: 100, spawned: 25_000, ended: 30_000, blockers: ["lane-cap:ANALYSIS"] })]);
  assert.equal(aa05(full, { gapMs: 2000 }).status, PASS, "the broker deciding the host is full is not a gap");
  const quick = run("a", "first", [job("clippy", ["x"], { submitted: 0, ended: 10_000 }), job("doc", ["x"], { submitted: 100, spawned: 10_400, ended: 30_000, blockers: ["exclusive:workspace:o/a#x"] })]);
  assert.equal(aa05(quick, { gapMs: 2000 }).status, PASS);
  assert.equal(aa05(quick, { gapMs: undefined }).status, NOT_MEASURED);
});

test("AA06: a repeat that sends a request, runs a Class A program or stores a result fails", () => {
  assert.equal(aa06(run("a", "repeat", [])).status, PASS);
  assert.equal(aa06(run("a", "repeat", [job("clippy", ["x"])])).status, FAIL);
  assert.equal(aa06(run("a", "repeat", [], { starts: [{ program: "C:/t/rustfmt.exe", args: ["--check", "a.rs"] }] })).status, FAIL);
  assert.equal(aa06(run("a", "repeat", [], { cacheWritten: [{ name: "k", row: "clippy:x" }] })).status, FAIL);
});

test("AA07: a request for a workspace the commit did not touch fails", () => {
  const r = run("a", "next", [job("clippy", ["x"], { ws: "engine", rebuilt: 3 }), job("clippy", ["y"], { ws: "apps/t/src-tauri", rebuilt: 0 })]);
  const workspaceOf = (j) => j.cwd.slice(SNAP.length + 1);
  assert.equal(aa07(r, { touched: new Set(["engine"]), workspaceOf }).status, FAIL);
  const ok = aa07(r, { touched: new Set(["engine", "apps/t/src-tauri"]), workspaceOf });
  assert.equal(ok.status, PASS); assert.match(ok.detail, /Cargo rebuilt 3 unit/);
  assert.equal(aa07(r, {}).status, NOT_MEASURED);
});

test("AA09: a QA runner, a test run or nextest as a broker job fails", () => {
  assert.equal(aa09(run("a", "first", [job("test", ["x"], { extra: ["--no-run"] }), job("clippy", ["x"])])).status, PASS);
  assert.equal(aa09(run("a", "first", [job("test", ["x"])])).status, FAIL);
  assert.equal(aa09(run("a", "first", [{ ...job("build", []), adapter: "rightkit-qa", argv: ["adapter", "rightkit-qa", "run"] }])).status, FAIL);
});

test("AA10: apps launched together must each reach the broker while the others are still going", () => {
  const a = run("heardright", "first", [job("clippy", ["h"], { submitted: 1000 })], { startMs: 0, endMs: 50_000 });
  const b = run("coderight", "first", [job("clippy", ["c"], { submitted: 2000 })], { startMs: 0, endMs: 60_000 });
  assert.equal(aa10([a, b]).status, PASS);
  const late = run("pulse", "first", [job("clippy", ["p"], { submitted: 61_000 })], { startMs: 0, endMs: 90_000 });
  assert.equal(aa10([a, b, late]).status, FAIL);
  assert.equal(aa10([a]).status, NOT_MEASURED);
  // 30 Nov, Dell: CodeRight was stopped by its own cheap checks after 42 s and sent the broker nothing. The others' first requests came later; they did not wait for it.
  const stopped = run("coderight", "first", [], { startMs: 0, endMs: 42_000, exit: 1 });
  const h = run("heardright", "first", [job("clippy", ["h"], { submitted: 300_000 })], { startMs: 0, endMs: 900_000 });
  const p = run("pulse", "first", [job("build", ["p"], { submitted: 80_000 })], { startMs: 0, endMs: 530_000 });
  assert.equal(aa10([stopped, h, p]).status, PASS);
});

test("AA11: an overlapping second run of one app and the same kind is refused at once (GC-A29); one that waited and ran, or reached the broker, fails", () => {
  const first = run("a", "twice-1", [job("clippy", ["x"], { submitted: 1000 })], { startMs: 0, endMs: 50_000 });
  const waitLine = "2026-11-30T00:00:00.100Z rightkit-gate: waiting in line for this repository's snapshot: it is held by a \"check\" run (pid 1, commit 0123456789ab)";
  const heldLine = "2026-11-30T00:00:51.000Z rightkit-gate: snapshot lock held b0dc94f2";
  // The gate's own refusal of a run of the holder's kind (snapshot.mjs takeSnapshotLockForRun).
  const refusal = "rightkit-gate: BLOCKED: this repository's snapshot is held by a \"compile\" run (pid 1, commit 0123456789ab), the same kind as this one: two runs of one kind are never queued; cancel that run to let this one go, or let it finish; nothing ran";
  const cleanRefusal = run("a", "twice-2", [], { startMs: 100, endMs: 200, exit: 1, log: refusal, record: { status: "blocked" } });
  const r = aa11(first, cleanRefusal);
  assert.equal(r.status, PASS); assert.match(r.detail, /GC-A29/);
  // Waiting in line is for a run of another kind. Two of one kind: the second that waited 51 s and then ran was not refused.
  const waited = run("a", "twice-2", [job("clippy", ["x"], { submitted: 52_000 })], { startMs: 100, endMs: 60_000, lockHeldMs: 51_000, log: `${waitLine}\n${heldLine}` });
  const notRefused = aa11(first, waited);
  assert.equal(notRefused.status, FAIL); assert.match(notRefused.detail, /was not refused: it waited in line and then ran/);
  const crashWithoutLock = run("a", "twice-2", [], { startMs: 100, endMs: 200, exit: 2, log: "something exploded" });
  assert.equal(aa11(first, crashWithoutLock).status, FAIL);
  const silent = run("a", "twice-2", [], { startMs: 100, endMs: 60_000, lockHeldMs: 51_000, log: heldLine });
  assert.equal(aa11(first, silent).status, FAIL, "a second run of the same kind that got the snapshot while the first was going was not refused");
  const early = run("a", "twice-2", [job("clippy", ["x"], { submitted: 20_000 })], { startMs: 100, endMs: 60_000, lockHeldMs: 51_000, log: `${waitLine}\n${heldLine}` });
  assert.equal(aa11(first, early).status, FAIL, "nothing of the second run may reach the broker before the first ended");
  const after = run("a", "twice-2", [], { startMs: 70_000, endMs: 90_000, lockHeldMs: 70_500, log: heldLine });
  assert.equal(aa11(first, after).status, NOT_MEASURED, "no overlap, no line");
  assert.equal(aa11(first, null).status, NOT_MEASURED);
});

test("AA12: a window from our process trees fails, one from another program does not, an untraceable one is not measured", () => {
  const seen = [{ pid: 10, exe: "conhost.exe", class: "ConsoleWindowClass", title: "x" }];
  assert.equal(aa12({ ok: true, samples: 100, seen }, { ours: () => true }).status, FAIL);
  assert.equal(aa12({ ok: true, samples: 100, seen }, { ours: () => false }).status, PASS);
  assert.equal(aa12({ ok: true, samples: 100, seen }, { ours: () => null }).status, NOT_MEASURED);
  assert.equal(aa12({ ok: false, samples: 0, seen: [] }, { ours: () => false }).status, NOT_MEASURED);
});

test("ownerTracer: a window is ours only when its process descends from a gate of this run or from the broker", () => {
  const t = (s) => Date.parse(`2026-11-30T00:00:${s}Z`);
  const iso = (s) => `2026-11-30T00:00:${s}Z`;
  const roots = new Map([[500, { from: t("10"), to: t("50") }], [77, { from: -Infinity, to: Infinity }]]);
  const events = [
    { id: 4688, pid: 500, ppid: 400, time: iso("10") }, // the gate
    { id: 4688, pid: 600, ppid: 500, time: iso("12") }, // its child
    { id: 4688, pid: 610, ppid: 600, time: iso("13") }, // its grandchild
    { id: 4688, pid: 700, ppid: 77, time: iso("20") }, // a broker job
    { id: 4688, pid: 900, ppid: 300, time: iso("21") }, // Edge from the taskbar: its parent is the shell
  ];
  const baseline = [{ pid: 300, ppid: 4, started: "2026-11-29T08:00:00Z" }, { pid: 77, ppid: 4, started: "2026-11-29T08:00:00Z" }, { pid: 310, ppid: 300, started: "2026-11-29T09:00:00Z" }];
  const ours = ownerTracer({ events, baseline, roots, continuous: true });
  assert.equal(ours(610, t("14")), true, "grandchild of the gate");
  assert.equal(ours(700, t("21")), true, "child of the broker");
  assert.equal(ours(900, t("22")), false, "started during the run by the shell (30 Nov: Edge, opened by Adrian)");
  assert.equal(ours(310, t("22")), false, "alive before the run, child of the shell");
  assert.equal(ours(12345, t("22")), null, "in neither record: a hole, not a pass");
  // A process number is reused: 600 named something else before the gate's child took it, and a baseline process whose parent number is now the gate's is not its child.
  const reused = ownerTracer({ events, baseline: [...baseline, { pid: 320, ppid: 500, started: "2026-11-29T09:00:00Z" }], roots, continuous: true });
  assert.equal(reused(320, t("22")), false, "its parent 500 was another process a day earlier");
  // A record made before the process table was kept: an unbroken record of starts means a process with no start was there before the runs.
  assert.equal(ownerTracer({ events, baseline: null, roots, continuous: true })(300, t("22")), false);
  assert.equal(ownerTracer({ events, baseline: null, roots, continuous: false })(300, t("22")), null);
});

test("AA08: unit test programs run once; an end-to-end crate's programs are built and not started in a run that stops before qualify", () => {
  const exe = (name) => ({ path: `D:/m/t/release/deps/${name}.exe`, sha256: "ab".repeat(32) });
  const key = (name) => `d:/m/t/release/deps/${name}.exe`;
  const unit = job("test", ["core"], { extra: ["--no-run"], ended: 5000, testExecutables: [exe("core-0123456789abcdef")] });
  const e2e = job("test", ["app-e2e"], { ws: "app/qa-e2e", extra: ["--no-run"], ended: 6000, testExecutables: [exe("journey-0123456789abcdef")] });
  const log = "rightkit-gate: note: app-e2e is an end-to-end crate: its test scan compiles with --no-run here; its tests run in the qualify stage";
  const started = [{ exe: "D:/m/t/release/deps/core-0123456789abcdef.exe", at: 7000 }];
  const hashes = { [key("core-0123456789abcdef")]: "ab".repeat(32), [key("journey-0123456789abcdef")]: "ab".repeat(32) };
  const base = { log, starts: started, processGaps: [], imageNow: hashes };
  const ok = aa08(run("a", "first", [unit, e2e], base), { stage: "compile" });
  assert.equal(ok.status, PASS, ok.detail); assert.match(ok.detail, /1 end-to-end build/);
  // The same record judged as a run to qualify: there the end-to-end program must have been started.
  assert.equal(aa08(run("a", "first", [unit, e2e], base), { stage: "qualify" }).status, FAIL);
  // Started in a stage that does not run it.
  const early = aa08(run("a", "first", [unit, e2e], { ...base, starts: [...started, { exe: "D:/m/t/release/deps/journey-0123456789abcdef.exe", at: 8000 }] }), { stage: "compile" });
  assert.equal(early.status, FAIL); assert.match(early.detail, /a stage that does not run it/);
  // A unit test program that never ran still fails, whatever the stage.
  assert.equal(aa08(run("a", "first", [unit, e2e], { ...base, starts: [] }), { stage: "compile" }).status, FAIL);
  // No hashes kept after the run: the signed-program part is not shown, so the line is not measured rather than passed or failed.
  assert.equal(aa08(run("a", "first", [unit, e2e], { ...base, imageNow: null }), { stage: "compile" }).status, NOT_MEASURED);
  assert.equal(aa08(run("a", "first", [unit, e2e], { ...base, imageNow: { ...hashes, [key("core-0123456789abcdef")]: "cd".repeat(32) } }), { stage: "compile" }).status, FAIL);
});

test("AA13: a run with no end, or a cancel recorded as UNKNOWN or without a requester, fails", () => {
  assert.equal(aa13([run("a", "first", [])]).status, PASS);
  assert.equal(aa13([run("a", "first", [], { record: { status: "running" } })]).status, FAIL);
  assert.equal(aa13([run("a", "first", [], { record: null })]).status, FAIL);
  const unknown = run("a", "first", [job("clippy", ["x"], { status: "CANCELLED", cancelReason: "UNKNOWN" })]);
  assert.match(aa13([unknown]).detail, /cancelled with reason UNKNOWN/);
  const noWho = run("a", "first", [job("clippy", ["x"], { status: "CANCELLED", cancelReason: "GATE_OWNER_LOST" })]);
  assert.equal(aa13([noWho]).status, FAIL);
  const full = run("a", "first", [job("clippy", ["x"], { status: "CANCELLED", cancelReason: "GATE_OWNER_LOST", cancelRequester: { kind: "broker", detail: "owner pid 1 gone" } })]);
  assert.equal(aa13([full]).status, PASS);
});

test("AA14: the whole wall clock is judged, and a run without a limit is not measured", () => {
  const r = run("coderight", "first", [], { durationMs: 2_700_000 });
  assert.equal(aa14([r], { limitsMs: { coderight: { first: 600_000 } } }).status, FAIL, "45 minutes against a 10 minute limit fails: broker time is not subtracted");
  assert.equal(aa14([r], { limitsMs: { coderight: { first: 3_000_000 } } }).status, PASS);
  assert.equal(aa14([r], { limitsMs: {} }).status, NOT_MEASURED);
});

test("AA15: processor use above the cap for more than the allowed share of samples fails", () => {
  const calm = { samples: Array.from({ length: 100 }, (_, i) => (i < 3 ? 95 : 70)) };
  const hot = { samples: Array.from({ length: 100 }, (_, i) => (i < 40 ? 99 : 70)) };
  const cfg = { capPercent: 80, tolerancePercent: 5, overShare: 0.05 };
  assert.equal(aa15(calm, cfg).status, PASS); assert.equal(aa15(hot, cfg).status, FAIL); assert.equal(aa15({ samples: [1, 2] }, cfg).status, NOT_MEASURED);
});

test("worst: a fail beats not measured beats pass", () => {
  assert.equal(worst([{ status: PASS, detail: "a" }, { status: NOT_MEASURED, detail: "b" }]).status, NOT_MEASURED);
  assert.equal(worst([{ status: PASS, detail: "a" }, { status: NOT_MEASURED, detail: "b" }, { status: FAIL, detail: "c" }]).status, FAIL);
});

test("judge: accepted only when every line passes; an unmeasured line is not a pass", () => {
  const mk = (app, phase, jobs = []) => run(app, phase, jobs);
  const phases = { first: [mk("heardright", "first"), mk("coderight", "first")], repeat: [mk("heardright", "repeat")], next: [], twice: null };
  const v = judge({ phases, cfg: { limits: { gapMs: 2000 }, limitsMs: {}, cpu: { capPercent: 80, tolerancePercent: 5, overShare: 0.05 } }, host: { hostTarget: HOST, windows: null, cpu: null, ours: () => false, touchedOf: () => new Set(), workspaceOf: () => () => null } });
  assert.equal(v.accepted, false);
  assert.deepEqual(Object.keys(v.lines), [...LINE_IDS]);
  assert.equal(v.lines.AA11.status, NOT_MEASURED); assert.equal(v.lines.AA12.status, NOT_MEASURED); assert.equal(v.lines.AA06.status, PASS);
});
