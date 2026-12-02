// GC-A35 / GC-A33: a unit's cargo steps reach the broker together, so the broker always holds the next job while the gate reads
// one's output. The asynchronous seam call files and judges exactly like the synchronous one.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { classAVerdict, writeClassAVerdict } from "./gate-seam.mjs";
import { readLedgerDir } from "./cargo-ledger.mjs";
import { installStageCarrier, runStageCargo, runStageCargoAsync } from "./stage-seam.mjs";
import { cargoSeamCarried, runCargoAsync } from "./managed-cargo.mjs";
import { submitCargoStepsAhead } from "./local-publish.mjs";

const commit = "a".repeat(40); const tree = "b".repeat(40);
const tmp = () => fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), "rk-submit-ahead-")));
const proc = { reap: { status: "REAPED", reaped: true, escalated: false }, processOwnership: { pid: 1 }, startedAt: "2026-12-03T00:00:00.000Z" }; // what a reaped job's receipt carries
const receiptFor = (dir, { jobId, argv, workspace, classA }) => {
  const f = path.join(dir, `${jobId}.json`);
  const terminalAt = "2026-12-03T00:00:01.000Z";
  fs.writeFileSync(f, JSON.stringify({ id: jobId, status: "SUCCEEDED", terminalAt, ...proc, gate: { commit, tree, snapshot: "/snap", classA, snapshotUnchanged: true }, provenance: { payload: { jobId, terminalAt, startedAt: proc.startedAt, descendants: { status: "tree-contained" }, request: { kind: "cargo", adapter: null, requestedArgv: argv, workspace } } } }));
  return f;
};
const resultLine = (o) => `rustright-result ${JSON.stringify({ exit: 0, signal: null, receiptPersisted: true, ...o })}\n`;

function rig() {
  const data = tmp(); const repoKey = "0123456789abcdef";
  const snapshot = path.join(data, "snapshots", repoKey); const checkout = path.join(data, "checkout");
  for (const root of [snapshot, checkout]) { fs.mkdirSync(path.join(root, "crates", "x"), { recursive: true }); fs.writeFileSync(path.join(root, "Cargo.toml"), "[workspace]\nmembers = [\"crates/x\"]\n"); fs.writeFileSync(path.join(root, "crates", "x", "Cargo.toml"), "[package]\nname = \"x\"\nversion = \"0.1.0\"\n"); }
  const rootVerdict = writeClassAVerdict(path.join(data, "class-a-verdicts"), classAVerdict({ commit, tree, repoKey, workspace: ".", scans: [{ id: "a", status: "pass" }], scope: "full" }));
  const base = path.join(data, "carrier"); fs.mkdirSync(base);
  const installed = installStageCarrier({ base, snapshotRoot: snapshot, checkoutDirs: { ".": checkout }, section: { client: "/opt/rustright" } });
  const map = JSON.parse(fs.readFileSync(installed.mapFile, "utf8"));
  const env = { PATH: "/usr/bin", RUSTRIGHT_GATE_COMMIT: commit, RUSTRIGHT_CLASS_A: rootVerdict, ...installed.env };
  return { data, snapshot, map, env, ledgerDir: installed.ledgerDir, cwd: path.join(snapshot, "crates", "x") };
}

// A broker client the test answers by hand: each call stays in flight until release(i) is called.
function heldClient(data) {
  const calls = []; let n = 0;
  const spawnAsync = (cmd, argv, opts) => new Promise((resolve) => {
    const jobId = `job-${(n += 1)}`;
    calls.push({ cmd, argv, opts, release: () => {
      const receipt = receiptFor(data, { jobId, argv: argv.slice(1), workspace: opts.cwd, classA: opts.env.RUSTRIGHT_CLASS_A });
      resolve({ status: 0, signal: null, stdout: `${jobId} output\n`, stderr: resultLine({ requestId: jobId, outputDir: path.join(data, "out"), receipt }) });
    } });
  });
  return { calls, spawnAsync };
}

test("1. two asynchronous seam calls are both at the broker before either returns; each is filed pending first and verified after", async () => {
  const { data, map, env, ledgerDir, cwd } = rig();
  const client = heldClient(data);
  const noSync = () => { throw new Error("a capturing seam call must not block on spawnSync"); };
  const first = runStageCargoAsync(["test", "-p", "x"], { cwd, env }, { map, spawn: noSync, spawnAsync: client.spawnAsync, err: () => {} });
  const second = runStageCargoAsync(["clippy", "-p", "x"], { cwd, env }, { map, spawn: noSync, spawnAsync: client.spawnAsync, err: () => {} });
  await new Promise((r) => setImmediate(r));
  assert.equal(client.calls.length, 2, "both calls were sent before either returned");
  assert.deepEqual(client.calls.map((c) => c.argv.slice(0, 2)), [["cargo", "test"], ["cargo", "clippy"]]);
  const pending = readLedgerDir(ledgerDir).entries.filter((e) => e.mode === "seam" && e.settled === false);
  assert.equal(pending.length, 2, "both are filed unsettled before they return");
  client.calls[1].release(); client.calls[0].release();
  const [a, b] = await Promise.all([first, second]);
  assert.equal(a.status, 0, JSON.stringify(a.refusal ?? null)); assert.equal(b.status, 0, JSON.stringify(b.refusal ?? null));
  assert.equal(a.stdout, "job-1 output\n"); assert.equal(b.stdout, "job-2 output\n");
  const rows = readLedgerDir(ledgerDir).entries;
  assert.equal(rows.length, 2); assert.ok(rows.every((e) => e.status === "verified" && e.settled === true), JSON.stringify(rows));
});

test("2. the asynchronous call judges like the synchronous one: a refused argument is refused before sending, a failed result fails", async () => {
  const { data, map, env, cwd } = rig();
  const client = heldClient(data);
  const refusedAsync = await runStageCargoAsync(["build", "--target-dir", "/x"], { cwd, env }, { map, spawnAsync: client.spawnAsync, err: () => {} });
  const refusedSync = runStageCargo(["build", "--target-dir", "/x"], { cwd, env }, { map, spawn: () => { throw new Error("not sent"); }, err: () => {} });
  assert.equal(client.calls.length, 0, "nothing was sent");
  assert.equal(refusedAsync.status, refusedSync.status); assert.equal(refusedAsync.refusal.code, refusedSync.refusal.code);
  const failing = runStageCargoAsync(["check", "-p", "x"], { cwd, env }, { map, spawnAsync: async () => ({ status: 101, signal: null, stdout: "", stderr: "error: boom\n" }), err: () => {} });
  const r = await failing;
  assert.notEqual(r.status, 0, "a call with no result line does not pass");
});

test("3. runCargoAsync takes the asynchronous seam on a broker host's snapshot stage and keeps non-compiling reads synchronous", async () => {
  const { data, env, cwd } = rig();
  assert.equal(cargoSeamCarried(env, "win32"), true);
  assert.equal(cargoSeamCarried({ PATH: "/usr/bin" }, "win32"), false);
  const client = heldClient(data);
  const syncCalls = [];
  const spawn = (cmd, args) => { syncCalls.push([cmd, ...args]); return { status: 0, signal: null, stdout: "{}", stderr: "" }; };
  const pending = runCargoAsync(["test", "-p", "x"], { cwd, env }, { platform: "win32", spawn, spawnAsync: client.spawnAsync });
  await new Promise((r) => setImmediate(r));
  assert.equal(client.calls.length, 1, "the compile went out asynchronously"); assert.equal(syncCalls.length, 0);
  client.calls[0].release();
  assert.equal((await pending).status, 0);
  await runCargoAsync(["metadata", "--format-version", "1"], { cwd, env }, { platform: "win32", spawn, spawnAsync: client.spawnAsync });
  assert.equal(syncCalls.length, 1, "a non-compiling read stays a direct synchronous call"); assert.equal(client.calls.length, 1);
});

test("4. submitCargoStepsAhead starts every cargo step in plan order, skips local steps, and never leaves a rejection unhandled", async () => {
  const started = []; const unhandled = [];
  const onUnhandled = (reason) => unhandled.push(reason);
  process.on("unhandledRejection", onUnhandled);
  try {
    const steps = [{ command: "cargo", args: ["fmt"] }, { command: "pnpm", args: ["test"] }, { command: "cargo", args: ["test"] }, { command: "cargo", args: ["clippy"] }];
    const submitted = submitCargoStepsAhead(steps, (step) => {
      started.push(step.args[0]);
      if (step.args[0] === "clippy") return Promise.reject(new Error("clippy failed"));
      if (step.args[0] === "test") throw new Error("could not start");
      return Promise.resolve({ status: 0 });
    });
    assert.deepEqual([...submitted.keys()], [0, 2, 3], "cargo steps only, by plan index");
    assert.deepEqual(started, ["fmt", "test", "clippy"], "all started at once, in plan order");
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(unhandled.length, 0, "no unhandled rejection while earlier steps are read");
    assert.equal((await submitted.get(0)).status, 0);
    await assert.rejects(submitted.get(2), /could not start/);
    await assert.rejects(submitted.get(3), /clippy failed/);
  } finally { process.off("unhandledRejection", onUnhandled); }
});
