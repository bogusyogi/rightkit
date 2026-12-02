import assert from "node:assert/strict";
import test from "node:test";
import { aa01, aa03, aa04, aa05, aa06, aa07, aa08, aa09, aa10, aa11, aa12, aa13, aa14, aa15, aa16, aa17, aa18, aa19, aa20, aa21, FAIL, judge, LINE_IDS, LINES, NOT_MEASURED, PASS, pkgs, worst } from "./app-acceptance-lines.mjs";
import { IGNORE_SEALED_ENV, appDirOf, ownerTracer, receiptExtras, receiptsDirOf, sidecarBoundCratesAt, tauriConfigBinds } from "./app-acceptance-run.mjs";
import { sidecarBoundCrate } from "./deterministic-scans.mjs";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { descendantPidsFromEvents, openDescendantStarts } from "./acceptance-launch.mjs";

const HOST = "x86_64-pc-windows-msvc";
const SNAP = "D:/m/snapshots/52cd6e2910aa0001";
let n = 0;
const job = (verb, crates, { ws = "engine", submitted = 0, spawned = submitted, ended = spawned + 1000, extra = [], blockers = [], status = "SUCCEEDED", ...rest } = {}) => {
  const args = ["--profile", "release", ...crates.flatMap((c) => ["-p", c]), ...extra];
  return { file: `r${n++}.json`, verified: true, jobId: `j${n}`, argv: ["cargo", verb, ...args], sub: verb, args, cwd: `${SNAP}/${ws}`, gate: { snapshot: SNAP, commit: "c".repeat(40) }, submitted, started: spawned, spawned, ended, blockers, status, ...rest };
};
const run = (app, phase, jobs, more = {}) => ({ app, phase, jobs, commit: "c".repeat(40), exit: 0, log: "", starts: [], cacheWritten: [], startMs: 0, endMs: 100_000, durationMs: 100_000, record: { status: "passed", endedAt: "2026-11-30T00:00:00Z", end: { by: "the gate itself", reason: null } }, ...more });

test("every line has an id, a sentence and the words it comes from", () => {
  assert.equal(LINE_IDS.length, 21);
  for (const l of LINES) { assert.match(l.id, /^AA\d\d$/); assert.ok(l.line.length > 20); assert.ok(l.words.length > 10); }
});

test("AA19 process ancestry keeps a reparented Git shim child and closes it only from its exit event", () => {
  const events = [
    { id: 4688, pid: 10, ppid: 1, time: "2026-12-01T00:00:00.000Z" },
    { id: 4688, pid: 11, ppid: 10, time: "2026-12-01T00:00:01.000Z" },
    { id: 4689, pid: 11, time: "2026-12-01T00:00:01.100Z" },
    { id: 4688, pid: 12, ppid: 11, time: "2026-12-01T00:00:01.050Z" },
  ];
  assert.deepEqual([...descendantPidsFromEvents(10, events)].sort((a, b) => a - b), [10, 11, 12]);
  assert.deepEqual(openDescendantStarts(events, 10).map((s) => s.pid), [10, 12]);
  events.push({ id: 4689, pid: 12, time: "2026-12-01T00:00:02.000Z" }, { id: 4689, pid: 10, time: "2026-12-01T00:00:03.000Z" });
  assert.deepEqual(openDescendantStarts(events, 10), []);
});

test("pkgs reads -p in each spelling", () => {
  assert.deepEqual(pkgs({ args: ["-p", "a", "--package", "b", "--package=c", "-pd"] }), ["a", "b", "c", "d"]);
});

test("AA01: the hash the broker signed for the verdict it read is the hash of the verdict the run left; file times are not read", () => {
  const H = "a".repeat(64);
  const j = (gate) => job("clippy", ["x"], { submitted: 5000, gate: { snapshot: SNAP, commit: "c".repeat(40), classA: "D:\\v\\Verdict-1.json", ...gate } });
  const base = { processGaps: [], verdictHashes: { "verdict-1.json": H } };
  assert.equal(aa01(run("a", "first", [j({ classASha256: H })], base)).status, PASS);
  const other = aa01(run("a", "first", [j({ classASha256: "b".repeat(64) })], base));
  assert.equal(other.status, FAIL); assert.match(other.detail, /not the one this run left/);
  const unsigned = aa01(run("a", "first", [j({})], base));
  assert.equal(unsigned.status, FAIL); assert.match(unsigned.detail, /signed no hash of the Class A verdict/);
  const unlisted = aa01(run("a", "first", [j({ classASha256: H })], { processGaps: [], verdictHashes: {} }));
  assert.equal(unlisted.status, FAIL); assert.match(unlisted.detail, /not in the launcher's hashed listing/);
  const late = aa01(run("a", "first", [j({ classASha256: H })], { ...base, starts: [{ program: "rustfmt", args: ["--check"], at: 1000, end: 9000 }] }));
  assert.equal(late.status, FAIL); assert.match(late.detail, /had not ended at the first submission/);
});

test("AA03: the 29 Nov shape, one crate per request and other machines' targets, fails; one request per workspace and stage passes", () => {
  const perCrate = run("coderight", "first", [job("clippy", ["coderight-config"]), job("clippy", ["coderight-hooks"]), job("clippy", ["coderight-media"], { extra: ["--target", "aarch64-apple-darwin"] })]);
  const r = aa03(perCrate, { hostTarget: HOST });
  assert.equal(r.status, FAIL); assert.match(r.detail, /2 requests for one workspace, stage, feature set and target/); assert.match(r.detail, /another machine's target \(aarch64-apple-darwin\)/);
  const together = run("coderight", "first", [job("clippy", ["coderight-config", "coderight-hooks", "coderight-media"]), job("doc", ["coderight-config", "coderight-hooks"]), job("clippy", ["coderight-tauri"], { ws: "apps/coderight-tauri/src-tauri" }), job("build", ["coderight"], { extra: ["--bin", "coderight"] })]);
  assert.equal(aa03(together, { hostTarget: HOST }).status, PASS);
  const featureSets = run("pulse", "first", [job("clippy", ["pulse-windows"]), job("clippy", ["pulse-windows"], { extra: ["--features", "qa-views"] })]);
  assert.equal(aa03(featureSets, { hostTarget: HOST }).status, PASS, "a feature set is its own request");
  const scopedSolo = run("pulse", "first", [job("clippy", ["membrane"], { ws: "membrane/engine", extra: ["--features", "qa-native"] }), job("clippy", ["membrane-runtime"], { ws: "membrane/engine", extra: ["--features", "qa-native"] }), job("clippy", ["cortex-store"], { ws: "membrane/engine", extra: ["--features", "qa-native"] })]);
  assert.equal(aa03(scopedSolo, { hostTarget: HOST }).status, PASS, "an unqualified feature names each solo crate's own feature: three distinct scoped sets");
  const complete = { rebuiltTruncated: false };
  const twoPhase = run("heardright", "first", [
    job("clippy", ["hr-core", "hr-audio"], { ws: ".", submitted: 0, rebuiltPackages: ["hr-core@0.1.0", "hr-audio@0.1.0", "serde@1.0.0"], ...complete }),
    job("clippy", ["heardright-tauri"], { ws: ".", submitted: 5000, rebuiltPackages: ["heardright-tauri@0.1.0", "tauri@2.0.0"], ...complete }),
  ]);
  const bound = { hostTarget: HOST, sidecarBoundCrates: new Set(["heardright-tauri"]) };
  assert.equal(aa03(twoPhase, bound).status, PASS, "2-phase clippy split isolating sidecar-bound crate passes when Phase 2 rebuilds nothing Phase 1 compiled");
  assert.equal(aa03(twoPhase, { hostTarget: HOST }).status, FAIL, "without sidecarBound designation, splitting clippy in one workspace fails");
  const split = (phase1, phase2) => run("heardright", "first", [job("clippy", ["hr-core", "hr-audio"], { ws: ".", submitted: 0, ...phase1 }), job("clippy", ["heardright-tauri"], { ws: ".", submitted: 5000, ...phase2 })]);
  const missed = aa03(split({ rebuiltPackages: ["serde@1.0.0"], ...complete }, { rebuiltPackages: ["heardright-tauri@0.1.0", "serde@1.0.0"], ...complete }), bound);
  assert.equal(missed.status, FAIL); assert.match(missed.detail, /not a 100% Phase-1 cache hit/); assert.match(missed.detail, /serde@1\.0\.0/);
  const checkedAgain = aa03(split({ rebuiltPackages: [], ...complete }, { rebuiltPackages: ["hr-core@0.1.0"], ...complete }), bound);
  assert.equal(checkedAgain.status, FAIL, "a crate Phase 1 named with -p and Phase 2 compiled again is a miss even when Phase 1 was warm");
  const noData = aa03(split({}, { rebuiltPackages: [], ...complete }), bound);
  assert.equal(noData.status, FAIL); assert.match(noData.detail, /do not both report their rebuilt units/);
  const cut = aa03(split({ rebuiltPackages: [], rebuiltTruncated: true }, { rebuiltPackages: [], ...complete }), bound);
  assert.equal(cut.status, FAIL); assert.match(cut.detail, /truncated/);
  const reversed = aa03(run("heardright", "first", [job("clippy", ["hr-core"], { ws: ".", submitted: 9000, rebuiltPackages: [], ...complete }), job("clippy", ["heardright-tauri"], { ws: ".", submitted: 100, rebuiltPackages: [], ...complete })]), bound);
  assert.equal(reversed.status, FAIL); assert.match(reversed.detail, /was sent before Phase 1/);
  assert.equal(aa03(split({ rebuiltPackages: [], ...complete }, { rebuiltPackages: ["heardright-tauri@0.1.0"], ...complete }), bound).status, PASS, "a fully warm Phase 1 and a Phase 2 that builds only its own crate passes");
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
  // GC-A33 (pack25, 2026-12-02): the next step came 0.65 s after the job's terminal state but 2.7 s after its process exited; the
  // broker's finish in between is the gate's wait, so the line measures from the exit when the receipt gives it.
  const afterFinish = run("a", "first", [job("build", ["x"], { submitted: 0, spawned: 100, exited: 8_000, ended: 10_050 }), job("test", ["x"], { submitted: 10_700, ended: 20_000 })]);
  assert.equal(aa04(afterFinish).status, FAIL, "2.7 s after the process exit");
  const atExit = run("a", "first", [job("build", ["x"], { submitted: 0, spawned: 100, exited: 8_000, ended: 10_050 }), job("test", ["x"], { submitted: 8_400, ended: 20_000 })]);
  assert.equal(aa04(atExit).status, PASS);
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

test("AA05 (GC-A33): a dependent step submitted after the previous job ended is judged too; AA04 exempts it, so nothing else would", () => {
  const late = run("a", "first", [job("build", ["x"], { submitted: 0, ended: 10_000 }), job("test", ["x"], { submitted: 12_700, spawned: 12_800, ended: 20_000, dependsOnEarlier: true })]);
  const r = aa05(late, { gapMs: 2000 });
  assert.equal(r.status, FAIL, "2.8 s from the build's end to the test's start"); assert.match(r.detail, /2\.8 s between/);
  const prompt = run("a", "first", [job("build", ["x"], { submitted: 0, ended: 10_000 }), job("test", ["x"], { submitted: 10_300, spawned: 10_400, ended: 20_000, dependsOnEarlier: true })]);
  assert.equal(aa05(prompt, { gapMs: 2000 }).status, PASS);
  const independent = run("a", "first", [job("clippy", ["x"], { submitted: 0, ended: 10_000 }), job("doc", ["x"], { submitted: 60_000, spawned: 60_100, ended: 70_000 })]);
  assert.equal(aa05(independent, { gapMs: 2000 }).status, PASS, "a late independent request is AA04's failure, not AA05's");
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
  const queued = job("test", ["x"], { started: NaN, spawned: NaN, status: "CANCELLED" });
  assert.equal(aa09(run("a", "first", [queued])).status, PASS, "a test request the broker cancelled before it started ran nothing in the broker; the broker adds --no-run when it starts one");
  assert.equal(aa09(run("a", "first", [{ ...job("build", []), adapter: "rightkit-qa", argv: ["adapter", "rightkit-qa", "run"] }])).status, FAIL);
});

test("AA10: apps launched together must each reach the broker while the others are still going", () => {
  const a = run("heardright", "first", [job("clippy", ["h"], { submitted: 1000 })], { startMs: 0, endMs: 50_000 });
  const b = run("coderight", "first", [job("clippy", ["c"], { submitted: 2000 })], { startMs: 0, endMs: 60_000 });
  assert.equal(aa10([a, b]).status, PASS);
  const late = run("pulse", "first", [job("clippy", ["p"], { submitted: 61_000 })], { startMs: 0, endMs: 90_000 });
  assert.equal(aa10([a, b, late]).status, FAIL);
  assert.equal(aa10([a]).status, NOT_MEASURED);
  const stopped = run("coderight", "first", [], { startMs: 0, endMs: 42_000, exit: 1 });
  const h = run("heardright", "first", [job("clippy", ["h"], { submitted: 300_000 })], { startMs: 0, endMs: 900_000 });
  const p = run("pulse", "first", [job("build", ["p"], { submitted: 80_000 })], { startMs: 0, endMs: 530_000 });
  assert.equal(aa10([stopped, h, p]).status, PASS);
});

test("AA11: an overlapping second run of one app and the same kind is refused at once from OS/broker facts only (GC-A29); waiting or running fails", () => {
  const first = run("a", "twice-1", [job("clippy", ["x"], { submitted: 1000 })], { startMs: 0, endMs: 50_000 });
  const cleanRefusal = run("a", "twice-2", [], { startMs: 100, endMs: 200, exit: 1, log: "", record: { status: "blocked", endedAt: "2026-11-30T00:00:00Z" } });
  const r = aa11(first, cleanRefusal);
  assert.equal(r.status, PASS); assert.match(r.detail, /GC-A29/);
  const waited = run("a", "twice-2", [job("clippy", ["x"], { submitted: 52_000 })], { startMs: 100, endMs: 60_000, exit: 0 });
  const notRefused = aa11(first, waited);
  assert.equal(notRefused.status, FAIL); assert.match(notRefused.detail, /was not refused: it ran after waiting/);
  const silentZero = run("a", "twice-2", [], { startMs: 100, endMs: 60_000, exit: 0 });
  assert.equal(aa11(first, silentZero).status, FAIL);
  const stillRunning = run("a", "twice-2", [], { startMs: 100, endMs: 200, exit: 1, record: { status: "running" } });
  assert.equal(aa11(first, stillRunning).status, FAIL);
  const early = run("a", "twice-2", [job("clippy", ["x"], { submitted: 20_000 })], { startMs: 100, endMs: 60_000, exit: 0 });
  assert.equal(aa11(first, early).status, FAIL);
  const after = run("a", "twice-2", [], { startMs: 70_000, endMs: 90_000, exit: 0 });
  assert.equal(aa11(first, after).status, NOT_MEASURED);
  assert.equal(aa11(first, null).status, NOT_MEASURED);
});

test("AA12: a window from our process trees fails, one from another program does not, an untraceable one is not measured", () => {
  const seen = [{ pid: 10, exe: "conhost.exe", class: "ConsoleWindowClass", title: "x" }];
  assert.equal(aa12({ ok: true, samples: 100, seen }, { ours: () => true }).status, FAIL);
  assert.equal(aa12({ ok: true, samples: 100, seen }, { ours: () => false }).status, PASS);
  assert.equal(aa12({ ok: true, samples: 100, seen }, { ours: () => null }).status, NOT_MEASURED);
  assert.equal(aa12({ ok: false, samples: 0, seen: [] }, { ours: () => false }).status, NOT_MEASURED);
});

test("sidecarBoundCratesAt: reads bundle.externalBin from the commit itself, naming the nearest crate", () => {
  const files = {
    "c:Cargo.toml": '[package]\nname = "app-shell"\n',
    "c:src-tauri/tauri.conf.json": JSON.stringify({ bundle: { externalBin: ["binaries/helper"] } }),
    "c:plain/Cargo.toml": '[package]\nname = "plain"\n',
    "c:plain/tauri.conf.json": JSON.stringify({ bundle: {} }),
  };
  const run = (_repo, args) => {
    if (args[0] === "ls-tree") return ["Cargo.toml", "src-tauri/tauri.conf.json", "plain/Cargo.toml", "plain/tauri.conf.json"].join("\n");
    if (args[0] === "show") return files[args[1]] ?? "";
    throw new Error(`unexpected git ${args}`);
  };
  assert.deepEqual([...sidecarBoundCratesAt("repo", "c", run)], ["app-shell"]);
});

test("sidecarBoundCratesAt: a frontendDist alone binds a crate, in the same places and spellings as the gate's sidecarBoundCrate", () => {
  const files = {
    "apps/a/src-tauri/Cargo.toml": '[package]\nname = "a-tauri"\n',
    "apps/a/src-tauri/tauri.conf.json": JSON.stringify({ build: { frontendDist: "../dist" } }),
    "apps/b/Cargo.toml": '[package]\nname = "b-shell"\n',
    "apps/b/tauri.conf.json5": '{ bundle: { frontendDist: "dist" } }',
    "apps/c/Cargo.toml": '[package]\nname = "c-shell"\n',
    "apps/c/src-tauri/tauri.conf.json": JSON.stringify({ build: { devUrl: "http://localhost:1420" } }),
    "apps/d/Cargo.toml": '[package]\nname = "d-lib"\n',
    "apps/e/Cargo.toml": '[package]\nname = "e-array"\n',
    "apps/e/tauri.conf.json": JSON.stringify({ bundle: { frontendDist: ["a", "b"] } }),
    "apps/f/Cargo.toml": '[package]\nname = "f-empty"\n',
    "apps/f/tauri.conf.json": JSON.stringify({ build: { frontendDist: "" }, bundle: { externalBin: [] } }),
  };
  const run = (_repo, args) => {
    if (args[0] === "ls-tree") return Object.keys(files).join("\n");
    if (args[0] === "show") return files[String(args[1]).replace(/^c:/, "")] ?? "";
    throw new Error(`unexpected git ${args}`);
  };
  assert.deepEqual([...sidecarBoundCratesAt("repo", "c", run)].sort(), ["a-tauri", "b-shell", "e-array"]);
  const exists = (file) => Object.hasOwn(files, String(file).replaceAll("\\", "/"));
  const readFile = (file) => files[String(file).replaceAll("\\", "/")];
  const gateSays = Object.keys(files).filter((f) => f.endsWith("/Cargo.toml")).map((f) => path.posix.dirname(f)).filter((dir) => sidecarBoundCrate({ dir, exists, readFile }).bound).map((dir) => /name = "([^"]+)"/.exec(files[`${dir}/Cargo.toml`])[1]).sort();
  assert.deepEqual([...sidecarBoundCratesAt("repo", "c", run)].sort(), gateSays, "the judge and the gate name the same crates");
  assert.equal(tauriConfigBinds('{ build: { frontendDist: "dist" } }'), true);
  assert.equal(tauriConfigBinds('[build]\nfrontendDist = "dist"\n'), true, "the Tauri.toml spelling binds too");
  assert.equal(tauriConfigBinds('[build]\ndevUrl = "http://localhost:1420"\n'), false);
});

test("appDirOf, receiptsDirOf and the gate-ignore variable", () => {
  assert.equal(appDirOf({ name: "x" }), null);
  assert.equal(appDirOf({ name: "x", appDir: "apps/coderight-tauri" }), "apps/coderight-tauri");
  assert.equal(appDirOf({ name: "x", appDir: "apps\\coderight-tauri\\" }), "apps/coderight-tauri");
  assert.equal(appDirOf({ name: "x", appDir: "." }), null);
  for (const bad of ["../x", "/abs", "C:/abs", "a//b", "a/../b", ""]) assert.throws(() => appDirOf({ name: "x", appDir: bad }), /appDir/, bad);
  const has = (...dirs) => (p) => dirs.some((d) => path.join("M", d) === p);
  assert.equal(receiptsDirOf("M", has("build-control/receipts", "rightkit-build-control/receipts")), path.join("M", "build-control", "receipts"));
  assert.equal(receiptsDirOf("M", has("rightkit-build-control/receipts")), path.join("M", "rightkit-build-control", "receipts"));
  assert.equal(receiptsDirOf("M", has()), path.join("M", "build-control", "receipts"));
  assert.equal(IGNORE_SEALED_ENV, "RK_GATE_IGNORE_SEALED");
});

test("receiptExtras reads the rebuilt units a receipt names, and whether that list is complete", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-extras-"));
  try {
    const write = (name, attribution) => { const f = path.join(dir, name); fs.writeFileSync(f, JSON.stringify({ attribution })); return f; };
    const whole = receiptExtras(write("a.json", { rebuilt: { count: 2, packages: [{ verb: "Checking", package: "serde", version: "1.0.0" }, { verb: "Checking", package: "hr-core", version: "" }], truncated: false } }));
    assert.deepEqual(whole.rebuiltPackages, ["serde@1.0.0", "hr-core"]); assert.equal(whole.rebuiltTruncated, false); assert.equal(whole.rebuilt, 2);
    const cut = receiptExtras(write("b.json", { rebuilt: { count: 9, packages: [], truncated: true } }));
    assert.equal(cut.rebuiltTruncated, true);
    const none = receiptExtras(write("c.json", { available: false }));
    assert.equal(none.rebuiltPackages, null); assert.equal(none.rebuiltTruncated, null);
    const f = path.join(dir, "d.json"); fs.writeFileSync(f, JSON.stringify({ scheduler: { spawnedAt: "2026-12-02T04:46:46.652Z" }, timingsMs: { cargo: 2287 } }));
    assert.equal(receiptExtras(f).exited, Date.parse("2026-12-02T04:46:46.652Z") + 2287, "the process exit is its start plus its run");
    assert.ok(Number.isNaN(none.exited), "no exit time without both");
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("ownerTracer: a window is ours only when its process descends from a gate of this run or from the broker", () => {
  const t = (s) => Date.parse(`2026-11-30T00:00:${s}Z`);
  const iso = (s) => `2026-11-30T00:00:${s}Z`;
  const roots = new Map([[500, { from: t("10"), to: t("50") }], [77, { from: -Infinity, to: Infinity }]]);
  const events = [
    { id: 4688, pid: 500, ppid: 400, time: iso("10") },
    { id: 4688, pid: 600, ppid: 500, time: iso("12") },
    { id: 4688, pid: 610, ppid: 600, time: iso("13") },
    { id: 4688, pid: 700, ppid: 77, time: iso("20") },
    { id: 4688, pid: 900, ppid: 300, time: iso("21") },
  ];
  const baseline = [{ pid: 300, ppid: 4, started: "2026-11-29T08:00:00Z" }, { pid: 77, ppid: 4, started: "2026-11-29T08:00:00Z" }, { pid: 310, ppid: 300, started: "2026-11-29T09:00:00Z" }];
  const ours = ownerTracer({ events, baseline, roots, continuous: true });
  assert.equal(ours(610, t("14")), true, "grandchild of the gate");
  assert.equal(ours(700, t("21")), true, "child of the broker");
  assert.equal(ours(900, t("22")), false, "started during the run by the shell (30 Nov: Edge, opened by Adrian)");
  assert.equal(ours(310, t("22")), false, "alive before the run, child of the shell");
  assert.equal(ours(12345, t("22")), null, "in neither record: a hole, not a pass");
  const reused = ownerTracer({ events, baseline: [...baseline, { pid: 320, ppid: 500, started: "2026-11-29T09:00:00Z" }], roots, continuous: true });
  assert.equal(reused(320, t("22")), false, "its parent 500 was another process a day earlier");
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
  assert.equal(aa08(run("a", "first", [unit, e2e], base), { stage: "qualify" }).status, FAIL);
  const early = aa08(run("a", "first", [unit, e2e], { ...base, starts: [...started, { exe: "D:/m/t/release/deps/journey-0123456789abcdef.exe", at: 8000 }] }), { stage: "compile" });
  assert.equal(early.status, FAIL); assert.match(early.detail, /a stage that does not run it/);
  assert.equal(aa08(run("a", "first", [unit, e2e], { ...base, starts: [] }), { stage: "compile" }).status, FAIL);
  assert.equal(aa08(run("a", "first", [unit, e2e], { ...base, imageNow: null }), { stage: "compile" }).status, NOT_MEASURED);
  const cancelled = aa08(run("a", "first", [unit, e2e, job("test", ["win"], { started: NaN, spawned: NaN, status: "CANCELLED" })], base), { stage: "compile" });
  assert.equal(cancelled.status, FAIL, "a test build the broker never started built no tests");
  assert.match(cancelled.detail, /never started \(CANCELLED\): the broker built none of its tests/);
  assert.doesNotMatch(cancelled.detail, /the broker ran the tests/);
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

test("AA14: the whole wall clock is judged only against configured limits; a null, missing or invalid limit is not measured and a gate forecast never substitutes", () => {
  const r = run("coderight", "first", [], { durationMs: 2_700_000 });
  assert.equal(aa14([r], { limitsMs: { coderight: { first: 600_000 } } }).status, FAIL, "45 minutes against a 10 minute limit fails: broker time is not subtracted");
  assert.match(aa14([r], { limitsMs: { coderight: { first: 600_000 } } }).detail, /coderight first.*2700000 ms.*600000 ms/);
  assert.equal(aa14([r], { limitsMs: { coderight: { first: 3_000_000 } } }).status, PASS);
  assert.equal(aa14([r], { limitsMs: {} }).status, NOT_MEASURED);
  assert.equal(aa14([r], {}).status, NOT_MEASURED);
  const forecastLog = "rightkit-gate: expected: check~300000ms compile~1800000ms package~600000ms\nrightkit-gate: [check] OVERRUN at end: 72s past expected\n";
  const hrNull = { first: null, repeat: null, next: null, "twice-1": null, "twice-2": null };
  const hrRuns = ["first", "repeat", "next", "twice-1", "twice-2"].map((p) => run("heardright", p, [], { durationMs: 400_000, log: forecastLog }));
  const nulls = aa14(hrRuns, { limitsMs: { heardright: hrNull } });
  assert.equal(nulls.status, NOT_MEASURED, "a gate forecast never replaces a null limit");
  assert.match(nulls.detail, /heardright twice-1/); assert.match(nulls.detail, /heardright twice-2/);
  const allSet = { first: 600_000, repeat: 600_000, next: 600_000, "twice-1": 600_000, "twice-2": 600_000 };
  assert.equal(aa14(hrRuns, { limitsMs: { heardright: allSet } }).status, PASS);
  assert.equal(aa14(hrRuns, { limitsMs: { heardright: { ...allSet, "twice-2": null } } }).status, NOT_MEASURED);
  assert.equal(aa14(hrRuns, { limitsMs: { heardright: { ...allSet, "twice-2": 0 } } }).status, NOT_MEASURED);
  assert.equal(aa14(hrRuns, { limitsMs: { heardright: { ...allSet, "twice-2": "600000" } } }).status, NOT_MEASURED);
  const slow = hrRuns.map((x) => (x.phase === "twice-2" ? { ...x, durationMs: 700_000 } : x));
  const failed = aa14(slow, { limitsMs: { heardright: allSet } });
  assert.equal(failed.status, FAIL); assert.match(failed.detail, /heardright twice-2.*700000 ms.*600000 ms/);
  assert.equal(aa14(hrRuns.slice(0, 4), { limitsMs: { heardright: allSet } }).status, NOT_MEASURED, "a limit with no run is not measured");
  assert.equal(aa14(hrRuns.map((x) => (x.phase === "next" ? { ...x, durationMs: undefined } : x)), { limitsMs: { heardright: allSet } }).status, NOT_MEASURED);
});

test("AA15: processor use above the cap for more than the allowed share of samples fails", () => {
  const calm = { samples: Array.from({ length: 100 }, (_, i) => (i < 3 ? 95 : 70)) };
  const hot = { samples: Array.from({ length: 100 }, (_, i) => (i < 40 ? 99 : 70)) };
  const cfg = { capPercent: 80, tolerancePercent: 5, overShare: 0.05 };
  const active = [run("a", "first", [job("clippy", ["x"])])];
  assert.equal(aa15(calm, cfg, active).status, PASS); assert.equal(aa15(hot, cfg, active).status, FAIL); assert.equal(aa15({ samples: [1, 2] }, cfg, active).status, NOT_MEASURED);
  const idle = [run("a", "first", []), run("a", "next", [])];
  assert.equal(aa15(calm, cfg, idle).status, NOT_MEASURED, "no broker jobs: an idle host cannot prove the cap");
  assert.match(aa15(calm, cfg, idle).detail, /no broker work ran during CPU sampling/);
  assert.equal(aa15(hot, cfg, idle).status, NOT_MEASURED);
  assert.equal(aa15(calm, cfg).status, NOT_MEASURED, "no runs passed");
  assert.equal(aa15(calm, cfg, [run("a", "first", []), run("a", "next", [job("clippy", ["x"])])]).status, PASS, "jobs in any judged run count");
});

test("AA16: Class A starts ready independent work in parallel whenever an eligible lane is free", () => {
  const prog = (exe, at, end, args = []) => ({ program: exe, exe, args, cwd: SNAP, at, end, pid: at + 10, ppid: 1, argsKnown: true, ambiguous: false });
  const parallel = run("a", "first", [], { lanes: 4, processGaps: [], starts: [prog("C:/t/oxlint.exe", 100, 3000), prog("C:/t/rustfmt.exe", 200, 1500, ["--check", "a.rs"])] });
  assert.equal(aa16(parallel).status, PASS);
  const serial = run("a", "first", [], { lanes: 4, processGaps: [], starts: [prog("C:/t/oxlint.exe", 100, 3100), prog("C:/t/rustfmt.exe", 3500, 4500, ["--check", "a.rs"])] });
  assert.equal(aa16(serial).status, FAIL);
  assert.equal(aa16(run("a", "first", [], { lanes: null })).status, NOT_MEASURED);
});

test("AA17: forecast is written before lookup, and an unexpected miss stops before broker dispatch with RK_CACHE_DIVERGENCE", () => {
  const probe = {
    row: "license",
    run: run("a", "cache-tamper", [], {
      exit: 1,
      processGaps: [],
      decisions: [{ stage: "class-a", forecast: [{ id: "license", expected: "hit" }] }],
      log: 'rightkit-gate: RK_CACHE_DIVERGENCE {"id":"license","expected":"hit","actual":"run","reason":"cache entry missing"}',
    }),
  };
  assert.equal(aa17(probe).status, PASS);
  assert.equal(aa17({ row: "license", run: { ...probe.run, exit: 0 } }).status, FAIL);
  assert.equal(aa17({ row: "license", run: { ...probe.run, jobs: [job("clippy", ["x"])] } }).status, FAIL);
  assert.equal(aa17({ row: "license", run: { ...probe.run, log: "failed without marker" } }).status, FAIL);
  assert.equal(aa17({ row: "license", run: { ...probe.run, decisions: [] } }).status, FAIL);
  assert.equal(aa17(null).status, NOT_MEASURED);
});

test("AA18: duplicate OS process starts with same (program, args, cwd) and duplicate broker commands fail; probes & distinct cwds pass", () => {
  const s = (program, args, cwd, pid = 10) => ({ program, exe: program, args, cwd, pid, ppid: 1, at: pid, end: pid + 5, argsKnown: true, ambiguous: false });
  const ok = run("a", "first", [job("clippy", ["x"], { ws: "ws1" })], {
    rootPid: 1, processGaps: [],
    starts: [s("C:/t/cargo.exe", ["metadata", "--no-deps"], `${SNAP}/ws1`, 10), s("C:/t/cargo.exe", ["metadata", "--no-deps"], `${SNAP}/ws2`, 11), s("C:/t/rustc.exe", ["-vV"], `${SNAP}`, 12), s("C:/t/rustc.exe", ["-vV"], `${SNAP}`, 13)],
  });
  assert.equal(aa18(ok).status, PASS);
  const dupProc = run("a", "first", [], { rootPid: 1, processGaps: [], starts: [s("C:/t/rustfmt.exe", ["--check", "a.rs"], SNAP, 10), s("C:/t/rustfmt.exe", ["--check", "a.rs"], SNAP, 11)] });
  assert.equal(aa18(dupProc).status, FAIL);
  const dupBroker = run("a", "first", [job("clippy", ["x"]), job("clippy", ["x"])], { rootPid: 1, processGaps: [], starts: [] });
  assert.equal(aa18(dupBroker).status, FAIL);
});

test("AA19: killed run leaves no live children; next ordinary run recovers cleanly and exits 0", () => {
  const baseOpts = { rootAlive: false, locksKnown: true, locksAfter: [], snapshot: SNAP, processGaps: [] };
  const killed = run("a", "kill-killed", [], { ...baseOpts, exit: 1, killed: true, starts: [{ program: "C:/t/cargo.exe", exe: "C:/t/cargo.exe", at: 1, end: 5 }] });
  const after = run("a", "kill-after", [], { ...baseOpts, exit: 0, killed: false, starts: [] });
  assert.equal(aa19({ killed, after }).status, PASS);
  assert.equal(aa19({ killed: { ...killed, killed: false }, after }).status, FAIL);
  assert.equal(aa19({ killed, after: { ...after, exit: 1 } }).status, FAIL);
  assert.equal(aa19({ killed, after: { ...after, locksAfter: [`${SNAP}.lock`] } }).status, FAIL);
  assert.equal(aa19({ killed: { ...killed, starts: [{ program: "C:/t/cargo.exe", exe: "C:/t/cargo.exe", at: 1, end: null }] }, after }).status, FAIL);
  assert.equal(aa19(null).status, NOT_MEASURED);
});

test("AA20: callers check passes when acceptance-callers verdict passes", () => {
  assert.equal(aa20({ verdict: PASS, why: "6 callers ok" }).status, PASS);
  assert.equal(aa20({ verdict: FAIL, why: "caller ci exited 3" }).status, FAIL);
  assert.equal(aa20(null).status, NOT_MEASURED);
});

test("AA21: cross-gate cache reuse reruns 0 Class A rows and 0 Class B broker jobs", () => {
  const ok = run("a", "cross-gate", [], { exit: 0, processGaps: [], differentGate: true, alteredPkgConfig: true, starts: [], cacheWritten: [] });
  assert.equal(aa21(ok).status, PASS);
  assert.equal(aa21({ ...ok, jobs: [job("clippy", ["x"])] }).status, FAIL);
  assert.equal(aa21({ ...ok, starts: [{ program: "C:/t/rustfmt.exe", args: ["--check", "a.rs"] }] }).status, FAIL);
  assert.equal(aa21({ ...ok, differentGate: false }).status, FAIL);
  assert.equal(aa21({ ...ok, alteredPkgConfig: false }).status, FAIL);
  assert.equal(aa21(null).status, NOT_MEASURED);
});

test("worst: a fail beats not measured beats pass", () => {
  assert.equal(worst([{ status: PASS, detail: "a" }, { status: NOT_MEASURED, detail: "b" }]).status, NOT_MEASURED);
  assert.equal(worst([{ status: PASS, detail: "a" }, { status: NOT_MEASURED, detail: "b" }, { status: FAIL, detail: "c" }]).status, FAIL);
});

test("judge: accepted only when every line passes; an unmeasured line is not a pass", () => {
  const mk = (app, phase, jobs = []) => run(app, phase, jobs, { lanes: 4, processGaps: [], rootAlive: false, locksKnown: true, locksAfter: [], snapshot: SNAP });
  const phases = { first: [mk("heardright", "first"), mk("coderight", "first")], repeat: [mk("heardright", "repeat")], next: [], twice: null };
  const v = judge({ phases, cfg: { limits: { gapMs: 2000 }, limitsMs: {}, cpu: { capPercent: 80, tolerancePercent: 5, overShare: 0.05 } }, host: { hostTarget: HOST, windows: null, cpu: null, ours: () => false, touchedOf: () => new Set(), workspaceOf: () => () => null } });
  assert.equal(v.accepted, false);
  assert.deepEqual(Object.keys(v.lines), [...LINE_IDS]);
  assert.equal(v.lines.AA11.status, NOT_MEASURED); assert.equal(v.lines.AA12.status, NOT_MEASURED); assert.equal(v.lines.AA06.status, PASS);
  assert.equal(v.lines.AA17.status, NOT_MEASURED); assert.equal(v.lines.AA19.status, NOT_MEASURED); assert.equal(v.lines.AA20.status, NOT_MEASURED); assert.equal(v.lines.AA21.status, NOT_MEASURED);
});
