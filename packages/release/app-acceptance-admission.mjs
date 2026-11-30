// Admission of a gate-package release judged by the real-app acceptance (docs/GATE-CONTRACT.md GC-A27; Adrian, 30 Nov 2026: "acceptance should be based on a
// combination of HR, CR and pulse actual apps being built"). Run where the archive is about to be published, with no broker: it judges only what it is handed.
// It refuses unless every one of the following holds (default refuse).
//   1. The record is a rightkit.app-acceptance-verdict/1 (written by app-acceptance-run.mjs).
//   2. Every line AA01 to AA21 is "pass" and `pass` says so (AA14 may be "not measured" only while the record says its time limits are not yet set).
//   3. The files that judged the run (APP_JUDGE_FILES) hash to this checkout's.
//   4. When a release commit is given, the record is for it and its tree.
//   5. The host is one the committed pipeline file pins (key, key id, host, broker digest).
//   6. The run was of the archive's gate: the sealed gate's manifest and source record hash to gate.sealedSha256 and name exactly the archive in question.
//   7. The broker's claims: the list is not empty; each claim is in the bundle with the listed hash, is only { id, publication }, carries the pinned broker's
//      signature for that host and build, is for that job id, and names one of the app commits and trees the record lists.
// What this proves, and no more: real jobs of those app commits went through that host's broker, and the judge, as this checkout has it, found every line
// true from those runs' own records. The verdict is the judge's own judgement and the result says so (nnBasis).
// The twelve-line fixture acceptance this file also admitted until 30 Nov 2026 (rightkit.acceptance-result/1) is removed, with its judge and its cases.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import { archiveIdentity, archiveOfSeal } from "./legacy-contract-receipt.mjs";
import { LINE_IDS as APP_LINE_IDS } from "./app-acceptance-lines.mjs";
import { verifyPublicationClaim } from "./receipt-signature.mjs";

/** The schema of the removed twelve-line fixture result: named only so that a record of it is refused by name. */
export const RETIRED_TWELVE_LINE_SCHEMA = "rightkit.acceptance-result/1";
export const APP_ACCEPTANCE_VERDICT_SCHEMA = "rightkit.app-acceptance-verdict/1";
/** The files the real-app judgement is made of, relative to the package (the broker installer checks the same eight by name: rustright trusted_gate.rs). */
export const APP_JUDGE_FILES = Object.freeze(["acceptance-cases.mjs", "acceptance-launch.mjs", "acceptance-lines.mjs", "acceptance-callers.mjs", "app-acceptance-lines.mjs", "app-acceptance-run.mjs", "app-acceptance.json", "background-process.mjs"]);
const here = path.dirname(fileURLToPath(import.meta.url));
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const PLATFORM_OF = Object.freeze({ mac: "darwin", dell: "win32" });

function hashListedFiles(names, dir = here) {
  return Object.fromEntries(names.map((name) => { try { return [name, sha256(fs.readFileSync(path.join(dir, name)))]; } catch { return [name, null]; } }));
}

/** The sha256 of each real-app acceptance judge file in `dir` (this package by default); a file that cannot be read is null. */
export function appJudgeFileHashes(dir = here) {
  return hashListedFiles(APP_JUDGE_FILES, dir);
}

function verifyHostPins({ host, pipeline, problems }) {
  const platform = PLATFORM_OF[host];
  const pins = platform ? pipeline?.attestation?.[platform] : null;
  if (!platform) problems.push(`the result is from ${JSON.stringify(host ?? null)}, not a host this repository names`);
  else if (!pins || typeof pins.publicKey !== "string" || typeof pins.keyId !== "string" || typeof pins.host !== "string" || typeof pins.brokerDigest !== "string") {
    problems.push(`ci/rk-pipeline.json has no complete attestation.${platform} (publicKey, keyId, host, brokerDigest)`);
  }
  return pins;
}

function verifySealedArchive({ gate, archiveBytes, manifestBytes, sourceBytes, problems, facts }) {
  let archive = null;
  try { archive = archiveIdentity(archiveBytes); facts.archiveSha256 = archive.sha256; } catch (e) { problems.push(`the archive in question cannot be hashed (${e.message})`); }
  if (!manifestBytes || !sourceBytes) problems.push("the sealed gate's manifest and source record were not handed over, so nothing ties the archive to the run's gate");
  else {
    const linked = archiveOfSeal({ sealedSha256: gate?.sealedSha256, manifestBytes, sourceBytes });
    for (const p of linked.problems) problems.push(`seal to archive: ${p}`);
    if (linked.ok) {
      facts.version = linked.archive.version ?? null;
      if (archive && (linked.archive.sha256 !== archive.sha256 || linked.archive.integrity !== archive.integrity)) {
        problems.push(`seal to archive: the tested gate was installed from the archive ${linked.archive.sha256}, the archive in question is ${archive.sha256}`);
      }
    }
  }
  if (typeof gate?.sealedSha256 !== "string" || !/^[0-9a-f]{64}$/.test(gate.sealedSha256)) {
    problems.push("the result names no sealed gate (gate.sealedSha256), so the run is not tied to an installed gate");
  }
}

function verifyClaimBundle({ jobs, pins, readJob, problems, facts, onPayload }) {
  const list = Array.isArray(jobs) ? jobs : null;
  if (!list) problems.push("the result lists no broker jobs (jobs is missing)");
  else if (list.length === 0) problems.push("the result lists no broker job at all: nothing in it is signed");
  for (const [i, job] of (list ?? []).entries()) {
    facts.jobsListed += 1;
    const name = `job ${job?.requestId ?? `#${i + 1}`}`;
    if (typeof job?.requestId !== "string" || !/^[A-Za-z0-9._-]{1,128}$/.test(job.requestId)) { problems.push(`${name}: its job id cannot name a file`); continue; }
    if (typeof job.claimSha256 !== "string") { problems.push(`${name}: it carries no claim hash`); continue; }
    let bytes; try { bytes = readJob(job.requestId); } catch (e) { problems.push(`${name}: its claim is not in the bundle (${e.code ?? e.message})`); continue; }
    if (sha256(bytes) !== job.claimSha256) { problems.push(`${name}: the claim in the bundle is not the one listed (sha256 differs)`); continue; }
    let doc; try { doc = JSON.parse(String(bytes)); } catch { problems.push(`${name}: its claim is not JSON`); continue; }
    if (Object.keys(doc ?? {}).some((k) => k !== "id" && k !== "publication")) { problems.push(`${name}: the bundle holds more than the claim (only id and publication may be handed over)`); continue; }
    let payload; try { payload = verifyPublicationClaim(doc, pins, job.requestId); } catch (e) { problems.push(`${name}: ${e.code ? `${e.code}: ` : ""}${e.message}`); continue; }
    if (onPayload(name, payload)) facts.jobsVerified += 1;
  }
}

/**
 * Admission of a real-app acceptance verdict (`rightkit.app-acceptance-verdict/1`, written by `app-acceptance-run.mjs`).
 * Enforces AA01-AA13 + AA15-AA21 == "pass", AA14 == "pass" (or "not measured" when `baselineUnmeasured === true`),
 * locked judge file hashes (`APP_JUDGE_FILES`), archive/seal match, host pins, and signed claims bound to listed app commits/trees.
 */
export function admitAppAcceptanceResult({ result, readJob, archiveBytes, commit = null, tree = null, pipeline, appJudgeFiles, manifestBytes = null, sourceBytes = null }) {
  const problems = [];
  const facts = { host: result?.host ?? null, version: null, sealedSha256: result?.gate?.sealedSha256 ?? null, archiveSha256: null, jobsListed: 0, jobsVerified: 0, signedSteps: [], nnBasis: "app-acceptance-judge" };
  if (result?.schema !== APP_ACCEPTANCE_VERDICT_SCHEMA) {
    problems.push(`the record's schema is ${JSON.stringify(result?.schema ?? null)}, not ${APP_ACCEPTANCE_VERDICT_SCHEMA}`);
    return { ok: false, problems, facts };
  }
  const lines = result.lines && typeof result.lines === "object" ? result.lines : {};
  for (const id of APP_LINE_IDS) {
    const entry = lines[id];
    const st = entry?.status ?? null;
    if (id === "AA14") {
      if (st !== "pass" && !(st === "not measured" && result.baselineUnmeasured === true)) problems.push(`AA14 is ${JSON.stringify(st)}, not "pass"`);
    } else if (st !== "pass") {
      problems.push(`${id} is ${JSON.stringify(st)}, not "pass"`);
    }
  }
  if (result.pass !== true) problems.push(`the result's pass is ${JSON.stringify(result.pass ?? null)}, not true`);
  for (const name of APP_JUDGE_FILES) {
    const have = result.judgeFiles?.[name]; const mine = appJudgeFiles?.[name] ?? null;
    if (typeof have !== "string" || mine === null || have !== mine) problems.push(`judge file ${name} is ${have ?? "absent"} in the result, this checkout's is ${mine ?? "absent"}`);
  }
  if (commit && result.commit !== commit) problems.push(`the result is for commit ${String(result.commit).slice(0, 12)}, the release commit is ${commit.slice(0, 12)}`);
  if (tree && result.tree !== tree) problems.push(`the result's tree ${String(result.tree).slice(0, 12)} is not the release commit's tree ${tree.slice(0, 12)}`);
  const pins = verifyHostPins({ host: result.host, pipeline, problems });
  verifySealedArchive({ gate: result.gate, archiveBytes, manifestBytes, sourceBytes, problems, facts });
  const allowedTargets = new Set();
  for (const app of Array.isArray(result.apps) ? result.apps : []) {
    if (typeof app?.base === "string" && typeof app?.baseTree === "string") allowedTargets.add(`${app.base}|${app.baseTree}`);
    if (typeof app?.next === "string" && typeof app?.nextTree === "string") allowedTargets.add(`${app.next}|${app.nextTree}`);
  }
  if (allowedTargets.size === 0) problems.push("the result names no app commits and trees (apps)");
  verifyClaimBundle({
    jobs: result.jobs,
    pins,
    readJob,
    problems,
    facts,
    onPayload: (name, payload) => {
      const c = payload.gate?.commit; const t = payload.gate?.tree;
      if (typeof c !== "string" || typeof t !== "string" || !allowedTargets.has(`${c}|${t}`)) {
        problems.push(`${name}: the broker signed ${String(c).slice(0, 12)}/${String(t).slice(0, 12)}, which is not one of the result's app commits/trees`);
        return false;
      }
      return true;
    },
  });
  return { ok: problems.length === 0, problems, facts };
}
