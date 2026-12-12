import path from "node:path";
import { createHash } from "node:crypto";
import { verifyProvenanceSignature, canonicalJson, consolidatedRequestDigest, verifyConsolidatedPublicationClaim } from "./receipt-signature.mjs";

// The signed-receipt verification of a qualification (verifyQualificationReceipts, enrolledPins) is retired (GC-A27, RK-03): a hosted
// publish is admitted by the gate's exact-commit ci run (scripts/ci/publish-admission.mjs verifyCiEvidence). What stays is the
// consolidated R2.2 shadow verification below, the owner's decision, and hostPathKey.
const SHA256_HEX = /^[0-9a-f]{64}$/;
const GIT_ID = /^[0-9a-f]{40}$/;
const isAbsolutePath = (p) => typeof p === "string" && p !== "" && (path.posix.isAbsolute(p.replaceAll("\\", "/")) || /^[A-Za-z]:[\\/]/.test(p));
const posixOf = (p) => String(p ?? "").replaceAll("\\", "/").replace(/\/+$/, "");
export function hostPathKey(p, platform) {
  let s = posixOf(p);
  if (platform !== "win32") return s;
  s = s.replace(/^\/\/\?\/UNC\//i, "//").replace(/^\/\/\?\//, "");
  return s.toLowerCase();
}

const refuse = (message) => { throw new Error(`publication admission refused: ${message}`); };
const requireThat = (condition, message) => { if (!condition) refuse(message); };

// Shadow-only R2.2 consumer. expected is the retained request and independently
// sealed policy inventory, never a projection of the job under examination.
// Existing authoritative consumers remain unchanged until checkpoint 6.
const evidenceDigest = (bytes) => createHash("sha256").update(bytes).digest("hex");

function verifyConsolidatedEnding(receipt, pins, expected) {
  const requestDigest = consolidatedRequestDigest(expected);
  const payload = verifyProvenanceSignature(receipt, pins, expected.jobId);
  requireThat(payload.requestDigest === requestDigest && payload.nonce === expected.nonce, "job answers a different request");
  requireThat(payload.repoKey === expected.repoKey && payload.workspace === expected.workspace && payload.to === expected.to, "job repository, workspace or stage differs");
  requireThat(receipt.job === expected.jobId && receipt.commit === expected.commit && receipt.workspace === expected.workspace && receipt.outcome === payload.result?.outcome, "open job fields differ from signed ending");
  const endings = new Map([
    ["pass", ["SUCCEEDED", 0, ["pass"]]],
    ["fail", ["FAILED", 1, ["code-failure", "infrastructure"]]],
    ["interrupted", ["FAILED", 1, ["infrastructure"]]],
    ["refused", ["REJECTED", 1, ["refused"]]],
    ["cancelled", ["CANCELLED", 1, ["cancelled"]]],
  ]);
  const ending = endings.get(receipt.status);
  const { status, exitCode, outcome } = payload.result ?? {};
  requireThat(ending && status === ending[0] && exitCode === ending[1] && ending[2].includes(outcome), "job does not carry a consistent terminal ending");
  requireThat(GIT_ID.test(expected.tree ?? "") && payload.gate?.commit === expected.commit && payload.gate.tree === expected.tree, "job commit or tree differs");
  const claimExpectation = { ...expected, payloadSha256: evidenceDigest(canonicalJson(payload)), status, exitCode };
  verifyConsolidatedPublicationClaim(receipt, pins, claimExpectation);
  return { requestDigest, payload, claimExpectation };
}

// Observe authenticated negative endings without blessing any artifacts or
// assuming that a cancelled/refused job reached Class A or had a snapshot.
export function verifyConsolidatedNonSuccessJob(receipt, { pins, expected }) {
  const { requestDigest, payload } = verifyConsolidatedEnding(receipt, pins, expected);
  const { status, exitCode, outcome } = payload.result;
  requireThat(status !== "SUCCEEDED", "success requires the full qualification verifier");
  return { authority: "shadow", qualified: false, jobId: expected.jobId, requestDigest, status, exitCode, outcome };
}

export function verifyConsolidatedQualificationJob(receipt, { pins, expected, readClassA }) {
  const { requestDigest, payload, claimExpectation } = verifyConsolidatedEnding(receipt, pins, expected);
  requireThat(payload.result.status === "SUCCEEDED", "job did not succeed");
  const gate = payload.gate;
  requireThat(gate.snapshotUnchanged === true && isAbsolutePath(gate.snapshot) && isAbsolutePath(gate.classA), "job lacks an unchanged snapshot or absolute evidence paths");
  requireThat(SHA256_HEX.test(expected.policyDigest ?? "") && payload.policy?.digest === expected.policyDigest && SHA256_HEX.test(payload.policy?.toolchain ?? ""), "job policy or toolchain is not bound");
  requireThat(SHA256_HEX.test(gate.classASha256 ?? "") && typeof readClassA === "function", "Class A evidence bytes unavailable");
  // Owner ruling, 7 December 2026 (RustRight 9aeb601): a receipt names a write-once verdict keyed by its digest,
  // <GATE_HOME>/verdicts/<repoKey>/<commit>/<classASha256>.json, which gate trim keeps while any receipt names it.
  requireThat(hostPathKey(gate.classA, pins.platform).endsWith(`/verdicts/${expected.repoKey}/${expected.commit}/${gate.classASha256}.json`), "Class A verdict is not the requested repository and commit's write-once verdict");
  const raw = readClassA(gate.classA);
  requireThat(evidenceDigest(raw) === gate.classASha256, "Class A evidence digest differs");
  let a; try { a = JSON.parse(String(raw)); } catch { refuse("Class A verdict is not JSON"); }
  requireThat(a?.schema === "rightkit.class-a-verdict/1" && a.commit === expected.commit && a.tree === expected.tree && a.repoKey === expected.repoKey && a.workspace === "." && a.status === "pass" && a.policyDigest === expected.policyDigest, "Class A verdict identity or result differs");
  const distinct = (xs) => Array.isArray(xs) && xs.every(x => typeof x === "string" && x) && new Set(xs).size === xs.length;
  requireThat(distinct(expected.checkIds) && expected.checkIds.length > 0 && Array.isArray(a.scans) && a.scanCount === a.scans.length && a.scans.length === expected.checkIds.length && distinct(a.scans.map(s => s.id)) && a.scans.every(s => s.status === "pass" && expected.checkIds.includes(s.id)), "Class A has missing, duplicate, unexpected or failing checks");
  const steps = payload.result.steps;
  requireThat(distinct(expected.stepNames) && expected.stepNames.length > 0 && Array.isArray(steps) && steps.length === expected.stepNames.length && steps.every((s, i) => s.name === expected.stepNames[i] && ["pass", "cached"].includes(s.status) && SHA256_HEX.test(s.inputs ?? "")), "job has missing, unexpected, reordered or failing sealed steps");
  return { authority: "shadow", jobId: expected.jobId, requestDigest, payload, claimExpectation };
}
