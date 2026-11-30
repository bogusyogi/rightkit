// The gate's half of the one gate-broker seam (reset plan docs/plans/2026-11-07-gate-broker-reset.md section 3; rightkit#1536, rustright#235).
//
// The gate writes a Class A verdict for the workspace, takes the snapshot lock for the commit, spawns `rustright cargo <argv>` (or
// `rustright run <adapter-id> -- <argv>`) in the snapshot with RUSTRIGHT_GATE_COMMIT and RUSTRIGHT_CLASS_A set, parses exactly one
// `rustright-result <json>` line from the child's stderr, and reads the durable receipt that line names. No carrier file, no nonce,
// no grant, no lease handle, no signature verified here (CI's publication admission verifies the broker's signature).
//
// Dependency-free (node built-ins only). Every function here is pure or takes its I/O as an argument, so the writer, parser and judge
// are tested without a broker; the integration against the installed broker runs after the cutover (plan section 7, step 4).
import { execFileSync as nodeExecFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

export const CLASS_A_VERDICT_SCHEMA = "rightkit.class-a-verdict/1";
export const GATE_COMMIT_ENV = "RUSTRIGHT_GATE_COMMIT";
export const CLASS_A_ENV = "RUSTRIGHT_CLASS_A";

// ---- a contract-test run tags its broker jobs (loop matrix G26; rustright GB-101) -----------------------------------------------------------------
// The contract test (the retired gate-acceptance.mjs; the twelve-line launcher acceptance-launch.mjs does not use these) launches the gate with these four variables. Every broker job the gate then sends carries a nonce the
// broker signs into the job's receipt, computed from the run, the gate under test, the test step and a random value per call:
//   nonce = sha256( UTF-8 of  runId + "\n" + sealedSha256 + "\n" + step + "\n" + call ), lowercase hex.
// A verifier that holds the contract receipt (which lists runId, sealedSha256 and, per job, step and call) recomputes it and requires it to be
// the nonce the broker signed, so a job receipt from another run or for another gate cannot be passed off as this run's. The names start with
// RK_GATE_ so that no cache key takes them in (deterministic-scans.mjs BUILD_ENV_EXCLUDED): a tagged run hits the same cache as an untagged one.
export const CONTRACT_RUN_ID_ENV = "RK_GATE_CONTRACT_RUN_ID";   // 64 lowercase hex, fresh per contract-test run
export const CONTRACT_SEALED_ENV = "RK_GATE_CONTRACT_SEALED";   // 64 lowercase hex: the sealed gate under test
export const CONTRACT_STEP_ENV = "RK_GATE_CONTRACT_STEP";       // the step label of this gate launch
export const CONTRACT_JOBS_ENV = "RK_GATE_CONTRACT_JOBS";       // absolute path of the file each tagged job is appended to, one JSON line each
export const RECEIPT_NONCE_ENV = "RUSTRIGHT_RECEIPT_NONCE";     // what the broker client reads and the broker signs (GB-101)
const HEX64 = /^[0-9a-f]{64}$/; const STEP = /^[A-Za-z0-9][A-Za-z0-9:._-]{0,63}$/;
/** The nonce of one job of a contract-test run; the single definition both the gate and every verifier use. */
export function contractJobNonce({ runId, sealedSha256, step, call }) {
  if (typeof runId !== "string" || !HEX64.test(runId) || typeof sealedSha256 !== "string" || !HEX64.test(sealedSha256) || typeof step !== "string" || !STEP.test(step) || typeof call !== "string" || !/^[0-9a-f]{32}$/.test(call)) throw new TypeError("contractJobNonce: runId and sealedSha256 are 64 hex, step is a label, call is 32 hex");
  return crypto.createHash("sha256").update(Buffer.from([runId, sealedSha256, step, call].join("\n"), "utf8")).digest("hex");
}
/**
 * The tag for the next broker job when `env` is a contract-test run's: { runId, sealedSha256, step, call, nonce, jobsFile }. null when the run id is
 * not set (an ordinary gate run: nothing changes). A run id with any of the other three missing or malformed throws: a contract-test run never
 * sends an untagged job.
 */
export function contractJobTag(env, { random = () => crypto.randomBytes(16).toString("hex") } = {}) {
  const runId = env?.[CONTRACT_RUN_ID_ENV];
  if (runId === undefined || runId === "") return null;
  const sealedSha256 = env[CONTRACT_SEALED_ENV]; const step = env[CONTRACT_STEP_ENV]; const jobsFile = env[CONTRACT_JOBS_ENV];
  if (!HEX64.test(String(runId)) || !HEX64.test(String(sealedSha256)) || typeof step !== "string" || !STEP.test(step) || typeof jobsFile !== "string" || !path.isAbsolute(jobsFile)) throw new Error(`a contract-test run must name its run id, the sealed gate, the step and an absolute jobs file (${CONTRACT_RUN_ID_ENV}, ${CONTRACT_SEALED_ENV}, ${CONTRACT_STEP_ENV}, ${CONTRACT_JOBS_ENV})`);
  const call = random();
  return { runId, sealedSha256, step, call, nonce: contractJobNonce({ runId, sealedSha256, step, call }), jobsFile };
}
/** Files one tagged job for the contract test to list: appended as one JSON line. `sent` is what was sent (argv, cwd); `outcome` what came back. */
export function recordContractJob(tag, { argv, cwd, requestId = null, receipt = null, receiptSha256 = null, status = null }, { fsApi = fs } = {}) {
  fsApi.appendFileSync(tag.jobsFile, `${JSON.stringify({ schema: "rightkit.contract-job/1", step: tag.step, call: tag.call, nonce: tag.nonce, argv, cwd, requestId, receipt, receiptSha256, status })}\n`);
}
export const RESULT_LINE_PREFIX = "rustright-result ";
/** The exit the client reports when nothing was executed (a refusal, a client failure); an executed command keeps its own exit. */
export const NOT_EXECUTED_EXIT = 125;

const SHA1 = /^[0-9a-f]{40}$/;
const SAFE_WORKSPACE = /^(?:\.|[A-Za-z0-9_@+.-]+(?:\/[A-Za-z0-9_@+.-]+)*)$/;

export class SeamError extends Error {
  constructor(code, message) { super(message); this.code = code; }
}

/** The snapshot-relative workspace path the verdict and the request bind to: `"."` for the root, forward slashes, no `..`. */
export function normalizeWorkspace(cwd) {
  const n = path.posix.normalize(String(cwd ?? ".").split(path.sep).join("/")).replace(/\/+$/, "");
  const out = n === "" || n === "." ? "." : n.replace(/^\.\//, "");
  if (!SAFE_WORKSPACE.test(out) || out.split("/").includes("..")) throw new SeamError("WORKSPACE", `${JSON.stringify(cwd)} is not a snapshot-relative workspace path`);
  return out;
}

/**
 * The Class A verdict for one workspace at one commit, or a SeamError. `scans` is every planned Class A row of the run with its status;
 * the verdict exists only when all of them passed (a cache hit is a pass), so an incomplete or red plan can never publish one.
 */
/** The scope a class A run covered: "full" (no --scope) or the sorted, normalized scope directories. */
export function normalizeScope(scope) {
  if (scope === null || scope === undefined || scope === "full") return "full";
  if (!Array.isArray(scope) || !scope.length) throw new SeamError("VERDICT", `scope ${JSON.stringify(scope)} is neither "full" nor a list of directories`);
  return [...new Set(scope.map((d) => normalizeWorkspace(d)))].sort();
}
const scopeTag = (scope) => (scope === "full" ? "full" : `s${crypto.createHash("sha256").update(scope.join("\0")).digest("hex").slice(0, 12)}`);
/** The verdict's file name: commit, the scope it covers and the workspace it binds. A scoped verdict can never be read under another scope's name. */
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
  // `scope` records what the class A run covered; the broker reads its bound fields only and ignores this one, the gate reads it (verdictForRun).
  return { schema: CLASS_A_VERDICT_SCHEMA, commit, tree, repoKey, workspace: ws, scope: normalizeScope(scope), status: "pass", scans: rows };
}

/** When this gate process started, a second early: a verdict file written at or after it is this run's own. */
const RUN_STARTED_MS = Date.now() - Math.ceil(process.uptime() * 1000) - 1000;
/** Writes a verdict atomically (temp file, rename) with mode 0600 and returns its absolute path. Refuses a relative directory. */
export function writeClassAVerdict(dir, verdict, { fsApi = fs, since = RUN_STARTED_MS, preserveIdentical = false } = {}) {
  if (!path.isAbsolute(dir)) throw new SeamError("VERDICT", `verdict directory ${dir} must be absolute`);
  if (verdict?.schema !== CLASS_A_VERDICT_SCHEMA || verdict.status !== "pass") throw new SeamError("VERDICT", "only a passing verdict of the current schema is written");
  fsApi.mkdirSync(dir, { recursive: true, mode: 0o700 });
  const file = path.join(dir, verdictFileName({ commit: verdict.commit, scope: verdict.scope ?? "full", workspace: verdict.workspace }));
  const body = `${JSON.stringify(verdict)}\n`;
  // The same verdict this run already wrote is not written again (GC-A27 NN02, NN08): a second write moved the file's time past the submission of a job that
  // named it, so the file no longer showed it was there first (acceptance case 1 on 0.6.63, 2026-11-24). A file an earlier run left is always written afresh.
  try { const st = fsApi.statSync(file); if (((preserveIdentical) || st.mtimeMs >= since) && fsApi.readFileSync(file, "utf8") === body) return file; } catch { /* not there yet */ }
  const tmp = `${file}.${process.pid}.${crypto.randomBytes(4).toString("hex")}.tmp`;
  fsApi.writeFileSync(tmp, body, { mode: 0o600 });
  fsApi.renameSync(tmp, file);
  return file;
}

/**
 * The verdict a class B row of `workspace` names, for one run (`seam`: { commit, tree, repoKey, verdictDir, scope }). When this run ran class A itself
 * (`classARows`: every class A row of the run with its status), the verdict is written from those rows for this run's scope; an incomplete or red set
 * throws (classAVerdict). When it did not (a class-B-only run after the door's class A), the verdict of the SAME scope is read, or a full one (a full
 * class A covers any scope), and checked against commit, tree, repository and status; a nested workspace's verdict is derived from it with the same
 * scope. A verdict of another scope is never read: its file name carries its scope. Returns the absolute path; throws SeamError otherwise.
 */
export function verdictForRun({ seam, workspace, classARows = null, fsApi = fs }) {
  const ws = normalizeWorkspace(workspace);
  const scope = normalizeScope(seam.scope);
  if (Array.isArray(classARows)) return writeClassAVerdict(seam.verdictDir, classAVerdict({ commit: seam.commit, tree: seam.tree, repoKey: seam.repoKey, workspace: ws, scans: classARows, scope }), { fsApi });
  // A verdict covers this run when it is full, or when its scope contains every directory of this run's scope (a unit-list class A over many directories
  // covers the compile of any one of them; its closure contains theirs). Exact first, then the smallest covering set, then full; any other is never read.
  const prefix = `class-a-${String(seam.commit).slice(0, 12)}-`;
  let names = [];
  try { names = fsApi.readdirSync(seam.verdictDir).filter((n) => n.startsWith(prefix) && n.endsWith("-root.json") && n.length > prefix.length + "-root.json".length); } catch { names = []; }
  const covering = [];
  for (const name of names) {
    const file = path.join(seam.verdictDir, name);
    let v; try { v = JSON.parse(fsApi.readFileSync(file, "utf8")); } catch { continue; }
    if (v?.schema !== CLASS_A_VERDICT_SCHEMA || v.commit !== seam.commit || v.tree !== seam.tree || v.repoKey !== seam.repoKey || v.status !== "pass" || v.workspace !== "." || !Array.isArray(v.scans) || !v.scans.length) continue;
    let vScope; try { vScope = normalizeScope(v.scope ?? null); } catch { continue; }
    if (name !== verdictFileName({ commit: seam.commit, scope: vScope, workspace: "." })) continue; // a file whose name and recorded scope disagree is not read
    const covers = vScope === "full" || (scope !== "full" && scope.every((d) => vScope.includes(d)));
    if (covers) covering.push({ file, v, vScope, rank: vScope === "full" ? Number.MAX_SAFE_INTEGER : sameScope(vScope, scope) ? 0 : vScope.length });
  }
  covering.sort((a, b) => a.rank - b.rank || (a.file < b.file ? -1 : 1));
  const best = covering[0];
  if (!best) throw new SeamError("VERDICT", `no Class A verdict covering this run's scope (${scope === "full" ? "full" : scope.join(", ")}) for ${String(seam.commit).slice(0, 12)} in ${seam.verdictDir}; class A must run on this snapshot first`);
  if (ws === ".") return best.file;
  // A derived verdict is a pure function of the covering verdict it was read from: an identical file already on disk
  // (written before the first job that named it) keeps its time, so a later stage deriving it again does not move
  // the file past those jobs' submissions (AA01 judges by that order).
  return writeClassAVerdict(seam.verdictDir, classAVerdict({ commit: seam.commit, tree: seam.tree, repoKey: seam.repoKey, workspace: ws, scans: best.v.scans, scope: best.vScope }), { fsApi, preserveIdentical: true });
}

/** The two variables that carry the seam; nothing else is added to the child's environment by the seam. */
export function seamEnv({ commit, classA }) {
  if (!SHA1.test(String(commit ?? ""))) throw new SeamError("SEAM", `commit ${JSON.stringify(commit)} is not a full sha`);
  if (typeof classA !== "string" || !path.isAbsolute(classA)) throw new SeamError("SEAM", `the Class A verdict path must be absolute (${JSON.stringify(classA)})`);
  return { [GATE_COMMIT_ENV]: commit, [CLASS_A_ENV]: classA };
}

const nullableString = (v) => v === null || typeof v === "string";

/** Whether two absolute paths name the same file: Windows' extended `\\?\` prefix dropped, separators and case normalized there, resolved everywhere. */
export function samePath(a, b, platform = process.platform) {
  if (typeof a !== "string" || typeof b !== "string") return false;
  const norm = (p) => {
    let s = p.replace(/^\\\\\?\\UNC\\/i, "\\\\").replace(/^\\\\\?\\/, "");
    if (platform === "win32") { s = path.win32.resolve(s).replace(/\//g, "\\").toLowerCase(); return s; }
    return path.posix.normalize(s);
  };
  return norm(a) === norm(b);
}

/**
 * Exactly one `rustright-result <json>` line in the child's stderr: the result. None (the child was killed before it replied, or an
 * old client ran) or several is a failure of the row, never a success and never a retry.
 */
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
  if (!(r.signal === null || typeof r.signal === "string" || Number.isInteger(r.signal))) bad.push("signal"); // the broker writes the signal number, node the name
  if (!nullableString(r.outputDir) || (typeof r.outputDir === "string" && !path.isAbsolute(r.outputDir))) bad.push("outputDir");
  if (!nullableString(r.receipt) || (typeof r.receipt === "string" && !path.isAbsolute(r.receipt))) bad.push("receipt");
  if (typeof r.receiptPersisted !== "boolean") bad.push("receiptPersisted");
  if (r.code !== undefined && (typeof r.code !== "string" || !BROKER_CODE.test(r.code))) bad.push("code");
  if (r.message !== undefined && typeof r.message !== "string") bad.push("message");
  if (bad.length) throw new SeamError("BAD_RESULT_LINE", `the rustright-result line has invalid field(s): ${bad.join(", ")}`);
  return r;
}

/**
 * A code as the broker writes one: upper-case words joined by underscores (RK_SNAPSHOT_LOCK, CACHE_ADMISSION_BLOCKED, TOOL_CHANGED). The
 * earlier pattern allowed a two or three letter first word only, so a result line carrying either of the last two was rejected whole.
 */
export const BROKER_CODE = /^[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+$/;

/**
 * What the broker recorded about a job, from the receipt fields its producer writes (rustright finish_impl.rs): `status`, `reason`,
 * `error`, `code`, `postChecks.failed` and `reap`. Returns { status, reason, error, code, failed, unreaped, reap }; every field is null,
 * empty or false when the receipt does not carry it. `code` is the receipt's own code, or its reason when the reason is a code (a job
 * refused after admission carries its code only there: service.rs Details::rejected).
 */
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

/**
 * Why `gate.snapshotUnchanged` is not true, in the broker's own terms. The broker clears that flag in three cases and only one of them is
 * a changed snapshot: it could not prove the job's process tree stopped (so it did not look), it ended the job itself (cancelled, timed
 * out, rejected), or the tree really differs. The gate used to say "the snapshot changed" for all three (Mac, 2026-11-17: a failed process
 * listing after a compile that exited 0 was reported that way for 1,232 rows).
 */
export function snapshotNotConfirmed(receipt) {
  const v = brokerVerdict(receipt); const said = brokerWords(v);
  if (v.unreaped) return { code: "RK_PROCESS_REAP_PENDING", detail: `the broker could not prove the job's process tree stopped (reap ${typeof v.reap.status === "string" ? v.reap.status : "not complete"}${typeof v.reap.reason === "string" && v.reap.reason ? `: ${v.reap.reason}` : ""}), so it did not verify the snapshot; nothing here says the snapshot changed${said ? ` (broker: ${said})` : ""}` };
  if (ENDED_BY_BROKER.has(v.status)) return { code: v.code ?? `RK_JOB_${v.status}`, detail: `the broker ended the job ${v.status}${said ? ` (${said})` : ""} and did not verify the snapshot` };
  return { code: "RK_SNAPSHOT_CHANGED", detail: `the broker found the snapshot changed during the job${said ? ` (broker: ${said})` : ""}` };
}

/**
 * The receipt the result line names, read directly, with its postconditions judged against this request: `gate.commit`, `gate.tree`
 * and `gate.classA` must be this run's, `gate.snapshotUnchanged` must be true. Returns { receipt, sha256, problems }.
 */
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
    // `tree: null` means the caller does not know the tree (a stage child that has only the commit): the commit binding stands, the tree is not compared.
    if (tree !== null && g.tree !== tree) problems.push(`receipt gate.tree ${JSON.stringify(g.tree)} is not this run's ${tree}`);
    if (classA !== null && !samePath(g.classA, classA)) problems.push(`receipt gate.classA ${JSON.stringify(g.classA)} is not the verdict this request named`);
    if (g.snapshotUnchanged !== true) problems.push(`${snapshotNotConfirmed(receipt).detail} (gate.snapshotUnchanged is not true)`);
  }
  if (receipt && Object.hasOwn(receipt, "testExecutables") && receipt.testExecutables !== null && !Array.isArray(receipt.testExecutables)) problems.push("receipt testExecutables is neither a list nor null");
  // The request the broker admitted, from the fields its producer already writes (provenance.payload: jobId and request.{requestedArgv, workspace, adapter}; no second copy
  // is invented): compared with what this invocation sent, without verifying the signature (CI authenticates the same fields). A receipt that names no request, or another
  // command, directory, adapter or job, is not this row's.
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

/**
 * One verdict for the row from the child's exit, its result line and its receipt. Order: a refusal or client failure (code present, or
 * exit 125 with nothing admitted) fails with that code; a success without a durable receipt fails; the receipt's postconditions are read
 * next and fail the row even when the command exited 0 (a postcondition failure also makes the client exit 125 while `result.exit` keeps
 * the executed command's exit, so this comes before the exit comparison); then a client exit that disagrees with its line; then an
 * executed command that failed keeps its exit as code EXIT; otherwise pass, with the evidence downstream reads (outputDir,
 * testExecutables, receipt digest).
 */
/**
 * G11: whether a finished tool died instead of giving a verdict: null when it exited normally (any integer exit that is not an NTSTATUS crash), else
 * `{ code: "SIGNAL" | "CRASH", detail }`. SIGNAL: a signal name or number. CRASH: no exit status at all, or on Windows an NTSTATUS exit
 * (0xC0000000 and above, also as the negative 32-bit number). Neither is ever stored as a deterministic failure.
 */
export function classifyToolDeath({ status, signal = null, platform = process.platform } = {}) {
  if (typeof signal === "string" ? signal !== "" : (Number.isInteger(signal) && signal !== 0)) return { code: "SIGNAL", detail: `was stopped by signal ${signal}` };
  if (status === null || status === undefined) return { code: "CRASH", detail: "ended with no exit status (it was killed or crashed)" };
  if (platform === "win32" && Number.isInteger(status) && status >= -0x80000000 && status <= 0xFFFFFFFF && (status >>> 0) >= 0xC0000000) return { code: "CRASH", detail: `crashed with the Windows exit status 0x${(status >>> 0).toString(16).toUpperCase()}` };
  return null;
}

export function judgeSeamOutcome({ child, stderr, commit, tree, classA = null, expect = null, fsApi = fs }) {
  let result;
  try { result = parseResultLine(stderr); } catch (e) { return { status: "fail", code: e.code, detail: e.message, result: null, evidence: null }; }
  if (result.code) {
    if (result.requestId === null) return { status: "fail", code: result.code, detail: `the broker refused or the client failed before anything was admitted: ${result.message ?? result.code}`, result, evidence: null };
    // Admitted, then ended without an executed command. The client puts a code on the line only when the terminal event or the receipt has a
    // `code` field, and falls back to RK_CLIENT_ERROR otherwise (rustright-cli cli.rs gate_result); the broker writes the code of a job it
    // refused after admission into the receipt's `reason`. So the receipt is read here: it names the real code, and when it is the terminal
    // record of this request the job is over and the caller may release what it holds.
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
  if (result.exit === NOT_EXECUTED_EXIT && result.requestId === null) return { status: "fail", code: "RK_NOT_EXECUTED", detail: "the client reported exit 125 with no request admitted and no code", result, evidence: null };
  // A client the gate killed (its own timeout, a cancel) proves nothing whatever its line says: the line may predate the kill or belong to a job the broker went on to cancel.
  if (child && typeof child.signal === "string" && child.signal) return { status: "fail", code: "CLIENT_KILLED", detail: `the client was stopped by ${child.signal} before the row completed`, result, evidence: null };
  if (!result.receiptPersisted || typeof result.receipt !== "string") return { status: "fail", code: "RECEIPT_MISSING", detail: "the broker left no durable receipt for this request; without it the row proves nothing", result, evidence: null };
  const read = readSeamReceipt(result.receipt, { commit, tree, classA, expect, requestId: result.requestId, fsApi });
  // `receiptRead`: the receipt is the terminal record of THIS request's job (receiptIsTerminalFor): then the job is over even when its postconditions fail (the evidence
  // is withheld, the row is settled). A receipt that merely parses, or names another job, proves nothing about the job this client submitted.
  const receiptRead = receiptIsTerminalFor(read.receipt, result.requestId) && receiptProvesTreeGone(read.receipt);
  if (read.problems.length) return { status: "fail", code: read.receipt?.gate && read.receipt.gate.snapshotUnchanged === false ? snapshotNotConfirmed(read.receipt).code : "RECEIPT_MISMATCH", detail: read.problems.join("; "), result, evidence: null, receiptRead };
  const evidence = { receiptSha256: read.sha256, receiptPath: result.receipt, requestId: result.requestId, outputDir: result.outputDir, targetTriple: typeof read.receipt.targetTriple === "string" && read.receipt.targetTriple ? read.receipt.targetTriple : null, testExecutables: Array.isArray(read.receipt.testExecutables) ? read.receipt.testExecutables : null, testExecutablesReason: typeof read.receipt.testExecutablesReason === "string" ? read.receipt.testExecutablesReason : null, receiptStatus: typeof read.receipt.status === "string" ? read.receipt.status : null, gate: read.receipt.gate };
  // A job the broker failed on a check of its own after the command exited (its toolchain identity, for one) keeps the command's exit in
  // the receipt while the client exits 125. That is the broker's verdict, not a disagreement between the client and its line.
  const post = brokerVerdict(read.receipt);
  if (post.failed.length) return { status: "fail", code: post.code ?? "RK_BROKER_POST_CHECK", detail: `the broker failed the job on its own check(s) ${post.failed.join(", ")} after the command exited ${result.exit}${brokerWords(post) ? `: ${brokerWords(post)}` : ""}`, result, evidence: null, receiptRead };
  if (child && Number.isInteger(child.status) && result.exit !== null && child.status !== result.exit) return { status: "fail", code: "RESULT_EXIT_MISMATCH", detail: `the client exited ${child.status} but its result line says ${result.exit}`, result, evidence, receiptRead };
  if (result.exit !== 0 || result.signal) {
    // G11: a signal, a missing exit or an NTSTATUS crash exit is a tool failure (SIGNAL / CRASH), never the source's verdict, so it is never the code EXIT that a failure store accepts.
    const death = classifyToolDeath({ status: result.exit, signal: result.signal });
    if (death) return { status: "fail", code: death.code, detail: `the command ${death.detail}`, result, evidence, receiptRead };
    return { status: "fail", code: "EXIT", detail: `exit ${result.exit}`, result, evidence, receiptRead };
  }
  // An exit 0 is a pass only for a job the broker finished as SUCCEEDED: a job cancelled or timed out after its process exited 0 keeps that observed exit in its receipt
  // (rustright finish_impl.rs: executed commands keep their actual exit), and its result line says exit 0, but the broker stopped it. Every receipt names its status.
  if (read.receipt.status !== "SUCCEEDED") return { status: "fail", code: "RECEIPT_NOT_SUCCEEDED", detail: `the command exited 0 but the broker finished the job ${JSON.stringify(read.receipt.status ?? null)}, not SUCCEEDED`, result, evidence, receiptRead };
  return { status: "pass", code: null, detail: null, result, evidence, receiptRead };
}

/**
 * The process-birth identity the broker compares a lock holder with (`rustright-process` identity.rs node_identity_token), spelled the
 * same: `darwin:<pid>:<ps lstart>` (LC_ALL=C LANG=C, trimmed), `linux:<pid>:<starttime>` (field 22 of /proc/<pid>/stat),
 * `win32:<pid>:<creation time, Unix ms>`. Null when it cannot be read; a pid alone is never an identity.
 */
export function processIdentity(pid = process.pid, { platform = process.platform, spawnSync = null, readFile = (f) => fs.readFileSync(f, "utf8") } = {}) {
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
    // CIM CreationDate in UTC, as milliseconds since the Unix epoch; the broker's GetProcessTimes value matches it.
    const r = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `$p = Get-CimInstance Win32_Process -Filter "ProcessId=${pid}"; if ($p) { [DateTimeOffset]::new($p.CreationDate.ToUniversalTime()).ToUnixTimeMilliseconds() }`], { encoding: "utf8", windowsHide: true });
    const ms = String(r?.stdout ?? "").trim();
    return r && r.status === 0 && /^\d+$/.test(ms) ? `win32:${pid}:${ms}` : null;
  }
  return null;
}

/** Parses an identity string into { platform, pid, start } or null. */
export function parseIdentity(text) {
  const m = /^(darwin|linux|win32):(\d+):(.+)$/.exec(String(text ?? ""));
  if (!m) return null;
  const pid = Number(m[2]);
  return Number.isInteger(pid) && pid > 0 ? { platform: m[1], pid, start: m[3] } : null;
}

// ---- the broker's proof that a dead holder's snapshot is idle (reset plan section 3; astra 2026-11-09) ------------------------------------
// SNAPSHOT_STATUS { protocol, runtime, snapshot, owner: { pid, identity, commit, token } } -> { type: "SNAPSHOT_STATUS", schema: "rustright.snapshot-status/1",
// snapshot, owner, state: "IDLE" | "BUSY" | "UNKNOWN", reasons: [string] }. Read-only, no lease. Only an exact echo of snapshot and owner with state IDLE
// allows a reclaim; BUSY, UNKNOWN, a different echo, an unreachable broker or any error is "no proof".
export const SNAPSHOT_STATUS_SCHEMA = "rustright.snapshot-status/1";

/** The query for one dead holder's lock (`owner` is the lock body as read). */
export function snapshotStatusMessage({ protocol, runtime, snapshot, owner }) {
  if (typeof protocol !== "string" || !protocol || typeof snapshot !== "string" || !path.isAbsolute(snapshot)) throw new SeamError("STATUS", "a snapshot status query needs the protocol and the absolute snapshot path");
  if (!owner || !Number.isInteger(owner.pid) || typeof owner.identity !== "string" || typeof owner.commit !== "string" || typeof owner.token !== "string") throw new SeamError("STATUS", "a snapshot status query needs the lock's { pid, identity, commit, token }");
  return { type: "SNAPSHOT_STATUS", protocol, runtime, snapshot, owner: { pid: owner.pid, identity: owner.identity, commit: owner.commit, token: owner.token } };
}

/** Whether a reply proves the snapshot idle for exactly this owner. Anything short of that is false. */
export function snapshotStatusAllowsReclaim(reply, { snapshot, owner }) {
  if (!reply || typeof reply !== "object" || reply.type !== "SNAPSHOT_STATUS" || reply.schema !== SNAPSHOT_STATUS_SCHEMA) return false;
  if (reply.snapshot !== snapshot || !reply.owner || typeof reply.owner !== "object") return false;
  for (const k of ["pid", "identity", "commit", "token"]) if (reply.owner[k] !== owner[k]) return false;
  return reply.state === "IDLE";
}

// The broker greets every connection with a HANDSHAKE frame before it answers anything (rustright service.rs emit HANDSHAKE on connect), and may interleave
// other frames; the reader consumes framed lines until the one whose `type` is the answer (SNAPSHOT_STATUS) or the broker's refusal, which is a RESULT frame
// with status REJECTED (rustright helpers_impl.rs: { type: "RESULT", exitCode: 125, status: "REJECTED", error, code? }), within the deadline.
const STATUS_SCRIPT = `const net=require("node:net");const [endpoint,msg,timeout,want]=process.argv.slice(1);const c=net.connect({path:endpoint});let buf="";const t=setTimeout(()=>process.exit(3),Number(timeout));const done=(line)=>{process.stdout.write(line);clearTimeout(t);c.destroy();process.exit(0);};c.on("connect",()=>c.write(msg+"\\n"));c.on("data",(d)=>{buf+=d;let i;while((i=buf.indexOf("\\n"))>=0){const line=buf.slice(0,i);buf=buf.slice(i+1);let f=null;try{f=JSON.parse(line);}catch{continue;}if(!f||typeof f!=="object")continue;if(f.type===want||(f.type==="RESULT"&&f.status==="REJECTED"))done(line);}});c.on("error",()=>process.exit(2));c.on("close",()=>process.exit(4));`;

/**
 * One control query, synchronously (the lock is taken inside the synchronous sync): a child node connects to the broker's socket or pipe, writes the
 * message as one line and returns the frame that answers it (`want`, default SNAPSHOT_STATUS), skipping the HANDSHAKE and any other frame before it; a
 * refusal or error frame is returned as the answer (the caller's judge then says no). Null on any failure (no broker, timeout, bad JSON): no proof.
 */
export function snapshotStatusSync({ endpoint, message, timeoutMs = 10_000, want = "SNAPSHOT_STATUS", execFileSync = nodeExecFileSync, execPath = process.execPath }) {
  if (typeof endpoint !== "string" || !endpoint) return null;
  let out;
  try { out = execFileSync(execPath, ["-e", STATUS_SCRIPT, endpoint, JSON.stringify(message), String(timeoutMs), String(want)], { encoding: "utf8", timeout: timeoutMs + 2_000, stdio: ["ignore", "pipe", "ignore"], windowsHide: true }); }
  catch { return null; }
  try { const reply = JSON.parse(String(out).trim()); return reply && typeof reply === "object" ? reply : null; } catch { return null; }
}

/** The lock body the broker reads (`${snapshot}.lock`): exactly { pid, identity, commit, token }. */
export function snapshotLockBody({ pid = process.pid, identity, commit }) {
  if (!SHA1.test(String(commit ?? ""))) throw new SeamError("LOCK", `commit ${JSON.stringify(commit)} is not a full sha`);
  const parsed = parseIdentity(identity);
  if (!parsed || parsed.pid !== pid) throw new SeamError("LOCK", `identity ${JSON.stringify(identity)} is not this process's identity`);
  return { pid, identity, commit, token: crypto.randomUUID() };
}

/**
 * Whether the job of a judged seam call is settled: positive evidence that nothing of it can still be running (a parsed result line AND either a durable receipt
 * that was read, whatever its postconditions said, or a refusal before admission: a code with no requestId). A missing or bad result line, a missing receipt, a
 * killed client, a spawn error and a client failure after admission (a requestId with no receipt) are not settled. One rule for the door's lock release.
 */
export function seamSettled(judged) {
  if (!judged || !judged.result) return false;
  if (judged.receiptRead === true) return true;
  return judged.result.requestId === null && Boolean(judged.result.code);
}

/**
 * Whether `receipt` is the terminal record of the job `requestId` names: its `id` or its signed `provenance.payload.jobId` is that id, and it carries the time the
 * job ended (`terminalAt`, written by every receipt the broker's finish writes, the forced one included; rustright finish_impl.rs). No request id, no receipt, another
 * job's receipt or one with no terminal time is not proof that this request's job ended.
 */
/**
 * Whether the receipt proves the job's process tree is gone, so nothing of it can still touch the snapshot: either the job never spawned (the broker records
 * `processOwnership: null` and no `startedAt`), or its reap is complete (`reap.status` "REAPED" with `reaped: true`, rustright-process ReapReport::is_complete) AND the
 * broker's signed survivor census says the tree is contained (`provenance.payload.descendants.status` "tree-contained", service.rs descendants_claim). A terminal
 * receipt alone is not that proof: the broker writes a FAILED receipt for a tree it could not reap (finish_impl.rs tree_unreaped), and a forced terminal receipt
 * carries neither field. Anything short of the proof keeps the door's lock (astra, 2026-11-09).
 */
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
