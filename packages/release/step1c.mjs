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
// L18 reads the sealed installed QA receipt (`.right-release/qa/<id>/<platform>/installed.receipt.json`), never an unsealed file.
// The caller has already verified it (`admitInstalledQa`: MAC, digest, floor, artifacts, commit); these helpers only derive L18's
// three values from it: packageSha256 = the sealed artifact digests the receipt covers, journeyListSha256 = the sha256 of the
// journeys run receipt that lists every journey result, session = the journeys run's id, host OS and start/end.
export const QA_RECEIPT_RETIRED = "--qa-receipt is retired: L18 reads the sealed installed receipt";
export function qaReceiptFromSealed(sealedReceipt) {
  if (!sealedReceipt || typeof sealedReceipt !== "object") return null;
  const journeys = sealedReceipt.journeys ?? {};
  const artifacts = (Array.isArray(sealedReceipt.artifacts) ? sealedReceipt.artifacts : []).map((a) => a?.sha256).filter((d) => SHA.test(d ?? ""));
  const execution = sealedReceipt.execution ?? {};
  const session = {
    runId: String(journeys.runId || sealedReceipt.evidence?.runId || ""), hostOs: String(journeys.hostOs || sealedReceipt.platform || ""),
    startedAt: String(journeys.startedAt || execution.startedAt || ""), endedAt: String(journeys.endedAt || execution.finishedAt || ""),
  };
  return { packageSha256: artifacts, journeyListSha256: journeys.receiptSha256, session };
}
export function sealedQaReceiptProblem(sealedReceipt, { sealedPackageSha256 } = {}) {
  if (!sealedReceipt) return "L18: no sealed installed QA receipt (run `right-release qa --stage installed` on the sealed package)";
  if (sealedReceipt.status !== "passed") return `L18: the sealed installed QA receipt is ${sealedReceipt.status ?? "unknown"}, not passed`;
  const derived = qaReceiptFromSealed(sealedReceipt);
  const wanted = [sealedPackageSha256].flat().filter((d) => SHA.test(d ?? ""));
  if (sealedPackageSha256 !== undefined && !wanted.length) return "L18: the sealed package digest is unknown, so the QA receipt cannot be bound to it";
  const covered = derived.packageSha256;
  if (!covered.length) return "L18: QA receipt package SHA-256 missing/invalid";
  const bound = sealedPackageSha256 === undefined ? covered[0] : covered.find((d) => wanted.includes(d));
  if (!bound) return `L18: QA receipt package SHA-256 ${covered[0].slice(0, 12)} is not the sealed package (${wanted.map((d) => d.slice(0, 12)).join(", ")})`;
  if (!SHA.test(derived.journeyListSha256 ?? "")) return "L18: QA receipt journey-list SHA-256 missing/invalid (the sealed receipt carries no journeys receipt)";
  if (!derived.session.runId || !derived.session.startedAt || !derived.session.endedAt) return "L18: QA receipt session record missing or empty";
  return qaReceiptProblem({ ...derived, packageSha256: bound }, { sealedPackageSha256 });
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
    const p = typeof b === "string" ? b : b.path;
    let sha256 = null;
    try { sha256 = createHash("sha256").update(fs.readFileSync(p)).digest("hex"); } catch { /* missing binary: recorded with null hash, stage fails elsewhere */ }
    return { path: p, sha256, ran: false };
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
