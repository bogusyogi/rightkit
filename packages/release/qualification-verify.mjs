import path from "node:path";
import { createHash } from "node:crypto";
import { ProvenanceError, verifyProvenanceSignature, canonicalJson, consolidatedRequestDigest, verifyConsolidatedPublicationClaim } from "./receipt-signature.mjs";
import { assignJobs, describeCommand, expectedStageCommands, rootOfWorkspace } from "./stage-commands.mjs";

export const ATTESTED_STAGES = ["compile", "package"];
export const MAX_VERIFIED_RECEIPTS = 64;
const SHA256_HEX = /^[0-9a-f]{64}$/;
const isRecord = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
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

export function enrolledPins(sha, git) {
  let doc;
  try { doc = JSON.parse(git("show", `${sha}:ci/rk-pipeline.json`)); } catch { refuse("ci/rk-pipeline.json is unreadable at the dispatched commit; no host is enrolled"); }
  const pins = Object.entries(doc?.attestation ?? {})
    .filter(([, p]) => p && typeof p === "object" && ["publicKey", "keyId", "host", "brokerDigest"].every((key) => typeof p[key] === "string" && p[key]))
    .map(([platform, { publicKey, keyId, host, brokerDigest }]) => ({ publicKey, keyId, host, brokerDigest, platform }));
  requireThat(pins.length > 0, "ci/rk-pipeline.json enrolls no attestation pins at the dispatched commit");
  return pins;
}

export function verifyQualificationReceipts(text, { sha, git }) {
  let q;
  try { q = JSON.parse(text); } catch { refuse("the qualification input is not JSON"); }
  return verifyReceiptStages(q, { sha, git, stages: ATTESTED_STAGES });
}

export function verifyCiCompileReceipts(q, { sha, git, stageNonce }) {
  requireThat(typeof stageNonce === "string" && SHA256_HEX.test(stageNonce), "the CI compile nonce is invalid");
  return verifyReceiptStages(q, { sha, git, stages: ["compile"] });
}

function verifyReceiptStages(q, { sha, git, stages }) {
  const tree = String(git("rev-parse", `${sha}^{tree}`)).trim();
  requireThat(/^[0-9a-f]{40}$/.test(tree), `cannot read the tree of ${sha.slice(0, 12)}`);
  requireThat(q?.tree === tree, `the qualification receipt is for tree ${String(q?.tree).slice(0, 12)}, the dispatched commit's tree is ${tree.slice(0, 12)}`);
  requireThat(typeof q.unit?.kind === "string" && typeof q.unit?.name === "string", "the qualification receipt names no unit");
  const pins = enrolledPins(sha, git);
  const unit = `${q.unit.kind}:${q.unit.name}`;
  const expectedByPlatform = new Map();
  const expectedFor = (platform) => {
    if (!expectedByPlatform.has(platform)) {
      let expected;
      try {
        const config = JSON.parse(git("show", `${sha}:ci/gate.config.json`));
        const manifest = q.unit.kind === "npm" ? JSON.parse(git("show", `${sha}:packages/${q.unit.name.slice("@rightkit/".length)}/package.json`)) : undefined;
        expected = expectedStageCommands({ kind: q.unit.kind, unit: q.unit.name, config, manifest, platform });
      } catch (error) { refuse(`cannot derive the ${platform} stage commands of ${unit} at ${sha.slice(0, 12)}: ${error.message}`); }
      expectedByPlatform.set(platform, expected);
    }
    return expectedByPlatform.get(platform);
  };
  let platform = null;
  let primaryRoot = null, primaryCheckout = null;
  let seamSnapshot = null, seamVerdictDir = null;
  const seen = new Set();
  const verified = {};
  for (const stage of stages) {
    const list = q.stages?.[stage]?.receipts;
    requireThat(Array.isArray(list) && list.length >= 1, `the qualification receipt's ${stage} stage carries no signed broker receipts; an unauthenticated qualification admits nothing`);
    requireThat(list.length <= MAX_VERIFIED_RECEIPTS, `the qualification receipt's ${stage} stage carries ${list.length} receipts (at most ${MAX_VERIFIED_RECEIPTS})`);
    const jobs = [];
    const summaries = new Map();
    list.forEach((receipt, index) => {
      const where = `${stage} receipt ${index + 1}`;
      requireThat(receipt && typeof receipt === "object" && typeof receipt.id === "string" && receipt.id, `${where} has no job id`);
      requireThat(!seen.has(receipt.id), `${where}: job ${receipt.id} appears more than once in the qualification`);
      seen.add(receipt.id);
      const candidates = pins.filter((p) => p.host === receipt.provenance?.payload?.host);
      requireThat(candidates.length > 0, `${where}: signed for host ${JSON.stringify(receipt.provenance?.payload?.host)}, which ci/rk-pipeline.json does not enroll`);
      let payload, failure, pin;
      for (const candidate of candidates) {
        try { payload = verifyProvenanceSignature(receipt, candidate, receipt.id); pin = candidate; } catch (error) { if (!(error instanceof ProvenanceError)) throw error; failure = error; }
        if (payload) break;
      }
      requireThat(payload, `${where} (job ${receipt.id}) does not verify against the enrolled pins at ${sha.slice(0, 12)}: ${failure?.code}: ${failure?.message}`);
      requireThat(payload.result?.status === "SUCCEEDED" && payload.result.exitCode === 0, `${where} (job ${receipt.id}) did not succeed (${payload.result?.status}, exit ${payload.result?.exitCode})`);
      requireThat(typeof payload.request?.workspace === "string" && payload.request.workspace !== "", `${where} (job ${receipt.id}) records no workspace`);
      requireThat(SHA256_HEX.test(payload.requestDigest ?? ""), `${where} (job ${receipt.id}) carries no request digest`);
      platform ??= pin.platform;
      requireThat(pin.platform === platform, `${where} (job ${receipt.id}) was signed by the ${pin.platform} host, another host than the qualification's other jobs (${platform})`);
      const gate = payload.gate;
      requireThat(isRecord(gate), `${where} (job ${receipt.id}) carries no signed gate object`);
      requireThat(gate.commit === sha, `${where} (job ${receipt.id}) was built from commit ${String(gate.commit).slice(0, 12)}, not the dispatched ${sha.slice(0, 12)}`);
      requireThat(gate.tree === tree, `${where} (job ${receipt.id}) was built from tree ${String(gate.tree).slice(0, 12)}, the dispatched commit's tree is ${tree.slice(0, 12)}`);
      requireThat(gate.snapshotUnchanged === true, `${where} (job ${receipt.id}) did not leave the snapshot unchanged (gate.snapshotUnchanged is ${JSON.stringify(gate.snapshotUnchanged)})`);
      requireThat(isAbsolutePath(gate.snapshot) && isAbsolutePath(gate.classA), `${where} (job ${receipt.id}) names no absolute snapshot or Class A verdict path`);
      const verdict = hostPathKey(gate.classA, platform);
      requireThat(path.posix.basename(verdict).startsWith(`class-a-${sha.slice(0, 12)}-`), `${where} (job ${receipt.id}) names the Class A verdict ${path.posix.basename(verdict)}, not one of commit ${sha.slice(0, 12)}`);
      const verdictDir = path.posix.dirname(verdict);
      requireThat(seamSnapshot === null || seamSnapshot === hostPathKey(gate.snapshot, platform), `${where} (job ${receipt.id}) ran in the snapshot ${gate.snapshot}, another snapshot than the qualification's other jobs (${seamSnapshot})`);
      requireThat(seamVerdictDir === null || seamVerdictDir === verdictDir, `${where} (job ${receipt.id}) names a Class A verdict in ${verdictDir}, another directory than the qualification's other jobs (${seamVerdictDir})`);
      seamSnapshot = hostPathKey(gate.snapshot, platform); seamVerdictDir = verdictDir;
      jobs.push({ id: receipt.id, payload });
      summaries.set(receipt.id, { jobId: receipt.id, host: payload.host, keyId: payload.keyId, requestDigest: payload.requestDigest, requestedArgv: payload.request.requestedArgv });
    });
    const { assigned, unmatched, missing } = assignJobs(expectedFor(platform)[stage], jobs);
    if (unmatched.length) requireThat(false, `${stage} job ${unmatched[0]} ran ${JSON.stringify(jobs.find((j) => j.id === unmatched[0])?.payload.request.requestedArgv)}, which is not (or no longer) a command of the ${stage} stage of ${unit}`);
    if (missing.length) requireThat(false, `the qualification carries no signed receipt of the ${stage} stage's ${missing.length ? describeCommand(missing[0]) : ""} (${missing.length} of ${assigned.size + missing.length} required command(s) missing)`);
    for (const job of jobs) {
      const row = assigned.get(job.id);
      const { workspace, workspaceRoot } = job.payload.request;
      const keyOf = (p) => hostPathKey(p, platform);
      const cwdKey = platform === "win32" && typeof row.cwd === "string" ? row.cwd.toLowerCase() : row.cwd;
      const root = rootOfWorkspace(keyOf(workspace), cwdKey);
      requireThat(root !== null, `${stage} job ${job.id} ran in ${workspace}, which is not the directory ${row.cwd} of a checkout`);
      requireThat(isAbsolutePath(workspaceRoot), `${stage} job ${job.id} ran in ${workspace} and names no absolute workspace root (primary checkout): ${JSON.stringify(workspaceRoot)}`);
      requireThat(primaryCheckout === null || primaryCheckout === keyOf(workspaceRoot), `${stage} job ${job.id} names the primary checkout ${workspaceRoot}, another one than the qualification's other jobs (${primaryCheckout})`);
      primaryCheckout = keyOf(workspaceRoot);
      requireThat(primaryRoot === null || primaryRoot === root, `${stage} job ${job.id} ran in ${workspace}, another workspace than the qualification's other jobs (${primaryRoot})`);
      requireThat(root === seamSnapshot, `${stage} job ${job.id} ran in ${workspace}, whose checkout ${root} is not the snapshot ${seamSnapshot} its gate evidence names`);
      primaryRoot = root;
    }
    verified[stage] = list.map((receipt) => summaries.get(receipt.id));
  }
  return verified;
}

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
