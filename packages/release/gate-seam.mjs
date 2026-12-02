import { execFileSync as nodeExecFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

export const CLASS_A_VERDICT_SCHEMA = "rightkit.class-a-verdict/1";
export const GATE_COMMIT_ENV = "RUSTRIGHT_GATE_COMMIT";
export const CLASS_A_ENV = "RUSTRIGHT_CLASS_A";

export const CONTRACT_RUN_ID_ENV = "RK_GATE_CONTRACT_RUN_ID";
export const CONTRACT_SEALED_ENV = "RK_GATE_CONTRACT_SEALED";
export const CONTRACT_STEP_ENV = "RK_GATE_CONTRACT_STEP";
export const CONTRACT_JOBS_ENV = "RK_GATE_CONTRACT_JOBS";
export const RECEIPT_NONCE_ENV = "RUSTRIGHT_RECEIPT_NONCE";
const HEX64 = /^[0-9a-f]{64}$/; const STEP = /^[A-Za-z0-9][A-Za-z0-9:._-]{0,63}$/;
export function contractJobNonce({ runId, sealedSha256, step, call }) {
  if (typeof runId !== "string" || !HEX64.test(runId) || typeof sealedSha256 !== "string" || !HEX64.test(sealedSha256) || typeof step !== "string" || !STEP.test(step) || typeof call !== "string" || !/^[0-9a-f]{32}$/.test(call)) throw new TypeError("contractJobNonce: runId and sealedSha256 are 64 hex, step is a label, call is 32 hex");
  return crypto.createHash("sha256").update(Buffer.from([runId, sealedSha256, step, call].join("\n"), "utf8")).digest("hex");
}
export function contractJobTag(env, { random = () => crypto.randomBytes(16).toString("hex") } = {}) {
  const runId = env?.[CONTRACT_RUN_ID_ENV];
  if (runId === undefined || runId === "") return null;
  const sealedSha256 = env[CONTRACT_SEALED_ENV]; const step = env[CONTRACT_STEP_ENV]; const jobsFile = env[CONTRACT_JOBS_ENV];
  if (!HEX64.test(String(runId)) || !HEX64.test(String(sealedSha256)) || typeof step !== "string" || !STEP.test(step) || typeof jobsFile !== "string" || !path.isAbsolute(jobsFile)) throw new Error(`a contract-test run must name its run id, the sealed gate, the step and an absolute jobs file (${CONTRACT_RUN_ID_ENV}, ${CONTRACT_SEALED_ENV}, ${CONTRACT_STEP_ENV}, ${CONTRACT_JOBS_ENV})`);
  const call = random();
  return { runId, sealedSha256, step, call, nonce: contractJobNonce({ runId, sealedSha256, step, call }), jobsFile };
}
export function recordContractJob(tag, { argv, cwd, requestId = null, receipt = null, receiptSha256 = null, status = null }, { fsApi = fs } = {}) {
  fsApi.appendFileSync(tag.jobsFile, `${JSON.stringify({ schema: "rightkit.contract-job/1", step: tag.step, call: tag.call, nonce: tag.nonce, argv, cwd, requestId, receipt, receiptSha256, status })}\n`);
}
export const RESULT_LINE_PREFIX = "rustright-result ";
export const NOT_EXECUTED_EXIT = 125;

const SHA1 = /^[0-9a-f]{40}$/;
const SAFE_WORKSPACE = /^(?:\.|[A-Za-z0-9_@+.-]+(?:\/[A-Za-z0-9_@+.-]+)*)$/;

export class SeamError extends Error {
  constructor(code, message) { super(message); this.code = code; }
}

export function normalizeWorkspace(cwd) {
  const n = path.posix.normalize(String(cwd ?? ".").split(path.sep).join("/")).replace(/\/+$/, "");
  const out = n === "" || n === "." ? "." : n.replace(/^\.\//, "");
  if (!SAFE_WORKSPACE.test(out) || out.split("/").includes("..")) throw new SeamError("WORKSPACE", `${JSON.stringify(cwd)} is not a snapshot-relative workspace path`);
  return out;
}

export function normalizeScope(scope) {
  if (scope === null || scope === undefined || scope === "full") return "full";
  if (!Array.isArray(scope) || !scope.length) throw new SeamError("VERDICT", `scope ${JSON.stringify(scope)} is neither "full" nor a list of directories`);
  return [...new Set(scope.map((d) => normalizeWorkspace(d)))].sort();
}
const scopeTag = (scope) => (scope === "full" ? "full" : `s${crypto.createHash("sha256").update(scope.join("\0")).digest("hex").slice(0, 12)}`);
export function verdictFileName({ commit, scope, workspace }) {
  const ws = normalizeWorkspace(workspace);
  return `class-a-${String(commit).slice(0, 12)}-${scopeTag(normalizeScope(scope))}-${ws === "." ? "root" : crypto.createHash("sha256").update(ws).digest("hex").slice(0, 12)}.json`;
}
const sameScope = (a, b) => (a === "full" || b === "full" ? a === b : a.length === b.length && a.every((d, i) => d === b[i]));

export function classAVerdict({ commit, tree, repoKey, workspace, scans, scope = "full" }) {
  if (!SHA1.test(String(commit ?? ""))) throw new SeamError("VERDICT", `commit ${JSON.stringify(commit)} is not a full sha`);
  if (!SHA1.test(String(tree ?? ""))) throw new SeamError("VERDICT", `tree ${JSON.stringify(tree)} is not a full tree id`);
  if (typeof repoKey !== "string" || !/^[A-Za-z0-9_-]{8,}$/.test(repoKey)) throw new SeamError("VERDICT", `repoKey ${JSON.stringify(repoKey)} is not a repository key`);
  const ws = normalizeWorkspace(workspace);
  if (!Array.isArray(scans) || !scans.length) throw new SeamError("VERDICT", "a Class A verdict needs at least one scan; an empty plan proves nothing");
  const ids = new Set();
  const rows = scans.map((s) => {
    if (!s || typeof s.id !== "string" || !s.id) throw new SeamError("VERDICT", "a Class A scan without an id cannot be recorded");
    if (ids.has(s.id)) throw new SeamError("VERDICT", `Class A scan id ${s.id} appears twice`);
    ids.add(s.id);
    if (s.status !== "pass") throw new SeamError("CLASS_A_RED", `Class A is not complete and green: ${s.id} is ${s.status ?? "unknown"}; no verdict is written`);
    return { id: s.id, status: "pass" };
  });
  return { schema: CLASS_A_VERDICT_SCHEMA, commit, tree, repoKey, workspace: ws, scope: normalizeScope(scope), status: "pass", scans: rows };
}

const RUN_STARTED_MS = Date.now() - Math.ceil(process.uptime() * 1000) - 1000;
export function writeClassAVerdict(dir, verdict, { fsApi = fs, since = RUN_STARTED_MS, preserveIdentical = false } = {}) {
  if (!path.isAbsolute(dir)) throw new SeamError("VERDICT", `verdict directory ${dir} must be absolute`);
  if (verdict?.schema !== CLASS_A_VERDICT_SCHEMA || verdict.status !== "pass") throw new SeamError("VERDICT", "only a passing verdict of the current schema is written");
  fsApi.mkdirSync(dir, { recursive: true, mode: 0o700 });
  const file = path.join(dir, verdictFileName({ commit: verdict.commit, scope: verdict.scope ?? "full", workspace: verdict.workspace }));
  const body = `${JSON.stringify(verdict)}\n`;
  try { const st = fsApi.statSync(file); if (((preserveIdentical) || st.mtimeMs >= since) && fsApi.readFileSync(file, "utf8") === body) return file; } catch {  }
  const tmp = `${file}.${process.pid}.${crypto.randomBytes(4).toString("hex")}.tmp`;
  fsApi.writeFileSync(tmp, body, { mode: 0o600 });
  fsApi.renameSync(tmp, file);
  return file;
}

export function verdictForRun({ seam, workspace, classARows = null, fsApi = fs }) {
  const ws = normalizeWorkspace(workspace);
  const scope = normalizeScope(seam.scope);
  if (Array.isArray(classARows)) return writeClassAVerdict(seam.verdictDir, classAVerdict({ commit: seam.commit, tree: seam.tree, repoKey: seam.repoKey, workspace: ws, scans: classARows, scope }), { fsApi });
  const prefix = `class-a-${String(seam.commit).slice(0, 12)}-`;
  let names = [];
  try { names = fsApi.readdirSync(seam.verdictDir).filter((n) => n.startsWith(prefix) && n.endsWith("-root.json") && n.length > prefix.length + "-root.json".length); } catch { names = []; }
  const covering = [];
  for (const name of names) {
    const file = path.join(seam.verdictDir, name);
    let v; try { v = JSON.parse(fsApi.readFileSync(file, "utf8")); } catch { continue; }
    if (v?.schema !== CLASS_A_VERDICT_SCHEMA || v.commit !== seam.commit || v.tree !== seam.tree || v.repoKey !== seam.repoKey || v.status !== "pass" || v.workspace !== "." || !Array.isArray(v.scans) || !v.scans.length) continue;
    let vScope; try { vScope = normalizeScope(v.scope ?? null); } catch { continue; }
    if (name !== verdictFileName({ commit: seam.commit, scope: vScope, workspace: "." })) continue;
    const covers = vScope === "full" || (scope !== "full" && scope.every((d) => vScope.includes(d)));
    if (covers) covering.push({ file, v, vScope, rank: vScope === "full" ? Number.MAX_SAFE_INTEGER : sameScope(vScope, scope) ? 0 : vScope.length });
  }
  covering.sort((a, b) => a.rank - b.rank || (a.file < b.file ? -1 : 1));
  const best = covering[0];
  if (!best) throw new SeamError("VERDICT", `no Class A verdict covering this run's scope (${scope === "full" ? "full" : scope.join(", ")}) for ${String(seam.commit).slice(0, 12)} in ${seam.verdictDir}; class A must run on this snapshot first`);
  if (ws === ".") return best.file;
  return writeClassAVerdict(seam.verdictDir, classAVerdict({ commit: seam.commit, tree: seam.tree, repoKey: seam.repoKey, workspace: ws, scans: best.v.scans, scope: best.vScope }), { fsApi, preserveIdentical: true });
}

export function seamEnv({ commit, classA }) {
  if (!SHA1.test(String(commit ?? ""))) throw new SeamError("SEAM", `commit ${JSON.stringify(commit)} is not a full sha`);
  if (typeof classA !== "string" || !path.isAbsolute(classA)) throw new SeamError("SEAM", `the Class A verdict path must be absolute (${JSON.stringify(classA)})`);
  return { [GATE_COMMIT_ENV]: commit, [CLASS_A_ENV]: classA };
}

const nullableString = (v) => v === null || typeof v === "string";

export function samePath(a, b, platform = process.platform) {
  if (typeof a !== "string" || typeof b !== "string") return false;
  const norm = (p) => {
    let s = p.replace(/^\\\\\?\\UNC\\/i, "\\\\").replace(/^\\\\\?\\/, "");
    if (platform === "win32") { s = path.win32.resolve(s).replace(/\//g, "\\").toLowerCase(); return s; }
    return path.posix.normalize(s);
  };
  return norm(a) === norm(b);
}

export function parseResultLine(stderr) {
  const lines = String(stderr ?? "").split(/\r?\n/).filter((l) => l.startsWith(RESULT_LINE_PREFIX));
  if (lines.length === 0) throw new SeamError("NO_RESULT_LINE", "the client printed no rustright-result line (killed before it replied, or not the seam client); the row fails");
  if (lines.length > 1) throw new SeamError("AMBIGUOUS_RESULT_LINE", `the client printed ${lines.length} rustright-result lines; one outcome per request`);
  let r;
  try { r = JSON.parse(lines[0].slice(RESULT_LINE_PREFIX.length)); } catch (e) { throw new SeamError("BAD_RESULT_LINE", `the rustright-result line is not JSON: ${e.message}`); }
  if (!r || typeof r !== "object" || Array.isArray(r)) throw new SeamError("BAD_RESULT_LINE", "the rustright-result line is not an object");
  const bad = [];
  if (!nullableString(r.requestId)) bad.push("requestId");
  if (!(r.exit === null || Number.isInteger(r.exit))) bad.push("exit");
  if (!(r.signal === null || typeof r.signal === "string" || Number.isInteger(r.signal))) bad.push("signal");
  if (!nullableString(r.outputDir) || (typeof r.outputDir === "string" && !path.isAbsolute(r.outputDir))) bad.push("outputDir");
  if (!nullableString(r.receipt) || (typeof r.receipt === "string" && !path.isAbsolute(r.receipt))) bad.push("receipt");
  if (typeof r.receiptPersisted !== "boolean") bad.push("receiptPersisted");
  if (r.code !== undefined && (typeof r.code !== "string" || !BROKER_CODE.test(r.code))) bad.push("code");
  if (r.message !== undefined && typeof r.message !== "string") bad.push("message");
  if (r.receiptPending !== undefined && (r.receiptPending !== true || typeof r.requestId !== "string" || !r.requestId || !Number.isInteger(r.exit) || r.receiptPersisted !== false || r.receipt !== null)) bad.push("receiptPending");
  if (bad.length) throw new SeamError("BAD_RESULT_LINE", `the rustright-result line has invalid field(s): ${bad.join(", ")}`);
  return r;
}

export const BROKER_CODE = /^[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+$/;

export function brokerVerdict(receipt) {
  const text = (v) => (typeof v === "string" && v.trim() ? v.split(/\r?\n/).join(" ").trim().slice(0, 600) : null);
  const reap = receipt?.reap && typeof receipt.reap === "object" ? receipt.reap : null;
  const reason = text(receipt?.reason);
  const own = text(receipt?.code);
  return {
    status: text(receipt?.status), reason, error: text(receipt?.error),
    code: own && BROKER_CODE.test(own) ? own : reason && BROKER_CODE.test(reason) ? reason : null,
    failed: Array.isArray(receipt?.postChecks?.failed) ? receipt.postChecks.failed.filter((x) => typeof x === "string") : [],
    unreaped: reap?.reaped === false, reap,
  };
}

const ENDED_BY_BROKER = new Set(["CANCELLED", "TIMED_OUT", "REJECTED"]);
const brokerWords = (v) => [v.error, v.reason && v.reason !== v.error ? `reason ${v.reason}` : null].filter(Boolean).join("; ");

export function snapshotNotConfirmed(receipt) {
  const v = brokerVerdict(receipt); const said = brokerWords(v);
  if (v.unreaped) return { code: "RK_PROCESS_REAP_PENDING", detail: `the broker could not prove the job's process tree stopped (reap ${typeof v.reap.status === "string" ? v.reap.status : "not complete"}${typeof v.reap.reason === "string" && v.reap.reason ? `: ${v.reap.reason}` : ""}), so it did not verify the snapshot; nothing here says the snapshot changed${said ? ` (broker: ${said})` : ""}` };
  if (ENDED_BY_BROKER.has(v.status)) return { code: v.code ?? `RK_JOB_${v.status}`, detail: `the broker ended the job ${v.status}${said ? ` (${said})` : ""} and did not verify the snapshot` };
  return { code: "RK_SNAPSHOT_CHANGED", detail: `the broker found the snapshot changed during the job${said ? ` (broker: ${said})` : ""}` };
}

export function readSeamReceipt(file, { commit, tree, classA = null, expect = null, requestId = null, fsApi = fs } = {}) {
  let text;
  try { text = fsApi.readFileSync(file, "utf8"); } catch (e) { return { receipt: null, sha256: null, problems: [`receipt ${file} cannot be read (${e.code ?? e.message})`] }; }
  let receipt;
  try { receipt = JSON.parse(text); } catch (e) { return { receipt: null, sha256: null, problems: [`receipt ${file} is not JSON (${e.message})`] }; }
  const problems = [];
  const g = receipt?.gate;
  if (!g || typeof g !== "object") problems.push("receipt has no gate object");
  else {
    if (g.commit !== commit) problems.push(`receipt gate.commit ${JSON.stringify(g.commit)} is not this run's ${commit}`);
    if (tree !== null && g.tree !== tree) problems.push(`receipt gate.tree ${JSON.stringify(g.tree)} is not this run's ${tree}`);
    if (classA !== null && !samePath(g.classA, classA)) problems.push(`receipt gate.classA ${JSON.stringify(g.classA)} is not the verdict this request named`);
    if (g.snapshotUnchanged !== true) problems.push(`${snapshotNotConfirmed(receipt).detail} (gate.snapshotUnchanged is not true)`);
  }
  if (receipt && Object.hasOwn(receipt, "testExecutables") && receipt.testExecutables !== null && !Array.isArray(receipt.testExecutables)) problems.push("receipt testExecutables is neither a list nor null");
  if (expect) {
    const payload = receipt?.provenance?.payload; const req = payload?.request;
    if (!req || typeof req !== "object") problems.push("receipt names no admitted request (provenance.payload.request), so it cannot be tied to this row");
    else {
      if (JSON.stringify(req.requestedArgv) !== JSON.stringify(expect.argv)) problems.push(`receipt requestedArgv ${JSON.stringify(req.requestedArgv)} is not the argv this row sent ${JSON.stringify(expect.argv)}`);
      if (!samePath(req.workspace, expect.cwd)) problems.push(`receipt workspace ${JSON.stringify(req.workspace)} is not the directory this row ran in ${JSON.stringify(expect.cwd)}`);
      if ((expect.adapter ?? null) !== (req.adapter ?? null)) problems.push(`receipt adapter ${JSON.stringify(req.adapter ?? null)} is not this row's ${JSON.stringify(expect.adapter ?? null)}`);
    }
    if (requestId !== null && payload?.jobId !== requestId) problems.push(`receipt jobId ${JSON.stringify(payload?.jobId)} is not the request id ${JSON.stringify(requestId)} the client reported`);
  }
  return { receipt, sha256: crypto.createHash("sha256").update(text).digest("hex"), problems };
}

export function classifyToolDeath({ status, signal = null, platform = process.platform } = {}) {
  if (typeof signal === "string" ? signal !== "" : (Number.isInteger(signal) && signal !== 0)) return { code: "SIGNAL", detail: `was stopped by signal ${signal}` };
  if (status === null || status === undefined) return { code: "CRASH", detail: "ended with no exit status (it was killed or crashed)" };
  if (platform === "win32" && Number.isInteger(status) && status >= -0x80000000 && status <= 0xFFFFFFFF && (status >>> 0) >= 0xC0000000) return { code: "CRASH", detail: `crashed with the Windows exit status 0x${(status >>> 0).toString(16).toUpperCase()}` };
  return null;
}

export function judgeSeamOutcome({ child, stderr, commit, tree, classA = null, expect = null, fsApi = fs, acceptPending = false }) {
  let result;
  try { result = parseResultLine(stderr); } catch (e) { return { status: "fail", code: e.code, detail: e.message, result: null, evidence: null }; }
  if (result.code) {
    if (result.requestId === null) return { status: "fail", code: result.code, detail: `the broker refused or the client failed before anything was admitted: ${result.message ?? result.code}`, result, evidence: null };
    if (result.receiptPersisted && typeof result.receipt === "string") {
      const named = readSeamReceipt(result.receipt, { commit, tree: null, fsApi });
      if (named.receipt) {
        const v = brokerVerdict(named.receipt); const said = brokerWords(v);
        const receiptRead = receiptIsTerminalFor(named.receipt, result.requestId) && receiptProvesTreeGone(named.receipt);
        return { status: "fail", code: v.code ?? result.code, detail: `the broker ended request ${result.requestId}${v.status ? ` ${v.status}` : ""} without running the command: ${said || (result.message ?? result.code)}`, result, evidence: null, receiptRead };
      }
    }
    return { status: "fail", code: result.code, detail: `the client failed after request ${result.requestId} was admitted (${result.message ?? result.code}); the job's state in the broker is unknown`, result, evidence: null };
  }
  // RUSTRIGHT_RETURN_AT_EXIT: the client left at the broker's EXITED event (process gone, tree reaped). Nothing is proved yet: the row stays
  // unsettled until its receipt is read by id (`rustright receipt <id>`, settleSeamReceipt) before the stage closes.
  // Only a caller that asked for it (acceptPending) and settles the receipt later may see "pending"; to any other caller a pending line
  // proves nothing and the row fails, so no Class B row or other seam caller can read it as a pass.
  if (result.receiptPending === true && !acceptPending) return { status: "fail", code: "RECEIPT_PENDING", detail: `request ${result.requestId} returned before its receipt, which this caller did not ask for; the row proves nothing`, result, evidence: null, receiptRead: false };
  if (result.receiptPending === true) return { status: "pending", code: null, detail: `request ${result.requestId} exited ${result.exit}; its receipt is read by id before the stage closes`, result, evidence: null, receiptRead: false };
  if (result.exit === NOT_EXECUTED_EXIT && result.requestId === null) return { status: "fail", code: "RK_NOT_EXECUTED", detail: "the client reported exit 125 with no request admitted and no code", result, evidence: null };
  if (child && typeof child.signal === "string" && child.signal) return { status: "fail", code: "CLIENT_KILLED", detail: `the client was stopped by ${child.signal} before the row completed`, result, evidence: null };
  if (!result.receiptPersisted || typeof result.receipt !== "string") return { status: "fail", code: "RECEIPT_MISSING", detail: "the broker left no durable receipt for this request; without it the row proves nothing", result, evidence: null };
  const read = readSeamReceipt(result.receipt, { commit, tree, classA, expect, requestId: result.requestId, fsApi });
  const receiptRead = receiptIsTerminalFor(read.receipt, result.requestId) && receiptProvesTreeGone(read.receipt);
  if (read.problems.length) return { status: "fail", code: read.receipt?.gate && read.receipt.gate.snapshotUnchanged === false ? snapshotNotConfirmed(read.receipt).code : "RECEIPT_MISMATCH", detail: read.problems.join("; "), result, evidence: null, receiptRead };
  const evidence = { receiptSha256: read.sha256, receiptPath: result.receipt, requestId: result.requestId, outputDir: result.outputDir, targetTriple: typeof read.receipt.targetTriple === "string" && read.receipt.targetTriple ? read.receipt.targetTriple : null, testExecutables: Array.isArray(read.receipt.testExecutables) ? read.receipt.testExecutables : null, testExecutablesReason: typeof read.receipt.testExecutablesReason === "string" ? read.receipt.testExecutablesReason : null, receiptStatus: typeof read.receipt.status === "string" ? read.receipt.status : null, gate: read.receipt.gate };
  const post = brokerVerdict(read.receipt);
  if (post.failed.length) return { status: "fail", code: post.code ?? "RK_BROKER_POST_CHECK", detail: `the broker failed the job on its own check(s) ${post.failed.join(", ")} after the command exited ${result.exit}${brokerWords(post) ? `: ${brokerWords(post)}` : ""}`, result, evidence: null, receiptRead };
  if (child && Number.isInteger(child.status) && result.exit !== null && child.status !== result.exit) return { status: "fail", code: "RESULT_EXIT_MISMATCH", detail: `the client exited ${child.status} but its result line says ${result.exit}`, result, evidence, receiptRead };
  if (result.exit !== 0 || result.signal) {
    const death = classifyToolDeath({ status: result.exit, signal: result.signal });
    if (death) return { status: "fail", code: death.code, detail: `the command ${death.detail}`, result, evidence, receiptRead };
    return { status: "fail", code: "EXIT", detail: `exit ${result.exit}`, result, evidence, receiptRead };
  }
  if (read.receipt.status !== "SUCCEEDED") return { status: "fail", code: "RECEIPT_NOT_SUCCEEDED", detail: `the command exited 0 but the broker finished the job ${JSON.stringify(read.receipt.status ?? null)}, not SUCCEEDED`, result, evidence, receiptRead };
  return { status: "pass", code: null, detail: null, result, evidence, receiptRead };
}

// A process's own identity never changes, and on Windows the probe costs seconds (a PowerShell start), so the real probe of
// this very process is answered once when the caller opts in with memoSelf (the lock paths do; tests with fakes do not).
const selfIdentityMemo = new Map();
export function processIdentity(pid = process.pid, { platform = process.platform, spawnSync = null, readFile = (f) => fs.readFileSync(f, "utf8"), memoSelf = false } = {}) {
  if (memoSelf && pid === process.pid) {
    const key = `${platform}:${pid}`;
    if (selfIdentityMemo.has(key)) return selfIdentityMemo.get(key);
    const found = processIdentity(pid, { platform, spawnSync, readFile });
    if (found !== null) selfIdentityMemo.set(key, found);
    return found;
  }
  if (!Number.isInteger(pid) || pid <= 0) return null;
  if (platform === "darwin") {
    if (typeof spawnSync !== "function") return null;
    const r = spawnSync("/bin/ps", ["-o", "lstart=", "-p", String(pid)], { env: { LC_ALL: "C", LANG: "C", PATH: "/bin:/usr/bin" }, encoding: "utf8" });
    const lstart = String(r?.stdout ?? "").trim();
    return r && r.status === 0 && lstart ? `darwin:${pid}:${lstart}` : null;
  }
  if (platform === "linux") {
    let text; try { text = readFile(`/proc/${pid}/stat`); } catch { return null; }
    const close = text.lastIndexOf(")"); if (close < 0) return null;
    const start = text.slice(close + 1).trim().split(/\s+/)[19];
    return start && /^\d+$/.test(start) ? `linux:${pid}:${start}` : null;
  }
  if (platform === "win32") {
    if (typeof spawnSync !== "function") return null;
    const r = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `$p = Get-CimInstance Win32_Process -Filter "ProcessId=${pid}"; if ($p) { [DateTimeOffset]::new($p.CreationDate.ToUniversalTime()).ToUnixTimeMilliseconds() }`], { encoding: "utf8", windowsHide: true });
    const ms = String(r?.stdout ?? "").trim();
    return r && r.status === 0 && /^\d+$/.test(ms) ? `win32:${pid}:${ms}` : null;
  }
  return null;
}

export function parseIdentity(text) {
  const m = /^(darwin|linux|win32):(\d+):(.+)$/.exec(String(text ?? ""));
  if (!m) return null;
  const pid = Number(m[2]);
  return Number.isInteger(pid) && pid > 0 ? { platform: m[1], pid, start: m[3] } : null;
}

export const SNAPSHOT_STATUS_SCHEMA = "rustright.snapshot-status/1";

export function snapshotStatusMessage({ protocol, runtime, snapshot, owner }) {
  if (typeof protocol !== "string" || !protocol || typeof snapshot !== "string" || !path.isAbsolute(snapshot)) throw new SeamError("STATUS", "a snapshot status query needs the protocol and the absolute snapshot path");
  if (!owner || !Number.isInteger(owner.pid) || typeof owner.identity !== "string" || typeof owner.commit !== "string" || typeof owner.token !== "string") throw new SeamError("STATUS", "a snapshot status query needs the lock's { pid, identity, commit, token }");
  return { type: "SNAPSHOT_STATUS", protocol, runtime, snapshot, owner: { pid: owner.pid, identity: owner.identity, commit: owner.commit, token: owner.token } };
}

export function snapshotStatusAllowsReclaim(reply, { snapshot, owner }) {
  if (!reply || typeof reply !== "object" || reply.type !== "SNAPSHOT_STATUS" || reply.schema !== SNAPSHOT_STATUS_SCHEMA) return false;
  if (reply.snapshot !== snapshot || !reply.owner || typeof reply.owner !== "object") return false;
  for (const k of ["pid", "identity", "commit", "token"]) if (reply.owner[k] !== owner[k]) return false;
  return reply.state === "IDLE";
}

const STATUS_SCRIPT = `const net=require("node:net");const [endpoint,msg,timeout,want]=process.argv.slice(1);const c=net.connect({path:endpoint});let buf="";const t=setTimeout(()=>process.exit(3),Number(timeout));const done=(line)=>{process.stdout.write(line);clearTimeout(t);c.destroy();process.exit(0);};c.on("connect",()=>c.write(msg+"\\n"));c.on("data",(d)=>{buf+=d;let i;while((i=buf.indexOf("\\n"))>=0){const line=buf.slice(0,i);buf=buf.slice(i+1);let f=null;try{f=JSON.parse(line);}catch{continue;}if(!f||typeof f!=="object")continue;if(f.type===want||(f.type==="RESULT"&&f.status==="REJECTED"))done(line);}});c.on("error",()=>process.exit(2));c.on("close",()=>process.exit(4));`;

export function snapshotStatusSync({ endpoint, message, timeoutMs = 10_000, want = "SNAPSHOT_STATUS", execFileSync = nodeExecFileSync, execPath = process.execPath }) {
  if (typeof endpoint !== "string" || !endpoint) return null;
  let out;
  try { out = execFileSync(execPath, ["-e", STATUS_SCRIPT, endpoint, JSON.stringify(message), String(timeoutMs), String(want)], { encoding: "utf8", timeout: timeoutMs + 2_000, stdio: ["ignore", "pipe", "ignore"], windowsHide: true }); }
  catch { return null; }
  try { const reply = JSON.parse(String(out).trim()); return reply && typeof reply === "object" ? reply : null; } catch { return null; }
}

export function snapshotLockBody({ pid = process.pid, identity, commit }) {
  if (!SHA1.test(String(commit ?? ""))) throw new SeamError("LOCK", `commit ${JSON.stringify(commit)} is not a full sha`);
  const parsed = parseIdentity(identity);
  if (!parsed || parsed.pid !== pid) throw new SeamError("LOCK", `identity ${JSON.stringify(identity)} is not this process's identity`);
  return { pid, identity, commit, token: crypto.randomUUID() };
}

export function seamSettled(judged) {
  if (!judged || !judged.result) return false;
  if (judged.receiptRead === true) return true;
  return judged.result.requestId === null && Boolean(judged.result.code);
}

export function receiptProvesTreeGone(receipt) {
  if (!receipt || typeof receipt !== "object") return false;
  const payload = receipt.provenance?.payload;
  const neverSpawned = Object.hasOwn(receipt, "processOwnership") && receipt.processOwnership === null && (receipt.startedAt ?? payload?.startedAt ?? null) === null && (receipt.reap ?? null) === null;
  if (neverSpawned) return true;
  const reap = receipt.reap;
  const reaped = Boolean(reap && typeof reap === "object" && reap.status === "REAPED" && reap.reaped === true);
  return reaped && payload?.descendants?.status === "tree-contained";
}

export function receiptIsTerminalFor(receipt, requestId) {
  if (!receipt || typeof receipt !== "object" || typeof requestId !== "string" || !requestId) return false;
  const payload = receipt.provenance?.payload;
  const ids = [receipt.id, payload?.jobId].filter((v) => typeof v === "string" && v);
  if (!ids.length || ids.some((v) => v !== requestId)) return false;
  const terminal = [receipt.terminalAt, payload?.terminalAt].some((v) => typeof v === "string" && v);
  return terminal;
}
