import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { BROKER_CODE, CLASS_A_ENV, CLASS_A_VERDICT_SCHEMA, GATE_COMMIT_ENV, brokerVerdict, classAVerdict, judgeSeamOutcome, normalizeWorkspace, parseIdentity, parseResultLine, processIdentity, readSeamReceipt, samePath, seamEnv, snapshotLockBody, verdictFileName, verdictForRun, writeClassAVerdict } from "./gate-seam.mjs";
import { classifyToolDeath } from "./gate-seam.mjs";
import { SNAPSHOT_STATUS_SCHEMA, snapshotStatusAllowsReclaim, snapshotStatusMessage, snapshotStatusSync } from "./gate-seam.mjs";
import { spawn, spawnSync } from "node:child_process";
import { RECLAIM_QUERY_MS, snapshotReclaimJudge } from "./seam-broker.mjs";
import { acquireSnapshotLock } from "./snapshot.mjs";

const sockDir = () => fs.mkdtempSync(path.join(os.tmpdir(), "rk-"));
const sockAt = (dir, name) => { const p = path.join(dir, name); assert.ok(process.platform === "win32" || Buffer.byteLength(p) <= 96, `socket path is ${Buffer.byteLength(p)} bytes (limit 104, and tests append up to 8): ${p}`); return p; };

const listening = async (sock, child, name) => {
  const until = Date.now() + 60_000; let said = ""; child.stderr?.on("data", (d) => { said += d; });
  while (!fs.existsSync(sock) && child.exitCode === null && child.signalCode === null && Date.now() < until) await new Promise((r) => setTimeout(r, 50));
  assert.ok(fs.existsSync(sock), `${name} did not listen at ${sock} (${child.exitCode === null && child.signalCode === null ? "still starting after 60 s" : `it ended: exit ${child.exitCode}, signal ${child.signalCode}`}; it said: ${said.trim().slice(0, 600) || "nothing"})`);
};
const queryByHand = (sock, message, timeoutMs) => { const r = spawnSync(process.execPath, ["-e", `const net=require("node:net");const [e,m,t]=process.argv.slice(1);const c=net.connect({path:e});const k=setTimeout(()=>{console.error("deadline");process.exit(3)},Number(t));let b="";c.on("connect",()=>{console.error("connected");c.write(m+"\\n")});c.on("data",(d)=>{b+=d;console.error("data "+JSON.stringify(String(d)).slice(0,200))});c.on("error",(x)=>{console.error("error "+x.code+" "+x.message);process.exit(2)});c.on("close",()=>{console.error("closed");clearTimeout(k);process.exit(4)});`, sock, JSON.stringify(message), String(timeoutMs)], { encoding: "utf8" }); return `exit ${r.status}, signal ${r.signal}, said: ${String(r.stderr ?? "").trim().slice(0, 600) || "nothing"}${r.error ? `, spawn error ${r.error.message}` : ""}`; };

test("only an exact SNAPSHOT_STATUS echo with state IDLE proves a dead holder's snapshot idle; the query crosses a real socket", async () => {
  const owner = { pid: 4242, identity: "darwin:4242:Sun Nov  9 10:00:00 2026", commit: "a".repeat(40), token: "t-1" };
  const snapshot = "/Volumes/D/.rightkit-managed/snapshots/abc";
  const message = snapshotStatusMessage({ protocol: "rustright.build-control.client.v2", runtime: { id: "r" }, snapshot, owner });
  assert.equal(message.type, "SNAPSHOT_STATUS"); assert.deepEqual(message.owner, owner);
  const idle = { type: "SNAPSHOT_STATUS", schema: SNAPSHOT_STATUS_SCHEMA, snapshot, owner, state: "IDLE", reasons: [] };
  assert.equal(snapshotStatusAllowsReclaim(idle, { snapshot, owner }), true);
  assert.equal(snapshotStatusAllowsReclaim({ ...idle, state: "BUSY" }, { snapshot, owner }), false);
  assert.equal(snapshotStatusAllowsReclaim({ ...idle, state: "UNKNOWN" }, { snapshot, owner }), false);
  assert.equal(snapshotStatusAllowsReclaim({ ...idle, owner: { ...owner, token: "t-2" } }, { snapshot, owner }), false);
  assert.equal(snapshotStatusAllowsReclaim({ ...idle, snapshot: `${snapshot}2` }, { snapshot, owner }), false);
  assert.equal(snapshotStatusAllowsReclaim({ ...idle, schema: "rustright.snapshot-status/0" }, { snapshot, owner }), false);
  assert.equal(snapshotStatusAllowsReclaim(null, { snapshot, owner }), false);
  if (process.platform === "win32") return;
  const dir = sockDir(); const sock = sockAt(dir, "b"); const seenFile = path.join(dir, "seen.json");
  const serverScript = `const net=require("node:net"),fs=require("node:fs");const [sock,seen,reply]=process.argv.slice(1);net.createServer((c)=>{c.write(JSON.stringify({type:"HANDSHAKE",runtime:{},capabilities:[]})+"\\n");c.on("data",(d)=>{fs.writeFileSync(seen,String(d));c.write(JSON.stringify({type:"NOTE",text:"unrelated"})+"\\n"+reply+"\\n");});}).listen(sock);`;
  const server = spawn(process.execPath, ["-e", serverScript, sock, seenFile, JSON.stringify(idle)], { stdio: "ignore" });
  try {
    await listening(sock, server, "the fake broker");
    const reply = snapshotStatusSync({ endpoint: sock, message, timeoutMs: 5000 });
    assert.deepEqual(reply, idle);
    const seen = JSON.parse(fs.readFileSync(seenFile, "utf8").trim());
    assert.equal(seen.type, "SNAPSHOT_STATUS"); assert.deepEqual(seen.owner, owner);
    assert.equal(snapshotStatusSync({ endpoint: `${sock}.missing`, message, timeoutMs: 2000 }), null, "no broker: no proof");
    const clientDir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-seam-client-")); const client = path.join(clientDir, "rustright");
    fs.writeFileSync(client, "#!/bin/sh\n", { mode: 0o755 });
    fs.writeFileSync(path.join(clientDir, "runtime-manifest.json"), JSON.stringify({ schema: "rustright.build-control.runtime.v2", version: "0.1.1", clientDigest: "a".repeat(64), brokerDigest: "b".repeat(64) }));
    const o = { platform: process.platform, env: {}, readFile: (f) => fs.readFileSync(f, "utf8"), realpath: (p) => p, lstat: fs.lstatSync, uid: process.getuid?.() ?? null, discoverEndpoint: () => sock };
    const judge = snapshotReclaimJudge({ o, client, snapshotPath: snapshot });
    assert.equal(judge(owner), true, "the door's judge reclaims on the broker's IDLE echo");
    const asked = [];
    const slowJudge = snapshotReclaimJudge({ o, client, snapshotPath: snapshot, query: (args) => { asked.push(args); return snapshotStatusSync(args); } });
    assert.equal(slowJudge(owner), true);
    assert.equal(RECLAIM_QUERY_MS, 60_000);
    assert.equal(asked[0]?.timeoutMs, RECLAIM_QUERY_MS, "the judge's query carries the bounded reclaim deadline");
    assert.equal(judge({ ...owner, token: "t-2" }), false, "another token is not this owner");
    assert.equal(snapshotReclaimJudge({ o, client: null, snapshotPath: snapshot })(owner), false, "no client: no proof");
    assert.equal(snapshotReclaimJudge({ o: { ...o, discoverEndpoint: () => `${sock}.missing` }, client, snapshotPath: snapshot })(owner), false, "no broker: no proof");
    const rejectSock = sockAt(dir, "r");
    const rejecting = spawn(process.execPath, ["-e", `const net=require("node:net");net.createServer((c)=>{c.write(JSON.stringify({type:"HANDSHAKE"})+"\\n");c.on("data",()=>c.write(JSON.stringify({type:"RESULT",exitCode:125,status:"REJECTED",error:"unknown request type",code:"RK_UNKNOWN_REQUEST"})+"\\n"));}).listen(process.argv[1]);`, rejectSock], { stdio: ["ignore", "ignore", "pipe"] });
    try {
      await listening(rejectSock, rejecting, "the rejecting fake broker");
      const rejected = snapshotStatusSync({ endpoint: rejectSock, message, timeoutMs: 5000 });
      assert.equal(rejected?.status, "REJECTED", `the refusal frame is returned as the answer (got ${JSON.stringify(rejected)}${rejected ? "" : `; the same query by hand: ${queryByHand(rejectSock, message, 5000)}`})`);
      assert.equal(snapshotStatusAllowsReclaim(rejected, { snapshot, owner }), false);
      assert.equal(snapshotReclaimJudge({ o: { ...o, discoverEndpoint: () => rejectSock }, client, snapshotPath: snapshot })(owner), false, "a rejected query is no proof");
    } finally { rejecting.kill(); }
    const silentSock = sockAt(dir, "s");
    const silent = spawn(process.execPath, ["-e", `const net=require("node:net");net.createServer((c)=>{c.write(JSON.stringify({type:"HANDSHAKE"})+"\\n");}).listen(process.argv[1]);`, silentSock], { stdio: "ignore" });
    try {
      await listening(silentSock, silent, "the silent fake broker");
      assert.equal(snapshotStatusSync({ endpoint: silentSock, message, timeoutMs: 1500 }), null, "HANDSHAKE alone is not an answer");
    } finally { silent.kill(); }
  } finally { server.kill(); }
});

test("a stage child's adapter runs through the seam when its environment carries the two variables, judged like a cargo row", async () => {
  const { runSeamAdapter, seamEnvPresent } = await import("./seam-broker.mjs");
  const dir = tmp(); const receiptFile = path.join(dir, "r.json");
  fs.writeFileSync(receiptFile, JSON.stringify(receiptOf({ commit, tree, snapshot: "/snap", classA: "/v/class-a.json", snapshotUnchanged: true }, { jobId: "a1", argv: ["run", "build"], workspace: "/snap/app", adapter: "rightkit-pnpm", extra: { testExecutables: null } })));
  const env = { PATH: "/usr/bin", RUSTRIGHT_GATE_COMMIT: commit, RUSTRIGHT_CLASS_A: "/v/class-a.json" };
  assert.equal(seamEnvPresent(env), true); assert.equal(seamEnvPresent({ RUSTRIGHT_GATE_COMMIT: commit }), false);
  const calls = [];
  const spawnSync = (cmd, args, opts) => { calls.push({ cmd, args, cwd: opts.cwd }); return { status: 0, signal: null, stdout: "built\n", stderr: `rustright-result ${JSON.stringify({ requestId: "a1", exit: 0, signal: null, outputDir: "/t/out", receipt: receiptFile, receiptPersisted: true })}\n` }; };
  const ok = runSeamAdapter("rightkit-pnpm", ["run", "build"], { cwd: "/snap/app", env, client: "/opt/rustright", spawnSync });
  assert.deepEqual(calls[0], { cmd: "/opt/rustright", args: ["run", "rightkit-pnpm", "--", "run", "build"], cwd: "/snap/app" });
  assert.equal(ok.status, 0); assert.equal(ok.requestId, "a1"); assert.equal(ok.outputDir, "/t/out"); assert.equal(ok.refusal, undefined);
  const refusedSpawn = () => ({ status: 125, signal: null, stdout: "", stderr: `rustright-result ${JSON.stringify({ requestId: null, exit: 125, signal: null, outputDir: null, receipt: null, receiptPersisted: false, code: "RK_GATE_ADMISSION", message: "no verdict" })}\n` });
  const refused = runSeamAdapter("rightkit-node", ["x.mjs"], { cwd: "/snap/app", env, spawnSync: refusedSpawn });
  assert.equal(refused.status, 125); assert.equal(refused.refusal.code, "RK_GATE_ADMISSION"); assert.equal(refused.outputDir, undefined);
  assert.throws(() => runSeamAdapter("rightkit-qa", [], { env: { PATH: "/usr/bin" }, spawnSync }), /carries no seam/);
  assert.throws(() => runSeamAdapter("Bad Adapter", [], { env, spawnSync }), /not an adapter id/);
});

test("a stage child's seam call is filed in the stage ledger and judged by the parent: a failed judge is never status 0 and never a clean ledger (caller path, stage-seam.mjs)", async () => {
  const { runStageAdapter } = await import("./stage-seam.mjs");
  const { readLedger, UNSCOPED } = await import("./cargo-ledger.mjs");
  const dir = tmp(); const ledgerDir = path.join(dir, "ledger"); const receiptFile = path.join(dir, "r.json");
  const mine = { jobId: "q1", argv: ["run", "build"], workspace: "/snap/app", adapter: "rightkit-pnpm" };
  fs.writeFileSync(receiptFile, JSON.stringify(receiptOf({ commit, tree, snapshot: "/snap", classA: "/v/class-a.json", snapshotUnchanged: true }, mine)));
  const badReceipt = path.join(dir, "bad.json");
  fs.writeFileSync(badReceipt, JSON.stringify(receiptOf({ commit, tree, snapshot: "/snap", classA: "/v/class-a.json", snapshotUnchanged: false }, mine)));
  const otherCommand = path.join(dir, "other.json");
  fs.writeFileSync(otherCommand, JSON.stringify(receiptOf({ commit, tree, snapshot: "/snap", classA: "/v/class-a.json", snapshotUnchanged: true }, { ...mine, argv: ["run", "evil"] })));
  const otherDir = path.join(dir, "otherdir.json");
  fs.writeFileSync(otherDir, JSON.stringify(receiptOf({ commit, tree, snapshot: "/snap", classA: "/v/class-a.json", snapshotUnchanged: true }, { ...mine, workspace: "/snap/other" })));
  const otherJob = path.join(dir, "otherjob.json");
  fs.writeFileSync(otherJob, JSON.stringify(receiptOf({ commit, tree, snapshot: "/snap", classA: "/v/class-a.json", snapshotUnchanged: true }, { ...mine, jobId: "someone-else" })));
  const noRequest = path.join(dir, "norequest.json");
  fs.writeFileSync(noRequest, JSON.stringify({ gate: { commit, tree, snapshot: "/snap", classA: "/v/class-a.json", snapshotUnchanged: true } }));
  const env = { PATH: "/usr/bin", RUSTRIGHT_GATE_COMMIT: commit, RUSTRIGHT_CLASS_A: "/v/class-a.json" };
  const map = { ledgerDir, broker: { client: "/opt/rustright" } };
  const line = (o) => `rustright-result ${JSON.stringify({ requestId: "q1", exit: 0, signal: null, outputDir: "/t/out", receiptPersisted: true, ...o })}\n`;
  const run = (stderr, status = 0) => runStageAdapter("rightkit-pnpm", ["run", "build"], { cwd: "/snap/app", env }, { map, spawn: () => ({ status, signal: null, stdout: "", stderr }) });
  const ledger = () => readLedger(ledgerDir, UNSCOPED);
  const ok = run(line({ receipt: receiptFile }));
  assert.equal(ok.status, 0); assert.equal(ok.outputDir, "/t/out");
  assert.equal(ledger().problems.length, 0); assert.deepEqual(ledger().entries.map((e) => [e.mode, e.status, e.settled]), [["seam", "verified", true]]);
  const changed = run(line({ receipt: badReceipt }));
  assert.notEqual(changed.status, 0); assert.equal(changed.refusal.code, "RK_SNAPSHOT_CHANGED");
  assert.ok(ledger().problems.some((p) => /was failed/.test(p)), "the parent's finish sees a failed seam call");
  for (const [file, why] of [[otherCommand, /requestedArgv/], [otherDir, /workspace/], [otherJob, /jobId/], [noRequest, /names no admitted request/]]) {
    const r = run(line({ receipt: file }));
    assert.notEqual(r.status, 0, `status for ${path.basename(file)}`); assert.equal(r.refusal.code, "RECEIPT_MISMATCH"); assert.match(r.refusal.message, why);
  }
  const none = run("nothing printed\n");
  assert.notEqual(none.status, 0); assert.equal(none.refusal.code, "NO_RESULT_LINE");
  const unsettled = () => ledger().entries.filter((e) => e.mode === "seam" && e.settled !== true).length;
  assert.equal(unsettled(), 3);
  run(`rustright-result ${JSON.stringify({ requestId: "owned", exit: 125, signal: null, outputDir: null, receipt: null, receiptPersisted: false, code: "RK_CLIENT_ERROR", message: "lost" })}\n`, 125);
  assert.equal(unsettled(), 4);
  const refused = run(`rustright-result ${JSON.stringify({ requestId: null, exit: 125, signal: null, outputDir: null, receipt: null, receiptPersisted: false, code: "RK_GATE_ADMISSION", message: "no verdict" })}\n`, 125);
  assert.equal(refused.status, 125); assert.equal(unsettled(), 4);
  assert.ok(ledger().problems.some((p) => /was refused/.test(p)));
});

test("the direct read wrapper passes a seam compile (RUSTRIGHT_GATE_COMMIT set) through to the client untouched and still refuses a bare compile in the snapshot", async () => {
  const { directReadSpawn } = await import("./snapshot-metadata.mjs");
  const snapshotRoot = fs.mkdtempSync(path.join(os.tmpdir(), "rk-seam-snap-")); const cwd = path.join(snapshotRoot, "ws"); fs.mkdirSync(cwd);
  const calls = [];
  const inner = (cmd, args, opts) => { calls.push({ cmd, args, env: opts.env }); return { status: 0, signal: null, error: null, stdout: "", stderr: "" }; };
  const wrapped = directReadSpawn({ spawn: inner, cargoCommand: ["rustright", "cargo"], snapshotRoot, directPath: "/usr/bin", tmpRoot: fs.mkdtempSync(path.join(os.tmpdir(), "rk-seam-tmp-")), env: {}, err: () => {} });
  const seam = wrapped("rustright", ["cargo", "check", "-p", "a", "--locked"], { cwd, env: { RUSTRIGHT_GATE_COMMIT: "a".repeat(40), RUSTRIGHT_CLASS_A: "/v/class-a.json" } });
  assert.equal(seam.status, 0); assert.equal(calls.length, 1); assert.equal(calls[0].cmd, "rustright"); assert.deepEqual(calls[0].args, ["cargo", "check", "-p", "a", "--locked"]);
  assert.equal(calls[0].env.RUSTRIGHT_GATE_COMMIT, "a".repeat(40), "the seam variables reach the client");
  assert.equal(calls[0].env.CARGO_TARGET_DIR, undefined, "no scratch target is forced on a broker compile");
  const bare = wrapped("rustright", ["cargo", "check", "-p", "a", "--locked"], { cwd, env: {} });
  assert.notEqual(bare.status, 0); assert.match(bare.stderr, /not one of the read-only shapes/); assert.equal(calls.length, 1, "a bare compile in the snapshot never reaches the client");
});

const commit = "a".repeat(40); const tree = "b".repeat(40); const repoKey = "0123456789abcdef";
const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), "rk-seam-test-"));
const receiptOf = (gate, { jobId = "q1", argv = [], workspace = "/snap/app", adapter = null, extra = {} } = {}) => ({ id: jobId, status: "SUCCEEDED", terminalAt: "2026-11-09T00:00:00.000Z", reap: { status: "REAPED", reaped: true, escalated: false }, processOwnership: { pid: 1 }, startedAt: "2026-11-09T00:00:00.000Z", gate, provenance: { payload: { jobId, terminalAt: "2026-11-09T00:00:00.000Z", startedAt: "2026-11-09T00:00:00.000Z", descendants: { status: "tree-contained" }, request: { kind: adapter ? "adapter" : "cargo", adapter, requestedArgv: argv, workspace } } }, ...extra });


test("the Class A verdict exists only for a complete green plan and binds commit, tree, repository and workspace", () => {
  const v = classAVerdict({ commit, tree, repoKey, workspace: "./crates/../.", scans: [{ id: "a", status: "pass" }, { id: "b", status: "pass" }] });
  assert.equal(v.schema, CLASS_A_VERDICT_SCHEMA); assert.equal(v.workspace, "."); assert.equal(v.status, "pass"); assert.deepEqual(v.scans.map((s) => s.id), ["a", "b"]);
  assert.equal(normalizeWorkspace("crates/x/"), "crates/x");
  assert.throws(() => classAVerdict({ commit, tree, repoKey, workspace: ".", scans: [{ id: "a", status: "pass" }, { id: "b", status: "fail" }] }), /CLASS_A_RED|not complete and green/);
  assert.throws(() => classAVerdict({ commit, tree, repoKey, workspace: ".", scans: [{ id: "a", status: "pass" }, { id: "b", status: "not-run" }] }), /not complete and green/);
  assert.throws(() => classAVerdict({ commit, tree, repoKey, workspace: ".", scans: [] }), /at least one scan/);
  assert.throws(() => classAVerdict({ commit, tree, repoKey, workspace: ".", scans: [{ id: "a", status: "pass" }, { id: "a", status: "pass" }] }), /twice/);
  assert.throws(() => classAVerdict({ commit: "abc", tree, repoKey, workspace: ".", scans: [{ id: "a", status: "pass" }] }), /full sha/);
  assert.throws(() => classAVerdict({ commit, tree, repoKey, workspace: "../x", scans: [{ id: "a", status: "pass" }] }), /workspace/);
  const dir = tmp();
  const file = writeClassAVerdict(dir, v);
  assert.equal(path.basename(file), `class-a-${commit.slice(0, 12)}-full-root.json`);
  assert.deepEqual(JSON.parse(fs.readFileSync(file, "utf8")), v);
  if (process.platform !== "win32") assert.equal(fs.statSync(file).mode & 0o777, 0o600);
  assert.throws(() => writeClassAVerdict(dir, { ...v, status: "fail" }), /passing verdict/);
  assert.throws(() => writeClassAVerdict("relative", v), /absolute/);
  { const mine = new Date(Date.now() - 5000); fs.utimesSync(file, mine, mine); const since = mine.getTime() - 1000;
    assert.equal(writeClassAVerdict(dir, v, { since }), file); assert.equal(fs.statSync(file).mtimeMs, mine.getTime(), "the same verdict, written by this run, is left as it is");
    const old = new Date("2020-01-01T00:00:00Z"); fs.utimesSync(file, old, old);
    writeClassAVerdict(dir, v, { since }); assert.ok(fs.statSync(file).mtimeMs > old.getTime(), "a file an earlier run left is written afresh");
    fs.utimesSync(file, mine, mine); fs.writeFileSync(file, "{}\n"); fs.utimesSync(file, mine, mine);
    writeClassAVerdict(dir, v, { since }); assert.equal(JSON.parse(fs.readFileSync(file, "utf8")).status, "pass", "a different body is replaced"); }
  assert.deepEqual(seamEnv({ commit, classA: file }), { [GATE_COMMIT_ENV]: commit, [CLASS_A_ENV]: file });
  assert.throws(() => seamEnv({ commit, classA: "class-a.json" }), /absolute/);
});

test("a verdict is bound to the scope its class A covered: a class B run reads its own scope's, a covering one or a full one, never another unit's (fresh review E1)", () => {
  const verdictDir = tmp();
  const seamFor = (scope) => ({ commit, tree, repoKey, verdictDir, scope });
  const rows = [{ id: "a", status: "pass" }, { id: "b", status: "pass" }];
  const scoped = verdictForRun({ seam: seamFor(["packages/release"]), workspace: ".", classARows: rows });
  assert.match(path.basename(scoped), /^class-a-a{12}-s[0-9a-f]{12}-root\.json$/);
  assert.deepEqual(JSON.parse(fs.readFileSync(scoped, "utf8")).scope, ["packages/release"]);
  assert.equal(verdictForRun({ seam: seamFor(["packages/release"]), workspace: "." }), scoped);
  assert.throws(() => verdictForRun({ seam: seamFor(["crates/rightkit-fs"]), workspace: "." }), /no Class A verdict covering/);
  assert.throws(() => verdictForRun({ seam: seamFor(null), workspace: "." }), /no Class A verdict covering/);
  const list = verdictForRun({ seam: seamFor(["crates/a", "crates/b"]), workspace: ".", classARows: rows });
  assert.equal(verdictForRun({ seam: seamFor(["crates/b"]), workspace: "." }), list);
  const full = verdictForRun({ seam: seamFor(null), workspace: ".", classARows: rows });
  assert.equal(verdictForRun({ seam: seamFor(["crates/rightkit-fs"]), workspace: "." }), full);
  assert.equal(verdictForRun({ seam: seamFor(["packages/release"]), workspace: "." }), scoped);
  const nested = verdictForRun({ seam: seamFor(["crates/b"]), workspace: "crates/b" });
  const nv = JSON.parse(fs.readFileSync(nested, "utf8")); assert.equal(nv.workspace, "crates/b"); assert.deepEqual(nv.scope, ["crates/a", "crates/b"]);
  { const born = new Date(Date.now() - 60000); fs.utimesSync(nested, born, born);
    assert.equal(verdictForRun({ seam: seamFor(["crates/b"]), workspace: "crates/b" }), nested);
    assert.equal(fs.statSync(nested).mtimeMs, born.getTime(), "an identical derived verdict keeps its original time"); }
  assert.throws(() => verdictForRun({ seam: seamFor(["x"]), workspace: ".", classARows: [{ id: "a", status: "fail" }] }), /not complete and green/);
  const forged = path.join(verdictDir, verdictFileName({ commit, scope: ["crates/z"], workspace: "." }));
  fs.writeFileSync(forged, JSON.stringify({ ...JSON.parse(fs.readFileSync(full, "utf8")), scope: ["crates/y"] }));
  fs.writeFileSync(path.join(verdictDir, `class-a-${commit.slice(0, 12)}-root.json`), JSON.stringify({ ...JSON.parse(fs.readFileSync(full, "utf8")), scope: undefined }));
  fs.rmSync(full);
  assert.throws(() => verdictForRun({ seam: seamFor(["crates/z"]), workspace: "." }), /no Class A verdict covering/);
  assert.throws(() => verdictForRun({ seam: { ...seamFor(["packages/release"]), tree: "c".repeat(40) }, workspace: "." }), /no Class A verdict covering/);
});

test("exactly one rustright-result line is the result; none or several fails the row", () => {
  const ok = parseResultLine(`rustright: request 1\nrustright-result ${JSON.stringify({ requestId: "r1", exit: 0, signal: null, outputDir: "/t/out", receipt: "/t/r.json", receiptPersisted: true })}\n`);
  assert.equal(ok.requestId, "r1");
  assert.throws(() => parseResultLine("cargo finished\n"), /NO_RESULT_LINE|no rustright-result/);
  assert.throws(() => parseResultLine("rustright-result {}\nrustright-result {}\n"), /2 rustright-result lines/);
  assert.throws(() => parseResultLine("rustright-result not json\n"), /not JSON/);
  assert.throws(() => parseResultLine(`rustright-result ${JSON.stringify({ requestId: "r", exit: 0, signal: null, outputDir: "relative", receipt: null, receiptPersisted: true })}`), /outputDir/);
  assert.throws(() => parseResultLine(`rustright-result ${JSON.stringify({ requestId: null, exit: 125, signal: null, outputDir: null, receipt: null, receiptPersisted: false, code: "bad code" })}`), /code/);
  const signalled = parseResultLine(`rustright-result ${JSON.stringify({ requestId: "r", exit: null, signal: 9, outputDir: "/t/out", receipt: "/t/r.json", receiptPersisted: true })}`);
  assert.equal(signalled.signal, 9);
  assert.equal(parseResultLine(`rustright-result ${JSON.stringify({ requestId: null, exit: 125, signal: null, outputDir: null, receipt: null, receiptPersisted: false, code: "RR_GATE_ADMISSION", message: "no verdict" })}`).code, "RR_GATE_ADMISSION");
});

test("the receipt's postconditions are judged before the exit code; a refusal keeps its code; a killed child fails", () => {
  const dir = tmp();
  const receipt = (gate, extra = {}) => { const f = path.join(dir, `${Math.random().toString(16).slice(2)}.json`); fs.writeFileSync(f, JSON.stringify({ status: "SUCCEEDED", gate, ...extra })); return f; };
  const line = (o) => `rustright-result ${JSON.stringify({ requestId: "r1", exit: 0, signal: null, outputDir: "/t/out", receiptPersisted: true, ...o })}\n`;
  const good = { commit, tree, snapshot: "/snap", classA: "/v/class-a.json", snapshotUnchanged: true };
  const r1 = receipt(good, { testExecutables: [{ executable: "/t/out/release/deps/x-1" }] });
  const pass = judgeSeamOutcome({ child: { status: 0 }, stderr: line({ receipt: r1 }), commit, tree, classA: "/v/class-a.json" });
  assert.equal(pass.status, "pass"); assert.deepEqual(pass.evidence.testExecutables, [{ executable: "/t/out/release/deps/x-1" }]); assert.equal(pass.evidence.requestId, "r1");
  assert.equal(pass.evidence.targetTriple, null);
  const withTriple = judgeSeamOutcome({ child: { status: 0 }, stderr: line({ receipt: receipt(good, { testExecutables: [], targetTriple: "aarch64-apple-darwin" }) }), commit, tree, classA: "/v/class-a.json" });
  assert.equal(withTriple.status, "pass"); assert.equal(withTriple.evidence.targetTriple, "aarch64-apple-darwin");
  const emptyTriple = judgeSeamOutcome({ child: { status: 0 }, stderr: line({ receipt: receipt(good, { testExecutables: [], targetTriple: "" }) }), commit, tree, classA: "/v/class-a.json" });
  assert.equal(emptyTriple.evidence.targetTriple, null); assert.match(pass.evidence.receiptSha256, /^[0-9a-f]{64}$/);
  const changed = judgeSeamOutcome({ child: { status: 0 }, stderr: line({ receipt: receipt({ ...good, snapshotUnchanged: false }) }), commit, tree });
  assert.equal(changed.status, "fail"); assert.equal(changed.code, "RK_SNAPSHOT_CHANGED");
  const other = judgeSeamOutcome({ child: { status: 0 }, stderr: line({ receipt: receipt({ ...good, commit: "c".repeat(40) }) }), commit, tree });
  assert.equal(other.status, "fail"); assert.equal(other.code, "RECEIPT_MISMATCH");
  const wrongVerdict = judgeSeamOutcome({ child: { status: 0 }, stderr: line({ receipt: receipt(good) }), commit, tree, classA: "/v/other.json" });
  assert.equal(wrongVerdict.status, "fail"); assert.match(wrongVerdict.detail, /classA/);
  const noReceipt = judgeSeamOutcome({ child: { status: 0 }, stderr: line({ receipt: null, receiptPersisted: false }), commit, tree });
  assert.equal(noReceipt.status, "fail"); assert.equal(noReceipt.code, "RECEIPT_MISSING");
  const refused = judgeSeamOutcome({ child: { status: 125 }, stderr: `rustright-result ${JSON.stringify({ requestId: null, exit: 125, signal: null, outputDir: null, receipt: null, receiptPersisted: false, code: "RK_APP_BUILD_IN_PROGRESS", message: "already queued" })}\n`, commit, tree });
  assert.equal(refused.status, "fail"); assert.equal(refused.code, "RK_APP_BUILD_IN_PROGRESS"); assert.match(refused.detail, /already queued/); assert.match(refused.detail, /before anything was admitted/);
  const lost = judgeSeamOutcome({ child: { status: 125 }, stderr: `rustright-result ${JSON.stringify({ requestId: "owned-request", exit: 125, signal: null, outputDir: null, receipt: null, receiptPersisted: false, code: "RK_CLIENT_ERROR", message: "connection lost" })}\n`, commit, tree });
  assert.equal(lost.status, "fail"); assert.equal(lost.code, "RK_CLIENT_ERROR"); assert.match(lost.detail, /after request owned-request was admitted/); assert.equal(lost.evidence, null);
  const failed = judgeSeamOutcome({ child: { status: 101 }, stderr: line({ exit: 101, receipt: receipt(good) }), commit, tree });
  assert.equal(failed.status, "fail"); assert.equal(failed.code, "EXIT"); assert.equal(failed.detail, "exit 101"); assert.ok(failed.evidence);
  const mismatch = judgeSeamOutcome({ child: { status: 0 }, stderr: line({ exit: 101, receipt: receipt(good) }), commit, tree });
  assert.equal(mismatch.code, "RESULT_EXIT_MISMATCH"); assert.ok(mismatch.evidence);
  const postFirst = judgeSeamOutcome({ child: { status: 125 }, stderr: line({ exit: 0, receipt: receipt({ ...good, snapshotUnchanged: false }) }), commit, tree });
  assert.equal(postFirst.code, "RK_SNAPSHOT_CHANGED");
  const winReceipt = receipt({ ...good, classA: "\\\\?\\C:\\data\\class-a-verdicts\\Class-A.json" });
  assert.equal(readSeamReceipt(winReceipt, { commit, tree, classA: "C:/data/class-a-verdicts/class-a.json" }).problems.length, process.platform === "win32" ? 0 : 1);
  assert.equal(samePath("\\\\?\\C:\\data\\x.json", "C:/data/X.json", "win32"), true);
  assert.equal(samePath("/v/./class-a.json", "/v/class-a.json", "linux"), true);
  assert.equal(samePath("/v/a.json", "/v/b.json", "linux"), false);
  const killed = judgeSeamOutcome({ child: { status: null, signal: "SIGKILL" }, stderr: "rustright: request 9\n", commit, tree });
  assert.equal(killed.status, "fail"); assert.equal(killed.code, "NO_RESULT_LINE");
  const killedLate = judgeSeamOutcome({ child: { status: null, signal: "SIGTERM" }, stderr: line({ receipt: r1 }), commit, tree, classA: "/v/class-a.json" });
  assert.equal(killedLate.status, "fail"); assert.equal(killedLate.code, "CLIENT_KILLED");
  const sigChild = judgeSeamOutcome({ child: { status: 137 }, stderr: `rustright-result ${JSON.stringify({ requestId: "r1", exit: null, signal: 9, outputDir: "/t/out", receipt: r1, receiptPersisted: true })}\n`, commit, tree, classA: "/v/class-a.json" });
  assert.equal(sigChild.status, "fail"); assert.equal(sigChild.code, "SIGNAL"); assert.match(sigChild.detail, /signal 9/);
  assert.deepEqual(readSeamReceipt(path.join(dir, "missing.json"), { commit, tree }).problems.length, 1);
});

test("the lock body is { pid, identity, commit, token } with the broker's identity spelling, and a dead seam holder is reclaimed only on proof", () => {
  const spawnSync = (cmd, args) => ({ status: 0, stdout: cmd === "/bin/ps" && args[0] === "-o" ? "Sun Nov  9 10:00:00 2026\n" : "" });
  const darwin = processIdentity(4242, { platform: "darwin", spawnSync });
  assert.equal(darwin, "darwin:4242:Sun Nov  9 10:00:00 2026");
  assert.equal(processIdentity(7, { platform: "linux", readFile: () => "7 (node) S 1 7 7 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 123456 1000 10 18446744073709551615" }), "linux:7:123456");
  assert.equal(processIdentity(7, { platform: "linux", readFile: () => { throw new Error("gone"); } }), null);
  assert.equal(processIdentity(1, { platform: "darwin", spawnSync: () => ({ status: 1, stdout: "" }) }), null);
  assert.deepEqual(parseIdentity("win32:88:1762682400000"), { platform: "win32", pid: 88, start: "1762682400000" });
  assert.equal(parseIdentity("88"), null);
  const body = snapshotLockBody({ pid: 4242, identity: darwin, commit });
  assert.deepEqual(Object.keys(body).sort(), ["commit", "identity", "pid", "token"]);
  assert.throws(() => snapshotLockBody({ pid: 1, identity: darwin, commit }), /not this process/);
  const dir = tmp(); const lockFile = path.join(dir, "snap.lock");
  const lockBody = () => snapshotLockBody({ pid: process.pid, identity: `${process.platform}:${process.pid}:x`, commit });
  let mine = lockBody();
  const release = acquireSnapshotLock(lockFile, {}, { body: mine });
  assert.deepEqual(JSON.parse(fs.readFileSync(lockFile, "utf8")), mine);
  release(); assert.equal(fs.existsSync(lockFile), false);
  let deadPid = 2 ** 22 + 7;
  while (true) { try { process.kill(deadPid, 0); deadPid += 1; } catch (e) { if (e.code === "ESRCH") break; deadPid += 1; } }
  fs.writeFileSync(lockFile, JSON.stringify({ pid: deadPid, identity: `${process.platform}:${deadPid}:gone`, commit, token: "t" }));
  assert.throws(() => acquireSnapshotLock(lockFile, {}, { body: mine }), /reclaimed only on the broker's proof.*GAP/);
  assert.throws(() => acquireSnapshotLock(lockFile, {}, { body: mine, judge: () => false }), /gave no such proof/);
  mine = lockBody();
  const reclaimed = acquireSnapshotLock(lockFile, {}, { body: mine, judge: (holder) => holder.pid === deadPid });
  assert.deepEqual(JSON.parse(fs.readFileSync(lockFile, "utf8")), mine);
  reclaimed();
  const holderBody = (identity) => JSON.stringify({ pid: process.pid, identity, commit, token: "t" });
  const liveIdentity = `${process.platform}:${process.pid}:birth-A`;
  fs.writeFileSync(lockFile, holderBody(liveIdentity));
  assert.throws(() => acquireSnapshotLock(lockFile, {}, { body: mine, judge: () => true, identityOf: () => liveIdentity }), /is held by/, "the same birth identity is the live holder");
  assert.throws(() => acquireSnapshotLock(lockFile, {}, { body: mine, judge: () => true, identityOf: () => null }), /cannot be read to tell it from a reused pid/, "an unreadable identity proves nothing");
  assert.throws(() => acquireSnapshotLock(lockFile, {}, { body: mine, judge: () => false, identityOf: () => `${process.platform}:${process.pid}:birth-B` }), /gave no such proof/, "a reused pid still needs the broker's proof");
  mine = lockBody();
  const reused = acquireSnapshotLock(lockFile, {}, { body: mine, judge: () => true, identityOf: () => `${process.platform}:${process.pid}:birth-B` });
  assert.deepEqual(JSON.parse(fs.readFileSync(lockFile, "utf8")), mine); reused();
  fs.writeFileSync(lockFile, JSON.stringify({ pid: deadPid, identity: `${process.platform === "win32" ? "linux" : "win32"}:${deadPid}:x`, commit, token: "t" }));
  assert.throws(() => acquireSnapshotLock(lockFile, {}, { body: mine, judge: () => true }), /is held by/);
});

test("the door's lock step resolves the judge's client as the seam does (absolute `which rustright`): with the real Mac/Dell executor shape, which carries no client field, the judge still asks the broker and reclaims on its IDLE echo (rightkit#1548)", async () => {
  if (process.platform === "win32") return;
  const { seamLockFor } = await import("./bin/rightkit-gate.mjs");
  const { spawnSync } = await import("node:child_process");
  const dir = sockDir(); const sock = sockAt(dir, "b"); const seenFile = path.join(dir, "seen.json");
  const clientDir = path.join(dir, "runtime"); fs.mkdirSync(clientDir); const client = path.join(clientDir, "rustright");
  fs.writeFileSync(client, "#!/bin/sh\n", { mode: 0o755 });
  fs.writeFileSync(path.join(clientDir, "runtime-manifest.json"), JSON.stringify({ schema: "rustright.build-control.runtime.v2", version: "0.1.1", clientDigest: "a".repeat(64), brokerDigest: "b".repeat(64) }));
  const snapshotsAt = path.join(dir, "snapshots"); fs.mkdirSync(snapshotsAt); const key = "abc"; const snapshot = path.join(snapshotsAt, key);
  const holder = { pid: 4242, identity: "darwin:4242:Sun Nov  9 10:00:00 2026", commit: "a".repeat(40), token: "t-dead" };
  const idle = { type: "SNAPSHOT_STATUS", schema: SNAPSHOT_STATUS_SCHEMA, snapshot, owner: holder, state: "IDLE", reasons: [] };
  const serverScript = `const net=require("node:net"),fs=require("node:fs");const [sock,seen,reply]=process.argv.slice(1);net.createServer((c)=>{c.write(JSON.stringify({type:"HANDSHAKE",runtime:{},capabilities:[]})+"\\n");c.on("data",(d)=>{fs.writeFileSync(seen,String(d));c.write(reply+"\\n");});}).listen(sock);`;
  const server = spawn(process.execPath, ["-e", serverScript, sock, seenFile, JSON.stringify(idle)], { stdio: "ignore" });
  try {
    await listening(sock, server, "the fake broker");
    const o = {
      platform: process.platform, env: { PATH: "/usr/bin:/bin", RUSTRIGHT_BUILD_BROKER_SOCKET: sock }, exists: fs.existsSync, readFile: (f) => fs.readFileSync(f, "utf8"), err: () => {},
      spawn: (cmd, args, opts) => (/(^|\/)which$/.test(cmd) && args[0] === "rustright" ? { status: 0, stdout: `${client}\n`, stderr: "" } : spawnSync(cmd, args, { encoding: "utf8", ...opts })),
      resolveExecutor: () => ({ kind: "broker", cargo: ["rustright", "cargo"] }),
    };
    const snap = { repositoryOf: () => ({ key }) };
    const { lock, body, refusal } = seamLockFor({ o, root: dir, snapshotsAt, commit: "b".repeat(40), snap, tag: "rightkit-gate:" });
    assert.equal(refusal, undefined); assert.ok(body?.identity, "the lock body carries this process's identity");
    assert.equal(lock.judge(holder), true, "the judge asked the broker through the resolved client and reclaimed on the IDLE echo");
    const seen = JSON.parse(fs.readFileSync(seenFile, "utf8").trim());
    assert.equal(seen.type, "SNAPSHOT_STATUS"); assert.deepEqual(seen.owner, holder);
    const none = seamLockFor({ o: { ...o, spawn: (cmd, args, opts) => (/(^|\/)which$/.test(cmd) ? { status: 1, stdout: "", stderr: "" } : spawnSync(cmd, args, { encoding: "utf8", ...opts })) }, root: dir, snapshotsAt, commit: "b".repeat(40), snap, tag: "rightkit-gate:" });
    assert.equal(none.lock.judge(holder), false, "without a resolvable client the judge never proves anything");
  } finally { server.kill(); }
});

test("appRootOf finds the nested app on Windows whatever the letter case of the cwd, keeps the committed spelling, and refuses a sibling prefix (rightkit#1553)", async () => {
  const { appRootOf } = await import("./bin/rightkit-gate.mjs");
  const dirs = new Set([".", "tauri-app-next"]);
  const dell = appRootOf({ root: "D:/Claude/heardright", cwd: "D:\\claude\\heardright\\tauri-app-next", configDirs: dirs, platform: "win32" });
  assert.equal(dell.appDir, "tauri-app-next");
  assert.equal(dell.appRoot, "D:\\Claude\\heardright\\tauri-app-next");
  const deeper = appRootOf({ root: "D:\\Claude\\heardright", cwd: "d:\\CLAUDE\\HeardRight\\TAURI-APP-NEXT\\src-tauri\\src", configDirs: dirs, platform: "win32" });
  assert.equal(deeper.appDir, "tauri-app-next");
  assert.equal(appRootOf({ root: "D:/Claude/heardright", cwd: "D:\\claude\\HEARDRIGHT", configDirs: dirs, platform: "win32" }).appDir, ".");
  assert.equal(appRootOf({ root: "D:/Claude/heardright", cwd: "D:\\Claude\\heardright-old\\tauri-app-next", configDirs: dirs, platform: "win32" }).appDir, ".");
  assert.equal(appRootOf({ root: "D:/Claude/heardright", cwd: "D:\\claude\\heardright\\other", configDirs: dirs, platform: "win32" }).appDir, ".");
  assert.equal(appRootOf({ root: "/v/heardright", cwd: "/v/heardright/tauri-app-next/src-tauri", configDirs: dirs, platform: "darwin" }).appDir, "tauri-app-next");
  assert.equal(appRootOf({ root: "/v/heardright", cwd: "/v/heardright/Tauri-App-Next", configDirs: dirs, platform: "linux" }).appDir, ".");
  assert.equal(appRootOf({ root: "/v/heardright", cwd: "/v/heardright-old/tauri-app-next", configDirs: dirs, platform: "darwin" }).appDir, ".");
  const exists = (f) => f.replace(/\\/g, "/").toLowerCase() === "d:/claude/heardright/tauri-app-next/right-release.config.mjs";
  assert.equal(appRootOf({ root: "D:/Claude/heardright", cwd: "D:\\claude\\heardright\\tauri-app-next", exists, platform: "win32" }).appDir, "tauri-app-next");
  const sole = new Set(["app"]);
  assert.equal(appRootOf({ root: "D:/fx", cwd: "D:\\fx", configDirs: sole, platform: "win32", soleNestedApp: true }).appDir, "app");
  assert.equal(appRootOf({ root: "D:/fx", cwd: "D:\\fx", configDirs: sole, platform: "win32" }).appDir, ".");
  assert.equal(appRootOf({ root: "D:/fx", cwd: "D:\\fx", configDirs: new Set(["app", "apps/two"]), platform: "win32", soleNestedApp: true }).appDir, ".");
});

test("a staged entry re-signed in place is admitted only from its staged bytes to the reported signed bytes (rightkit#1555)", async () => {
  const { signedInPlaceAdmits, readSignedInPlaceReport } = await import("./bin/rightkit-gate.mjs");
  const { writeSignedInPlaceReport, SIGNED_IN_PLACE_REPORT_ENV } = await import("./development.mjs");
  const a = "a".repeat(64), b = "b".repeat(64), c = "c".repeat(64);
  const was = { path: "src-tauri/binaries/engine.exe", kind: "staged", sha256: a, size: 10 };
  assert.equal(signedInPlaceAdmits(was, { sha256: b }, { sha256Before: a, sha256After: b }), true);
  assert.equal(signedInPlaceAdmits(was, { sha256: c }, { sha256Before: a, sha256After: b }), false, "bytes changed again after signing");
  assert.equal(signedInPlaceAdmits(was, { sha256: b }, { sha256Before: c, sha256After: b }), false, "signed from other bytes than staged");
  assert.equal(signedInPlaceAdmits(was, { sha256: b }, undefined), false, "not reported");
  assert.equal(signedInPlaceAdmits(was, undefined, { sha256Before: a, sha256After: b }), false, "removed");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-signed-"));
  const snap = path.join(dir, "snap");
  fs.mkdirSync(path.join(snap, "src-tauri", "binaries"), { recursive: true });
  const report = path.join(dir, "snap.signed-in-place.json");
  assert.equal(writeSignedInPlaceReport({}, { files: [] }), null, "no variable, no report");
  writeSignedInPlaceReport({ [SIGNED_IN_PLACE_REPORT_ENV]: report }, { files: [{ path: path.join(snap, "src-tauri", "binaries", "engine.exe"), kind: "signed-in-place", sha256Before: a, sha256: b }] });
  const map = readSignedInPlaceReport(report, snap);
  assert.deepEqual([...map.entries()], [["src-tauri/binaries/engine.exe", { sha256Before: a, sha256After: b }]]);
  assert.equal(readSignedInPlaceReport(path.join(dir, "absent.json"), snap).size, 0);
  fs.writeFileSync(report, JSON.stringify({ schema: "rightkit.signed-in-place/1", files: [{ path: path.join(dir, "outside.exe"), sha256Before: a, sha256After: b }] }));
  assert.throws(() => readSignedInPlaceReport(report, snap), /not inside the snapshot/);
  fs.writeFileSync(report, JSON.stringify({ schema: "rightkit.signed-in-place/1", files: [{ path: path.join(snap, "x.exe"), sha256Before: a }] }));
  assert.throws(() => readSignedInPlaceReport(report, snap), /before\/after sha256/);
  fs.writeFileSync(report, JSON.stringify({ schema: "rightkit.signed-in-place/1", files: [{ path: path.join(snap, "src-tauri", "tauri.conf.json"), sha256Before: a, sha256After: b }] }));
  assert.throws(() => readSignedInPlaceReport(report, snap), /not an executable or library/);
  fs.writeFileSync(report, JSON.stringify({ schema: "rightkit.signed-in-place/1", files: [{ path: path.join(snap, "src-tauri", "binaries", "engine.exe"), sha256Before: a, sha256After: b }] }));
  writeSignedInPlaceReport({ [SIGNED_IN_PLACE_REPORT_ENV]: report }, undefined);
  assert.equal(readSignedInPlaceReport(report, snap).size, 0);
});

test("the gate verifies every reported in-place file's Authenticode signature and signer itself (rightkit#1555)", async () => {
  const { assertSignedInPlaceSigned } = await import("./bin/rightkit-gate.mjs");
  const { SIGN_SUBJECT } = await import("./suite-signing-policy.mjs");
  const snap = path.join(os.tmpdir(), "rk-snap-verify");
  const map = new Map([["src-tauri/binaries/engine.exe", { sha256Before: "a".repeat(64), sha256After: "b".repeat(64) }]]);
  const file = path.join(snap, "src-tauri", "binaries", "engine.exe");
  const seen = [];
  await assertSignedInPlaceSigned({ verifyWindows: (files) => { seen.push(...files); return files.map((f) => ({ file: f, authenticode: "Valid", subject: SIGN_SUBJECT })); } }, snap, map);
  assert.deepEqual(seen, [file]);
  await assert.rejects(assertSignedInPlaceSigned({ verifyWindows: (files) => files.map((f) => ({ file: f, authenticode: "Valid", subject: "CN=Someone Else" })) }, snap, map), /not validly Authenticode-signed/);
  await assert.rejects(assertSignedInPlaceSigned({ verifyWindows: () => { throw new Error("Authenticode verification did not report Valid"); } }, snap, map), /did not report Valid/);
  await assert.rejects(assertSignedInPlaceSigned({ verifyWindows: () => [] }, snap, map), /not validly Authenticode-signed/);
  await assertSignedInPlaceSigned({ verifyWindows: () => { throw new Error("must not be called"); } }, snap, new Map());
});

test("the installed-exe check accepts the two NSS markers a patched tauri-utils 2.10 binary carries and still catches other differences", async () => {
  const { assertInstalledExecutableMatches } = await import("./development.mjs");
  const m = (code) => `__TAURI_BUNDLE_TYPE_VAR_${code}`;
  const built = Buffer.from(`MZ..${m("NSS")}${m("NSS")}..payload`, "ascii");
  const read = (f) => (f === "built" ? built : f === "same" ? Buffer.from(built) : f === "other" ? Buffer.from(`MZ..${m("NSS")}${m("NSS")}..PAYLOAD`, "ascii") : Buffer.from(`MZ..${m("UNK")}${m("NSS")}..payload`, "ascii"));
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-marker-"));
  const at = (name) => { const f = path.join(dir, name); fs.writeFileSync(f, read(name)); return f; };
  assertInstalledExecutableMatches(at("built"), at("same"));
  assertInstalledExecutableMatches(at("built"), at("unpatched"));
  assert.throws(() => assertInstalledExecutableMatches(at("built"), at("other")), /does not match this dev build/);
});

test("the bundle-marker patch accepts an already patched tauri-utils 2.10 binary (0 UNK, 2 NSS) and still refuses ambiguity (rightkit#1556)", async () => {
  const { patchTauriBundleType } = await import("./tauri-bundle-marker.mjs");
  const m = (code) => `__TAURI_BUNDLE_TYPE_VAR_${code}`;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-patch-"));
  const at = (name, text) => { const f = path.join(dir, name); fs.writeFileSync(f, Buffer.from(text, "ascii")); return f; };
  const fresh = at("fresh.exe", `MZ${m("UNK")}${m("NSS")}..`);
  assert.notEqual(patchTauriBundleType(fresh).alreadyPatched, true);
  assert.equal(fs.readFileSync(fresh, "ascii"), `MZ${m("NSS")}${m("NSS")}..`);
  const again = patchTauriBundleType(fresh);
  assert.equal(again.alreadyPatched, true); assert.equal(again.changedBytes, 0);
  assert.equal(patchTauriBundleType(at("old.exe", `MZ${m("NSS")}..`)).alreadyPatched, true);
  assert.throws(() => patchTauriBundleType(at("none.exe", "MZ..")), /refusing to guess/);
  assert.throws(() => patchTauriBundleType(at("three.exe", `MZ${m("NSS")}${m("NSS")}${m("NSS")}`)), /refusing to guess/);
  assert.throws(() => patchTauriBundleType(at("twounk.exe", `MZ${m("UNK")}${m("UNK")}`)), /exactly one Tauri unknown bundle marker/);
});

test("a broker failure is reported in the broker's own terms: an unproven process tree, a job the broker ended, a failed check of its own, a refusal after admission (matrix B1 to B4)", () => {
  const dir = tmp();
  const receipt = (body) => { const f = path.join(dir, `${Math.random().toString(16).slice(2)}.json`); fs.writeFileSync(f, JSON.stringify(body)); return f; };
  const line = (o) => `rustright-result ${JSON.stringify({ requestId: "r1", exit: 0, signal: null, outputDir: "/t/out", receiptPersisted: true, ...o })}\n`;
  const good = { commit, tree, snapshot: "/snap", classA: "/v/class-a.json", snapshotUnchanged: true };
  const unreaped = judgeSeamOutcome({ child: { status: 125 }, stderr: line({ receipt: receipt({ status: "FAILED", exitCode: 0, error: "snapshot cannot be verified until its complete process tree is stopped", code: "RK_SNAPSHOT_CHANGED", postChecks: { ran: true, failed: ["snapshot"] }, reap: { reaped: false, status: "REAP_PENDING", reason: "process-session-enumeration-unavailable", escalated: false }, gate: { ...good, snapshotUnchanged: false } }) }), commit, tree });
  assert.equal(unreaped.status, "fail"); assert.equal(unreaped.code, "RK_PROCESS_REAP_PENDING");
  assert.match(unreaped.detail, /could not prove the job's process tree stopped \(reap REAP_PENDING: process-session-enumeration-unavailable\)/);
  assert.match(unreaped.detail, /nothing here says the snapshot changed/);
  assert.doesNotMatch(unreaped.detail, /found the snapshot changed/);
  const timedOut = judgeSeamOutcome({ child: { status: 125 }, stderr: line({ receipt: receipt({ status: "TIMED_OUT", reason: "stalled", gate: { ...good, snapshotUnchanged: false } }) }), commit, tree });
  assert.equal(timedOut.code, "RK_JOB_TIMED_OUT"); assert.match(timedOut.detail, /the broker ended the job TIMED_OUT \(reason stalled\) and did not verify the snapshot/);
  const changed = judgeSeamOutcome({ child: { status: 125 }, stderr: line({ receipt: receipt({ status: "FAILED", error: "snapshot no longer matches the admitted tree", postChecks: { ran: true, failed: ["snapshot"] }, reap: { reaped: true }, gate: { ...good, snapshotUnchanged: false } }) }), commit, tree });
  assert.equal(changed.code, "RK_SNAPSHOT_CHANGED"); assert.match(changed.detail, /snapshot no longer matches the admitted tree/);
  const toolchain = judgeSeamOutcome({ child: { status: 125 }, stderr: line({ receipt: receipt({ status: "FAILED", exitCode: 0, code: "RK_TOOLCHAIN_IDENTITY_UNAVAILABLE", error: "the toolchain changed after admission", postChecks: { ran: true, failed: ["toolchainIdentity"] }, reap: { reaped: true }, gate: good }) }), commit, tree });
  assert.equal(toolchain.code, "RK_TOOLCHAIN_IDENTITY_UNAVAILABLE"); assert.match(toolchain.detail, /own check\(s\) toolchainIdentity after the command exited 0: the toolchain changed after admission/);
  for (const code of ["CACHE_ADMISSION_BLOCKED", "TOOL_CHANGED", "RK_SNAPSHOT_LOCK"]) assert.equal(parseResultLine(`rustright-result ${JSON.stringify({ requestId: null, exit: 125, signal: null, outputDir: null, receipt: null, receiptPersisted: false, code })}`).code, code);
  assert.equal(BROKER_CODE.test("bad code"), false); assert.equal(BROKER_CODE.test("LOWER_case"), false);
  const refused = receipt({ id: "r1", status: "REJECTED", state: "REJECTED", reason: "RK_ADAPTER_DIGEST_MISMATCH", error: "adapter script sha256 differs from the pinned digest", reap: { reaped: true }, provenance: { payload: { jobId: "r1" } }, gate: { ...good, snapshotUnchanged: false } });
  const afterAdmission = judgeSeamOutcome({ child: { status: 125 }, stderr: line({ exit: 125, outputDir: null, receipt: refused, code: "RK_CLIENT_ERROR", message: "gate request ended without an executed command" }), commit, tree });
  assert.equal(afterAdmission.status, "fail"); assert.equal(afterAdmission.code, "RK_ADAPTER_DIGEST_MISMATCH");
  assert.match(afterAdmission.detail, /the broker ended request r1 REJECTED without running the command: adapter script sha256 differs/);
  assert.equal(typeof afterAdmission.receiptRead, "boolean");
  const noReceipt = judgeSeamOutcome({ child: { status: 125 }, stderr: line({ exit: 125, outputDir: null, receipt: null, receiptPersisted: false, code: "RK_CLIENT_ERROR", message: "transport closed" }), commit, tree });
  assert.equal(noReceipt.code, "RK_CLIENT_ERROR"); assert.match(noReceipt.detail, /job's state in the broker is unknown/); assert.equal(noReceipt.receiptRead, undefined);
  assert.deepEqual(brokerVerdict(null), { status: null, reason: null, error: null, code: null, failed: [], unreaped: false, reap: null });
});

test("G26: a contract-test run tags each broker job with a nonce computed from the run, the gate under test, the step and the call", async () => {
  const { contractJobNonce, contractJobTag, recordContractJob, CONTRACT_RUN_ID_ENV, CONTRACT_SEALED_ENV, CONTRACT_STEP_ENV, CONTRACT_JOBS_ENV, RECEIPT_NONCE_ENV } = await import("./gate-seam.mjs");
  const { createHash } = await import("node:crypto");
  const { buildEnvName } = await import("./deterministic-scans.mjs");
  const fsm = await import("node:fs"); const osm = await import("node:os"); const pathm = await import("node:path");
  const runId = "1".repeat(64); const sealedSha256 = "2".repeat(64); const call = "3".repeat(32);
  const want = createHash("sha256").update(Buffer.from(`${runId}\n${sealedSha256}\nS2:check\n${call}`, "utf8")).digest("hex");
  assert.equal(contractJobNonce({ runId, sealedSha256, step: "S2:check", call }), want);
  for (const over of [{ runId: "9".repeat(64) }, { sealedSha256: "9".repeat(64) }, { step: "S3" }, { call: "9".repeat(32) }]) assert.notEqual(contractJobNonce({ runId, sealedSha256, step: "S2:check", call, ...over }), want);
  for (const bad of [{ runId: "x" }, { sealedSha256: "A".repeat(64) }, { step: "has space" }, { step: "a\nb" }, { call: "short" }]) assert.throws(() => contractJobNonce({ runId, sealedSha256, step: "S2", call, ...bad }), /contractJobNonce/);

  const dir = fsm.mkdtempSync(pathm.join(osm.tmpdir(), "rk-g26-"));
  try {
    const jobsFile = pathm.join(dir, "jobs.jsonl");
    const env = { [CONTRACT_RUN_ID_ENV]: runId, [CONTRACT_SEALED_ENV]: sealedSha256, [CONTRACT_STEP_ENV]: "S2:check", [CONTRACT_JOBS_ENV]: jobsFile };
    assert.equal(contractJobTag({ PATH: "/bin" }), null); assert.equal(contractJobTag({ [CONTRACT_RUN_ID_ENV]: "" }), null);
    const a = contractJobTag(env); const b = contractJobTag(env);
    assert.match(a.call, /^[0-9a-f]{32}$/); assert.notEqual(a.call, b.call); assert.notEqual(a.nonce, b.nonce);
    assert.equal(a.nonce, contractJobNonce({ runId, sealedSha256, step: "S2:check", call: a.call })); assert.match(a.nonce, /^[0-9a-f]{64}$/);
    assert.equal(contractJobTag(env, { random: () => call }).nonce, want);
    for (const drop of [CONTRACT_SEALED_ENV, CONTRACT_STEP_ENV, CONTRACT_JOBS_ENV]) { const e = { ...env }; delete e[drop]; assert.throws(() => contractJobTag(e), /a contract-test run must name/, drop); }
    assert.throws(() => contractJobTag({ ...env, [CONTRACT_JOBS_ENV]: "relative.jsonl" }), /absolute jobs file/);
    assert.throws(() => contractJobTag({ ...env, [CONTRACT_RUN_ID_ENV]: "nothex" }), /a contract-test run must name/);
    recordContractJob(a, { argv: ["cargo", "clippy"], cwd: "/s", requestId: "r1", receipt: "/receipts/r1.json", receiptSha256: "4".repeat(64), status: 0 });
    recordContractJob(b, { argv: ["cargo", "doc"], cwd: "/s" });
    const lines = fsm.readFileSync(jobsFile, "utf8").trim().split("\n").map((l) => JSON.parse(l));
    assert.equal(lines.length, 2);
    assert.deepEqual(lines[0], { schema: "rightkit.contract-job/1", step: "S2:check", call: a.call, nonce: a.nonce, argv: ["cargo", "clippy"], cwd: "/s", requestId: "r1", receipt: "/receipts/r1.json", receiptSha256: "4".repeat(64), status: 0 });
    assert.equal(lines[1].requestId, null); assert.equal(lines[1].receipt, null);
  } finally { fsm.rmSync(dir, { recursive: true, force: true }); }
  for (const name of [CONTRACT_RUN_ID_ENV, CONTRACT_SEALED_ENV, CONTRACT_STEP_ENV, CONTRACT_JOBS_ENV, RECEIPT_NONCE_ENV]) assert.equal(Boolean(buildEnvName(name)), false, name);
  const src = (f) => fsm.readFileSync(new URL(f, import.meta.url), "utf8");
  assert.match(src("./seam-broker.mjs"), /delete env\[RECEIPT_NONCE_ENV\];\n\s+if \(tag\) env\[RECEIPT_NONCE_ENV\] = tag\.nonce;/);
  assert.match(src("./deterministic-scans.mjs"), /if \(contractTag\) seamVars = \{ \.\.\.seamVars, \[RECEIPT_NONCE_ENV\]: contractTag\.nonce \};/);
});

test("G11: a signal, a missing exit status and a Windows NTSTATUS crash are tool failures, a plain nonzero exit is not", () => {
  assert.equal(classifyToolDeath({ status: null, signal: "SIGKILL" }).code, "SIGNAL");
  assert.equal(classifyToolDeath({ status: 137, signal: 9 }).code, "SIGNAL");
  assert.equal(classifyToolDeath({ status: null, signal: null }).code, "CRASH");
  assert.equal(classifyToolDeath({ status: 0xC0000005, platform: "win32" }).code, "CRASH");
  assert.equal(classifyToolDeath({ status: 0xC0000005 | 0, platform: "win32" }).code, "CRASH");
  assert.equal(classifyToolDeath({ status: -1073741819, platform: "win32" }).code, "CRASH");
  assert.equal(classifyToolDeath({ status: 101, platform: "win32" }), null);
  assert.equal(classifyToolDeath({ status: 1, signal: null, platform: "linux" }), null);
  assert.equal(classifyToolDeath({ status: 0xC0000005, platform: "linux" }), null);
  assert.equal(classifyToolDeath({ status: 0, signal: null }), null);
});
test("G11: the seam judge never reports a crash exit or a missing exit as EXIT", () => {
  const src = fs.readFileSync(new URL("./gate-seam.mjs", import.meta.url), "utf8");
  assert.match(src, /classifyToolDeath\(\{ status: result\.exit, signal: result\.signal \}\)/);
  assert.match(src, /encoding: "utf8", windowsHide: true \}\);/);
});
