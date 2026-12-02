import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import { fileURLToPath } from "node:url";
import { scanCrateForSecrets } from "./secret-scan.mjs";
import { skipFromSpec } from "./path-skip.mjs";

// scanCrateForSecrets on its own thread: the same scan and result, with the caller's event loop left free.
if (!isMainThread && workerData?.secretScanThread === true) {
  const { dir, envTemplates, repoRoot, skipSpec } = workerData;
  try { parentPort.postMessage({ ok: true, violations: scanCrateForSecrets(dir, { envTemplates, repoRoot, skip: skipFromSpec(skipSpec) }) }); }
  catch (error) { parentPort.postMessage({ ok: false, message: error?.message ?? String(error), code: error?.code ?? null }); }
}

export function scanSecretsOnThread(dir, { envTemplates = false, repoRoot = dir, skipSpec = null } = {}) {
  return new Promise((resolve, reject) => {
    let settled = false;
    const settle = (fn, value) => { if (!settled) { settled = true; fn(value); } };
    const worker = new Worker(fileURLToPath(import.meta.url), { workerData: { secretScanThread: true, dir, envTemplates, repoRoot, skipSpec } });
    worker.once("message", (m) => (m.ok ? settle(resolve, m.violations) : settle(reject, Object.assign(new Error(m.message), m.code ? { code: m.code } : {}))));
    worker.once("error", (error) => settle(reject, error));
    worker.once("exit", (code) => settle(reject, new Error(`the secret-scan thread ended (exit ${code}) without a result`)));
  });
}
