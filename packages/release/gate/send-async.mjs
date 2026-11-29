// One Cargo call through the broker seam without blocking the process: the asynchronous twin of seam-broker.mjs runSeamCargoCall, so that several
// calls can be with the broker at once. Same argv (`<client> cargo <words>`), same environment preparation (the Class A verdict of the call's own
// directory, the contract-test job tag) and the same judging of the client's result line and receipt (gate-seam.mjs judgeSeamOutcome), the helpers
// imported rather than copied. Only the spawn differs: `spawn` of background-process.mjs (windowsHide), output collected as it arrives.
import fs from "node:fs";
import { CLASS_A_ENV, GATE_COMMIT_ENV, RECEIPT_NONCE_ENV, contractJobTag, judgeSeamOutcome, recordContractJob, seamSettled } from "../gate-seam.mjs";
import { seamEnvPresent, verdictForCwd } from "../seam-broker.mjs";
import { spawn as hiddenSpawn } from "../background-process.mjs";

const MAX_BUFFER = 1 << 28;

/** Spawns `client argv` and resolves to a spawnSync-shaped { status, signal, stdout, stderr, error }. `signal` (AbortSignal): kills the client; the result says `aborted`. */
function spawnCollect(client, argv, { cwd, env, spawn = hiddenSpawn, maxBuffer = MAX_BUFFER, signal = null }) {
  return new Promise((resolve) => {
    let child;
    try { child = spawn(client, argv, { cwd, env, stdio: ["pipe", "pipe", "pipe"] }); } catch (error) { resolve({ status: null, signal: null, stdout: "", stderr: "", error }); return; }
    const out = []; const err = []; let size = 0; let done = false; let aborted = false; let overflow = null;
    const finish = (r) => { if (done) return; done = true; signal?.removeEventListener?.("abort", onAbort); resolve({ aborted, ...r }); };
    const onAbort = () => { aborted = true; try { child.kill(); } catch { /* already gone */ } };
    const take = (list) => (chunk) => { size += chunk.length; if (size > maxBuffer) { if (!overflow) { overflow = Object.assign(new Error("spawn ENOBUFS"), { code: "ENOBUFS" }); try { child.kill(); } catch { /* gone */ } } return; } list.push(chunk); };
    child.stdout?.on("data", take(out)); child.stderr?.on("data", take(err));
    child.on("error", (error) => finish({ status: null, signal: null, stdout: Buffer.concat(out).toString("utf8"), stderr: Buffer.concat(err).toString("utf8"), error }));
    child.on("close", (status, sig) => finish({ status, signal: sig, stdout: Buffer.concat(out).toString("utf8"), stderr: Buffer.concat(err).toString("utf8"), error: overflow }));
    child.stdin?.on("error", () => {}); child.stdin?.end();
    if (signal) { if (signal.aborted) onAbort(); else signal.addEventListener("abort", onAbort, { once: true }); }
  });
}

/**
 * `{ result, ledger }` exactly as runSeamCargoCall returns them, for one cargo call: `words` are the arguments after `cargo`.
 * `signal`: when it aborts before the client is started nothing is sent (ledger "refused", settled); when it aborts while the client runs the client is
 * killed and the call is "unsettled" (code CANCELLED), so the caller keeps the snapshot lock as for any other job that did not settle.
 */
export async function runSeamCargoCallAsync(words, { cwd, env, client = "rustright", signal = null, spawn = hiddenSpawn, fsApi = fs, maxBuffer = MAX_BUFFER }) {
  const argv = ["cargo", ...words];
  const expect = { argv: argv.slice(1), cwd, adapter: null };
  if (!seamEnvPresent(env)) throw new TypeError("seam call: the environment carries no seam (RUSTRIGHT_GATE_COMMIT and RUSTRIGHT_CLASS_A)");
  const refused = (code, message) => ({ result: { status: 125, signal: null, stdout: "", stderr: `rightkit-gate: ${code}: ${message}\n`, error: null, refusal: { code, message } }, ledger: { status: "refused", settled: true, code, message } });
  if (signal?.aborted) return refused("CANCELLED", "the run was stopped before this call was sent; nothing was submitted");
  let classA;
  try { classA = verdictForCwd(env, cwd, { fsApi }); }
  catch (error) { return refused("RK_SEAM_VERDICT", `the Class A verdict for ${cwd} cannot be named (${error.message}); nothing was submitted`); }
  env = { ...env, [CLASS_A_ENV]: classA };
  let tag = null;
  try { tag = contractJobTag(env); }
  catch (error) { return refused("RK_CONTRACT_RUN", `${error.message}; nothing was submitted`); }
  delete env[RECEIPT_NONCE_ENV];
  if (tag) env[RECEIPT_NONCE_ENV] = tag.nonce;
  const r = await spawnCollect(client, argv, { cwd, env, spawn, maxBuffer, signal });
  if (r.aborted) { const message = "the client was stopped while the call was with the broker; the job may still be running"; return { result: { status: 1, signal: r.signal ?? null, stdout: "", stderr: `rightkit-gate: CANCELLED: ${message}\n`, error: null, refusal: { code: "CANCELLED", message } }, ledger: { status: "unsettled", settled: false, code: "CANCELLED", message } }; }
  if (r.error) return { result: { status: 1, signal: null, stdout: "", stderr: String(r.error.message ?? r.error), error: r.error, refusal: { code: "SPAWN_ERROR", message: String(r.error.message ?? r.error) } }, ledger: { status: "unsettled", settled: false, code: "SPAWN_ERROR" } };
  const judged = judgeSeamOutcome({ child: r, stderr: r.stderr ?? "", commit: env[GATE_COMMIT_ENV], tree: null, classA, expect });
  const pass = judged.status === "pass";
  const preAdmissionRefusal = Boolean(judged.result) && !judged.evidence && judged.receiptRead !== true && judged.result.requestId === null;
  const settled = seamSettled(judged);
  const status = pass ? (r.status ?? 0) : (Number.isInteger(r.status) && r.status !== 0 ? r.status : (preAdmissionRefusal ? 125 : 1));
  const evidence = judged.evidence ? { outputDir: judged.evidence.outputDir, targetTriple: judged.evidence.targetTriple, requestId: judged.evidence.requestId, receipt: judged.evidence.receiptPath, receiptSha256: judged.evidence.receiptSha256 } : {};
  if (tag) { try { recordContractJob(tag, { argv, cwd, requestId: evidence.requestId ?? judged.result?.requestId ?? null, receipt: evidence.receipt ?? null, receiptSha256: evidence.receiptSha256 ?? null, status }, { fsApi }); } catch { /* the contract test finds the job missing from its list and fails the run */ } }
  return {
    result: { status, signal: r.signal ?? null, stdout: r.stdout ?? "", stderr: r.stderr ?? "", error: null, ...evidence, ...(pass ? {} : { refusal: { code: judged.code, message: judged.detail } }) },
    ledger: { status: pass ? "verified" : !settled ? "unsettled" : preAdmissionRefusal ? "refused" : "failed", settled, ...(pass ? {} : { code: judged.code, message: String(judged.detail ?? "").slice(0, 2000) }), ...evidence },
  };
}
