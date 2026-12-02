import fs from "node:fs";
import path from "node:path";
import { resolveBrokerClient } from "./broker-client.mjs";
import { discoverBrokerSocket } from "./managed-roots.mjs";
import { CLASS_A_ENV, CLASS_A_VERDICT_SCHEMA, GATE_COMMIT_ENV, classAVerdict, judgeSeamOutcome, seamSettled, snapshotStatusAllowsReclaim, snapshotStatusMessage, snapshotStatusSync, writeClassAVerdict, contractJobTag, recordContractJob, RECEIPT_NONCE_ENV } from "./gate-seam.mjs";
import { spawnSync as nodeSpawnSync } from "node:child_process";

export const BUILD_CONTROL_PROTOCOL = "rustright.build-control.client.v2";
export const RUNTIME_MANIFEST_FILE = "runtime-manifest.json";
export const HANDSHAKE_PROBE_ID = "runtime-health-probe";
export const RUNTIME_MANIFEST_SCHEMA = "rustright.build-control.runtime.v2";
const LEGACY_RUNTIME_MANIFEST_SCHEMA = "rightkit.build-control.runtime.v2";
const isDigest = (v) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);

export function normalizeRuntimeIdentity(raw) {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw) || ![RUNTIME_MANIFEST_SCHEMA, LEGACY_RUNTIME_MANIFEST_SCHEMA].includes(raw.schema) || typeof raw.version !== "string" || raw.version === "" || !isDigest(raw.clientDigest) || !isDigest(raw.brokerDigest)) return null;
  return { schema: RUNTIME_MANIFEST_SCHEMA, version: raw.version, clientDigest: raw.clientDigest, brokerDigest: raw.brokerDigest };
}

export function parseRuntimeIdentity(text) {
  let doc;
  try { doc = JSON.parse(text); } catch { return { ok: false, problem: "the runtime manifest is not JSON" }; }
  const identity = normalizeRuntimeIdentity(doc);
  return identity ? { ok: true, identity } : { ok: false, problem: "the runtime manifest is not a runtime identity (schema, version, clientDigest and brokerDigest are required)" };
}

export function seamEnvPresent(env) {
  return Boolean(env && typeof env[GATE_COMMIT_ENV] === "string" && /^[0-9a-f]{40}$/.test(env[GATE_COMMIT_ENV]) && typeof env[CLASS_A_ENV] === "string" && path.isAbsolute(env[CLASS_A_ENV]));
}

export const RETURN_AT_EXIT_ENV = "RUSTRIGHT_RETURN_AT_EXIT";

function seamLedgerOf(judged, childStatus) {
  const pass = judged.status === "pass";
  const preAdmissionRefusal = Boolean(judged.result) && !judged.evidence && judged.receiptRead !== true && judged.result.requestId === null;
  const settled = seamSettled(judged);
  const status = pass ? (childStatus ?? 0) : (Number.isInteger(childStatus) && childStatus !== 0 ? childStatus : (preAdmissionRefusal ? 125 : 1));
  const evidence = judged.evidence ? { outputDir: judged.evidence.outputDir, targetTriple: judged.evidence.targetTriple, requestId: judged.evidence.requestId, receipt: judged.evidence.receiptPath, receiptSha256: judged.evidence.receiptSha256 } : {};
  return { pass, status, evidence, ledger: { status: pass ? "verified" : !settled ? "unsettled" : preAdmissionRefusal ? "refused" : "failed", settled, ...(pass ? {} : { code: judged.code, message: String(judged.detail ?? "").slice(0, 2000) }), ...evidence } };
}

// Reads the receipt of a call that returned at exit, by its request id from the broker, and judges it exactly as a call that waited:
// the same receipt, commit, verdict and argv checks, and the exit the client reported at exit must be the receipt's.
export function settleSeamReceipt(row, { client = row?.client ?? "rustright", env = process.env, spawnSync = nodeSpawnSync, maxBuffer = 1 << 24, fsApi = fs } = {}) {
  const { [RETURN_AT_EXIT_ENV]: _early, ...rest } = env ?? {}; void _early;
  const r = spawnSync(client, ["receipt", row.requestId], { cwd: row.cwd, env: rest, stdio: "pipe", encoding: "utf8", maxBuffer, windowsHide: true });
  if (r.error) return { status: "unsettled", settled: false, code: "RECEIPT_UNREAD", message: `the receipt of request ${row.requestId} cannot be read from the broker (${r.error.message ?? r.error})` };
  const judged = judgeSeamOutcome({ child: { status: row.exit, signal: null }, stderr: r.stderr ?? "", commit: row.commit, tree: null, classA: row.classA ?? null, expect: { argv: row.argv, cwd: row.cwd, adapter: row.adapter ?? null }, fsApi });
  if (judged.status === "pending") return { status: "unsettled", settled: false, code: "RECEIPT_UNREAD", message: `the broker answered request ${row.requestId} with no receipt` };
  return seamLedgerOf(judged, row.exit).ledger;
}

// Everything a seam call decides before it sends: the Class A verdict it names, the contract-run tag and the return-at-exit
// switch. A refusal here means nothing was submitted.
function prepareSeamCall(argv, { cwd, env, fsApi = fs, returnAtExit = false }) {
  const isAdapter = argv[0] === "run";
  const expect = { argv: isAdapter ? argv.slice(3) : argv.slice(1), cwd, adapter: isAdapter ? argv[1] : null };
  if (!seamEnvPresent(env)) throw new TypeError("seam call: the environment carries no seam (RUSTRIGHT_GATE_COMMIT and RUSTRIGHT_CLASS_A)");
  let classA;
  try { classA = verdictForCwd(env, cwd, { fsApi }); }
  catch (error) { const message = `the Class A verdict for ${cwd} cannot be named (${error.message}); nothing was submitted`; return { done: { result: { status: 125, signal: null, stdout: "", stderr: `rightkit-gate: RK_SEAM_VERDICT: ${message}\n`, error: null, refusal: { code: "RK_SEAM_VERDICT", message } }, ledger: { status: "refused", settled: true, code: "RK_SEAM_VERDICT", message } } }; }
  env = { ...env, [CLASS_A_ENV]: classA };
  let tag = null;
  try { tag = contractJobTag(env); }
  catch (error) { const message = `${error.message}; nothing was submitted`; return { done: { result: { status: 125, signal: null, stdout: "", stderr: `rightkit-gate: RK_CONTRACT_RUN: ${message}\n`, error: null, refusal: { code: "RK_CONTRACT_RUN", message } }, ledger: { status: "refused", settled: true, code: "RK_CONTRACT_RUN", message } } }; }
  delete env[RECEIPT_NONCE_ENV];
  if (tag) env[RECEIPT_NONCE_ENV] = tag.nonce;
  // A contract-test run records each job with its receipt as the call returns, so it always waits for the receipt.
  const early = returnAtExit === true && !tag;
  delete env[RETURN_AT_EXIT_ENV];
  if (early) env[RETURN_AT_EXIT_ENV] = "1";
  return { env, classA, tag, early, expect };
}

function runSeamCall(argv, { cwd, env, stdio = "pipe", client = "rustright", spawnSync = nodeSpawnSync, maxBuffer = 1 << 28, fsApi = fs, returnAtExit = false }) {
  const prepared = prepareSeamCall(argv, { cwd, env, fsApi, returnAtExit });
  if (prepared.done) return prepared.done;
  const r = spawnSync(client, argv, { cwd, env: prepared.env, stdio: stdio === "inherit" ? ["ignore", "inherit", "pipe"] : "pipe", encoding: "utf8", maxBuffer, windowsHide: true });
  return finishSeamCall(argv, r, prepared, { client, fsApi });
}

// The same call without blocking the gate: the client runs as a child process and the call resolves when it has exited, so a
// stage can keep its next broker job queued while it reads this one's output (GC-A35). Output is always captured.
async function runSeamCallAsync(argv, { cwd, env, client = "rustright", spawnAsync, maxBuffer = 1 << 28, fsApi = fs, returnAtExit = false }) {
  if (typeof spawnAsync !== "function") throw new TypeError("seam call: spawnAsync is required for an asynchronous seam call");
  const prepared = prepareSeamCall(argv, { cwd, env, fsApi, returnAtExit });
  if (prepared.done) return prepared.done;
  const r = await spawnAsync(client, argv, { cwd, env: prepared.env, encoding: "utf8", maxBuffer, windowsHide: true });
  return finishSeamCall(argv, r, prepared, { client, fsApi });
}

function finishSeamCall(argv, r, { env, classA, tag, early, expect }, { client, fsApi }) {
  if (r.error) return { result: { status: 1, signal: null, stdout: "", stderr: String(r.error.message ?? r.error), error: r.error, refusal: { code: "SPAWN_ERROR", message: String(r.error.message ?? r.error) } }, ledger: { status: "unsettled", settled: false, code: "SPAWN_ERROR" } };
  const judged = judgeSeamOutcome({ child: r, stderr: r.stderr ?? "", commit: env[GATE_COMMIT_ENV], tree: null, classA, expect, acceptPending: early });
  if (judged.status === "pending") {
    const exit = judged.result.exit;
    if (Number.isInteger(r.status) && r.status !== exit) {
      const message = `the client exited ${r.status} but its result line says ${exit}`;
      return { result: { status: 1, signal: r.signal ?? null, stdout: r.stdout ?? "", stderr: r.stderr ?? "", error: null, refusal: { code: "RESULT_EXIT_MISMATCH", message } }, ledger: { status: "unsettled", settled: false, code: "RESULT_EXIT_MISMATCH", message, requestId: judged.result.requestId } };
    }
    return {
      result: { status: exit, signal: r.signal ?? null, stdout: r.stdout ?? "", stderr: r.stderr ?? "", error: null, requestId: judged.result.requestId, receiptPending: true },
      ledger: { status: "pending-receipt", settled: false, requestId: judged.result.requestId, exit, commit: env[GATE_COMMIT_ENV], classA, client },
    };
  }
  const { pass, status, evidence, ledger } = seamLedgerOf(judged, r.status);
  if (tag) { try { recordContractJob(tag, { argv, cwd: expect.cwd, requestId: evidence.requestId ?? judged.result?.requestId ?? null, receipt: evidence.receipt ?? null, receiptSha256: evidence.receiptSha256 ?? null, status }, { fsApi }); } catch {  } }
  return {
    result: { status, signal: r.signal ?? null, stdout: r.stdout ?? "", stderr: r.stderr ?? "", error: null, ...evidence, ...(pass ? {} : { refusal: { code: judged.code, message: judged.detail } }) },
    ledger,
  };
}

export function verdictForCwd(env, cwd, { fsApi = fs } = {}) {
  const file = env[CLASS_A_ENV];
  let v; try { v = JSON.parse(fsApi.readFileSync(file, "utf8")); } catch { return file; }
  if (v?.schema !== CLASS_A_VERDICT_SCHEMA || v.status !== "pass" || v.commit !== env[GATE_COMMIT_ENV] || v.workspace !== "." || typeof v.repoKey !== "string") return file;
  const real = (p) => { try { return fsApi.realpathSync.native(p); } catch { return path.resolve(p); } };
  const dataRoot = real(path.dirname(path.dirname(file)));
  let at = real(cwd); let snapshot = null;
  for (;;) {
    if (path.basename(at) === v.repoKey && path.dirname(path.dirname(at)) === dataRoot) { snapshot = at; break; }
    const up = path.dirname(at); if (up === at) break; at = up;
  }
  if (!snapshot) throw new Error(`${cwd} is not inside the snapshot of repository ${v.repoKey} under ${dataRoot}`);
  const rel = path.relative(snapshot, real(cwd)).split(path.sep).filter(Boolean).join("/");
  const ws = rel || ".";
  if (ws === ".") return file;
  return writeClassAVerdict(path.dirname(file), classAVerdict({ commit: v.commit, tree: v.tree, repoKey: v.repoKey, workspace: ws, scans: v.scans, scope: v.scope ?? "full" }), { fsApi });
}

export function runSeamAdapterCall(adapter, args, options = {}) {
  if (typeof adapter !== "string" || !/^[a-z][a-z0-9-]*$/.test(adapter)) throw new TypeError(`runSeamAdapter: ${JSON.stringify(adapter)} is not an adapter id`);
  return runSeamCall(["run", adapter, "--", ...args], options);
}
export function runSeamCargoCall(words, options = {}) { return runSeamCall(["cargo", ...words], options); }
export function runSeamCargoCallAsync(words, options = {}) { return runSeamCallAsync(["cargo", ...words], options); }

export function runSeamAdapter(adapter, args, options = {}) {
  if (!seamEnvPresent(options.env ?? process.env)) throw new TypeError("runSeamAdapter: the environment carries no seam (RUSTRIGHT_GATE_COMMIT and RUSTRIGHT_CLASS_A)");
  return runSeamAdapterCall(adapter, args, { ...options, env: options.env ?? process.env, cwd: options.cwd ?? process.cwd() }).result;
}

const isPipe = (endpoint) => /^\\\\\.\\pipe\\/i.test(String(endpoint));

export function socketProblem(endpoint, o = {}) {
  try {
    const lstat = o?.lstat ?? fs.lstatSync;
    const uid = typeof (o?.uid ?? process.getuid?.()) === "number" ? (o?.uid ?? process.getuid()) : null;
    const link = lstat(endpoint);
    if (link.isSymbolicLink() && uid !== null && link.uid !== uid) return `${endpoint} is a link owned by another user (uid ${link.uid}), so it is not this user's broker`;
    const target = link.isSymbolicLink() ? (o?.realpath ?? fs.realpathSync.native)(endpoint) : endpoint;
    const stat = link.isSymbolicLink() ? lstat(target) : link;
    if (!stat.isSocket()) return `${target === endpoint ? endpoint : `${endpoint} -> ${target}`} is not a socket, so it is not the broker's endpoint`;
    if (uid !== null && stat.uid !== uid) return `${target} is owned by another user (uid ${stat.uid}), so it is not this user's broker`;
    return null;
  } catch (error) { return `cannot connect to the broker at ${endpoint} (${error?.code ?? error?.message ?? error})`; }
}

export function posixAgentShimTarget(text) {
  if (typeof text !== "string" || text.length > 4096 || !text.startsWith("#!")) return null;
  const lines = text.split(/\r?\n/);
  if (!lines.some((line) => /^# rustright\.build-control\.agent-shims\.install\.v\d+$/.test(line.trim()))) return null;
  const exec = lines.map((line) => /^exec '(\/[^']+)' "\$@"$/.exec(line.trim())).find(Boolean);
  return exec ? exec[1] : null;
}

export function runtimeManifestPathOf(exe, { platform = process.platform, read = (file) => fs.readFileSync(file, "utf8"), realpath = fs.realpathSync.native } = {}) {
  let real = exe;
  if (platform !== "win32") {
    try { real = realpath(exe); } catch { real = exe; }
    let shimText = null;
    try { shimText = read(real); } catch { shimText = null; }
    const target = posixAgentShimTarget(shimText);
    if (target) real = target;
  }
  const paths = platform === "win32" ? path.win32 : path.posix;
  return paths.join(paths.dirname(real), RUNTIME_MANIFEST_FILE);
}

export function brokerControlTarget(o, { client = o?.client } = {}) {
  const platform = o?.platform ?? process.platform;
  const env = o?.env ?? process.env;
  const read = o?.readFile ?? ((file) => fs.readFileSync(file, "utf8"));
  if (typeof client !== "string" || !client) return { ok: false, problem: "the RustRight client is not on PATH, so its runtime identity cannot be read" };
  let exe;
  try { exe = resolveBrokerClient(client, { platform, readFile: read }).file; } catch (error) { return { ok: false, problem: `the RustRight client cannot be resolved (${error.message})` }; }
  const manifest = runtimeManifestPathOf(exe, { platform, read, ...(o?.realpath ? { realpath: o.realpath } : {}) });
  let text;
  try { text = read(manifest); } catch (error) { return { ok: false, problem: `cannot read the runtime manifest ${manifest} beside the client (${error?.message ?? error})` }; }
  const identity = parseRuntimeIdentity(text);
  if (!identity.ok) return { ok: false, problem: `${manifest}: ${identity.problem}` };
  let endpoint;
  try { endpoint = (o?.discoverEndpoint ?? discoverBrokerSocket)(env, { platform, exists: fs.existsSync }); } catch (error) { return { ok: false, problem: `the broker endpoint cannot be discovered (${error.message})` }; }
  if (!endpoint) return { ok: false, problem: "no broker endpoint is configured (no explicit socket variable and no broker.sock under a managed control root)" };
  if (platform !== "win32" && !isPipe(endpoint)) {
    const problem = socketProblem(endpoint, o);
    if (problem) return { ok: false, problem };
  }
  return { ok: true, endpoint, identity: identity.identity };
}

export const RECLAIM_QUERY_MS = 60_000;
export function snapshotReclaimJudge({ o, client, snapshotPath, query = snapshotStatusSync, timeoutMs = RECLAIM_QUERY_MS }) {
  if (typeof snapshotPath !== "string" || !path.isAbsolute(snapshotPath)) throw new TypeError("snapshotReclaimJudge: snapshotPath must be absolute");
  const bound = { o, client: typeof client === "string" && client ? client : null, snapshotPath };
  return (holder) => {
    const why = (text) => { try { bound.o?.err?.(`rightkit-gate: note: no reclaim proof for ${bound.snapshotPath}: ${text}`); } catch {  } return false; };
    try {
      if (!bound.client) return why("the RustRight client is not on PATH");
      const target = brokerControlTarget(bound.o, { client: bound.client });
      if (!target.ok) return why(target.problem);
      const message = snapshotStatusMessage({ protocol: BUILD_CONTROL_PROTOCOL, runtime: target.identity, snapshot: bound.snapshotPath, owner: holder });
      const reply = query({ endpoint: target.endpoint, message, timeoutMs });
      return snapshotStatusAllowsReclaim(reply, { snapshot: bound.snapshotPath, owner: holder }) || why(reply ? `the broker answered ${JSON.stringify(reply).slice(0, 600)}` : `the broker gave no answer within ${Math.round(timeoutMs / 1000)} s`);
    } catch (error) { return why(error?.message ?? String(error)); }
  };
}
