// Step 1C pure helpers: L16 main-only, L17 stage timing, L18 QA receipt, broker protocol keying, Class A cap.
import os from "node:os";
export function mainOnlyProblem({ branch = null, env = {}, commitArg = null, checkoutBranch = null } = {}) {
  if (branch === "main") return null;
  // GitHub Actions detached HEAD on main: GITHUB_ACTIONS=true + GITHUB_REF=refs/heads/main
  if (env.GITHUB_ACTIONS === "true" && env.GITHUB_REF === "refs/heads/main") return null;
  // --commit <base> invoked from a main checkout
  if (commitArg && checkoutBranch === "main") return null;
  return `L16: gate runs on main only (branch=${branch ?? "detached"}); carve-outs: GHA detached HEAD on refs/heads/main, or --commit <base> from a main checkout`;
}
export const expectedStageLine = (stages) => stages.map((s) => `${s.name}~${s.expectedMs}ms`).join(" ");
export function overrunEvents(stages, now = Date.now()) {
  return stages.filter((s) => s.startedAt && !s.endedAt && now - s.startedAt > s.expectedMs).map((s) => ({ stage: s.name, overranMs: now - s.startedAt - s.expectedMs, at: now }));
}
const SHA = /^[0-9a-f]{64}$/;
export function qaReceiptProblem(r) {
  if (!r) return "L18: no QA receipt";
  if (!SHA.test(r.packageSha256 ?? "")) return "L18: QA receipt package SHA-256 missing/invalid";
  if (!SHA.test(r.journeyListSha256 ?? "")) return "L18: QA receipt journey-list SHA-256 missing/invalid";
  if (!r.session || typeof r.session !== "object") return "L18: QA receipt session record missing";
  return null;
}
export function gateLockFileEnv(lockFile) {
  if (!lockFile) return {};
  const base = String(lockFile).split(/[\\/]/).pop();
  const m = /^[^.]+\.([^.]+)\.lock$/.exec(base ?? "");
  return m && m[1] ? { RUSTRIGHT_GATE_LOCK_FILE: base } : {};
}
export const compileRowKeyPart = ({ brokerProtocolVersion, clientBinaryHash } = {}) => {
  if (!brokerProtocolVersion) throw new Error("compile rows key on broker client protocol version; none given");
  return `broker-protocol:${brokerProtocolVersion}`; // clientBinaryHash deliberately unused (3.9)
};
export const classAConcurrency = ({ cpus = os.cpus().length, apps = 3, cap = 0.8 } = {}) => Math.max(1, Math.floor((cpus * cap) / apps));
export const hiddenSpawnOptions = (o = {}) => ({ ...o, windowsHide: true });
// GC-I10: journey crates are compiled in `compile` without running them; the
// receipt records each journey binary's path + SHA-256.
import fs from "node:fs";
import { createHash } from "node:crypto";
export function journeyReceiptEntries(binaries = []) {
  return binaries.map((b) => {
    const p = typeof b === "string" ? b : b.path;
    let sha256 = null;
    try { sha256 = createHash("sha256").update(fs.readFileSync(p)).digest("hex"); } catch { /* missing binary: recorded with null hash, stage fails elsewhere */ }
    return { path: p, sha256, ran: false };
  });
}
