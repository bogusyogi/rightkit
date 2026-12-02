// Step 1C pure helpers: L16 main-only, L17 stage timing, L18 QA receipt, broker protocol keying, Class A cap.
import os from "node:os";
import fs from "node:fs";
export function mainOnlyProblem({ branch = null, env = {}, commitArg = null, checkoutBranch = null } = {}) {
  if (branch === "main") return null;
  // GitHub Actions detached HEAD on main: GITHUB_ACTIONS=true + GITHUB_REF=refs/heads/main
  if (env.GITHUB_ACTIONS === "true" && env.GITHUB_REF === "refs/heads/main") return null;
  // Hosted CI is not one of Adrian's machines: a pull-request check (refs/pull/<n>/merge|head) or a claude/* branch run judges the same commit the hosted checkout is.
  if (env.GITHUB_ACTIONS === "true" && (/^refs\/pull\/\d+\/(merge|head)$/.test(env.GITHUB_REF ?? "") || /^refs\/heads\/claude\/\S+$/.test(env.GITHUB_REF ?? ""))) return null;
  // --commit <base> invoked from a main checkout
  if (commitArg && checkoutBranch === "main") return null;
  // GC-A17: cloud agents work on claude/* branches (the no-branch rule covers Adrian's machines); the cloud owner merges them to main
  if (typeof branch === "string" && /^claude\/[^\s]+$/.test(branch)) return null;
  return `L16: gate runs on main only (branch=${branch ?? "detached"}); carve-outs: GHA detached HEAD on refs/heads/main or a hosted pull-request/claude ref, a claude/* cloud branch (GC-A17), or --commit <base> from a main checkout`;
}
export const expectedStageLine = (stages) => stages.map((s) => `${s.name}~${s.expectedMs}ms`).join(" ");
export function overrunEvents(stages, now = Date.now()) {
  return stages.filter((s) => s.startedAt && !s.endedAt && now - s.startedAt > s.expectedMs).map((s) => ({ stage: s.name, overranMs: now - s.startedAt - s.expectedMs, at: now }));
}
const SHA = /^[0-9a-f]{64}$/;
// `sealedPackageSha256` (string or array of lowercase hex SHA-256) is the digest(s) of the actual sealed package:
// the release-manifest.json digest (the gate's manifestSha256) or a sealed file's own digest. When given, the
// receipt's packageSha256 must equal one of them, so a receipt for a different package never admits this one.
export function qaReceiptProblem(r, { sealedPackageSha256 } = {}) {
  if (!r) return "L18: no QA receipt";
  if (!SHA.test(r.packageSha256 ?? "")) return "L18: QA receipt package SHA-256 missing/invalid";
  if (!SHA.test(r.journeyListSha256 ?? "")) return "L18: QA receipt journey-list SHA-256 missing/invalid";
  if (!r.session || typeof r.session !== "object" || Array.isArray(r.session) || Object.keys(r.session).length === 0) return "L18: QA receipt session record missing or empty";
  if (sealedPackageSha256 !== undefined) {
    const wanted = [sealedPackageSha256].flat().filter((d) => SHA.test(d ?? ""));
    if (!wanted.length) return "L18: the sealed package digest is unknown, so the QA receipt cannot be bound to it";
    if (!wanted.includes(r.packageSha256)) return `L18: QA receipt package SHA-256 ${r.packageSha256.slice(0, 12)} is not the sealed package (${wanted.map((d) => d.slice(0, 12)).join(", ")})`;
  }
  return null;
}
// Publishing entry points (upload-release, publish-update): refuse a missing, unreadable or unbound receipt.
// Independent of qa-admission-policy.json; that policy only governs the installed-QA warn/refuse mode.
export function qaReceiptFileProblem(file, { sealedPackageSha256 } = {}) {
  if (!file) return "L18: no QA receipt (pass --qa-receipt <file>: package SHA-256 + journey-list SHA-256 + session record)";
  let receipt = null;
  try { receipt = JSON.parse(fs.readFileSync(file, "utf8")); } catch (error) { return `L18: QA receipt ${file} is unreadable or not JSON (${error.message})`; }
  return qaReceiptProblem(receipt, { sealedPackageSha256 });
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
export const classAConcurrency = ({ cpus = os.cpus().length, totalMemBytes = null, apps = 3, cap = 0.8, perWorkerBytes = 512 * 1024 * 1024 } = {}) => {
  const cpuBudget = Math.max(1, Math.floor((cpus * cap) / apps));
  if (Number.isFinite(totalMemBytes) && totalMemBytes > 0) {
    const ramBudget = Math.max(1, Math.floor((totalMemBytes * cap) / (apps * perWorkerBytes)));
    return Math.min(cpuBudget, ramBudget);
  }
  return cpuBudget;
};
export const hiddenSpawnOptions = (o = {}) => ({ ...o, windowsHide: true });
// GC-I10: journey crates are compiled in `compile` without running them; the
// receipt records each journey binary's path + SHA-256.
import { createHash } from "node:crypto";
export function journeyReceiptEntries(binaries = []) {
  return binaries.map((b) => {
    const p = typeof b === "string" ? b : b.path ?? b.executable;
    let sha256 = null;
    try { sha256 = createHash("sha256").update(fs.readFileSync(p)).digest("hex"); } catch { /* missing binary: recorded with null hash, stage fails elsewhere */ }
    return { path: p, sha256, ran: false, ...(typeof b?.package === "string" && b.package ? { package: b.package } : {}), ...(typeof b?.target === "string" && b.target ? { target: b.target } : {}) };
  });
}
// GC-I10 tail: a `compile` receipt that carries journey binaries fails the stage unless the list is non-empty and
// every entry names a path with a real SHA-256 (journeyReceiptEntries records null for a missing/unreadable binary).
// Returns null when valid, else a single problem string naming every offending entry.
export function journeyBinariesProblem(journeyBinaries) {
  if (!Array.isArray(journeyBinaries) || journeyBinaries.length === 0) return "GC-I10: journeyBinaries is empty or missing; the compile receipt must record every journey binary's path + SHA-256";
  const bad = [];
  journeyBinaries.forEach((entry, i) => {
    const label = typeof entry?.path === "string" && entry.path ? entry.path : `entry #${i}`;
    if (!entry || typeof entry !== "object" || typeof entry.path !== "string" || !entry.path) bad.push(`${label} (no path)`);
    else if (typeof entry.sha256 !== "string" || !SHA.test(entry.sha256)) bad.push(`${label} (sha256 ${entry.sha256 === null || entry.sha256 === undefined ? "is null: binary missing or unreadable" : "is not a lowercase hex SHA-256"})`);
  });
  return bad.length ? `GC-I10: journey binaries without a valid SHA-256: ${bad.join("; ")}` : null;
}
