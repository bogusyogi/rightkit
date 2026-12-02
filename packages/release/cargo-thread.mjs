import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import { fileURLToPath } from "node:url";
import { runCargoSync } from "./managed-cargo.mjs";

// One Cargo call run on its own thread: the carried seam call is synchronous, so several of them submitted from
// separate threads reach the broker together and it queues them back to back instead of each waiting for the last.
if (!isMainThread && workerData?.cargoThread === true) {
  const r = runCargoSync(workerData.args, workerData.options);
  parentPort.postMessage({
    status: r.status ?? null, signal: r.signal ?? null, stdout: String(r.stdout ?? ""), stderr: String(r.stderr ?? ""),
    ...(typeof r.outputDir === "string" ? { outputDir: r.outputDir } : {}),
    ...(r.refusal ? { refusal: r.refusal } : {}),
    error: r.error ? { message: r.error.message, code: r.error.code ?? null } : null,
  });
}

export function runCargoOnThread(args, options) {
  return new Promise((resolve) => {
    let settled = false;
    const done = (result) => { if (!settled) { settled = true; resolve(result); } };
    let worker;
    try { worker = new Worker(fileURLToPath(import.meta.url), { workerData: { cargoThread: true, args, options } }); }
    catch (error) { done({ status: null, signal: null, stdout: "", stderr: "", error }); return; }
    worker.once("message", (result) => done(result.error ? { ...result, error: Object.assign(new Error(result.error.message), { code: result.error.code }) } : result));
    worker.once("error", (error) => done({ status: null, signal: null, stdout: "", stderr: "", error }));
    worker.once("exit", (code) => done({ status: null, signal: null, stdout: "", stderr: "", error: new Error(`the Cargo thread ended (exit ${code}) without a result`) }));
  });
}
