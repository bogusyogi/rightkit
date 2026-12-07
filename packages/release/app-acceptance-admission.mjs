import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import { archiveIdentity, archiveOfSeal } from "./legacy-contract-receipt.mjs";
import { LINE_IDS as APP_LINE_IDS } from "./app-acceptance-lines.mjs";
import { verifyPublicationClaim } from "./receipt-signature.mjs";

export const RETIRED_TWELVE_LINE_SCHEMA = "rightkit.acceptance-result/1";
export const APP_ACCEPTANCE_VERDICT_SCHEMA = "rightkit.app-acceptance-verdict/1";
export const APP_JUDGE_FILES = Object.freeze(["acceptance-cases.mjs", "acceptance-launch.mjs", "acceptance-lines.mjs", "acceptance-callers.mjs", "app-acceptance-lines.mjs", "app-acceptance-run.mjs", "app-acceptance.json", "background-process.mjs"]);
const here = path.dirname(fileURLToPath(import.meta.url));
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const PLATFORM_OF = Object.freeze({ mac: "darwin", dell: "win32" });

function hashListedFiles(names, dir = here) {
  return Object.fromEntries(names.map((name) => { try { return [name, sha256(fs.readFileSync(path.join(dir, name)))]; } catch { return [name, null]; } }));
}

export function appJudgeFileHashes(dir = here) {
  return hashListedFiles(APP_JUDGE_FILES, dir);
}

// GATE-CONTRACT GC-A34, Two-Tier Promotion (Adrian, 2026-12-02: "i don't think promoting when clearly an older version has flaws is a good process. in fact its senseless").
// Tier 1, host promotion: one fast real app (app-acceptance.json `hostPromotion.app`), phases first and repeat, and only these lines; it replaces the older gate.
// Tier 2, full qualification: every app, every phase and probe, AA01 to AA21, run on the gate Tier 1 promoted; it admits nothing to promotion.
// A verdict that does not say `tier: 1` is judged as Tier 2, so a missing or odd tier only ever asks for more.
export const HOST_PROMOTION_TIER = 1;
export const FULL_QUALIFICATION_TIER = 2;
export const HOST_PROMOTION_LINE_IDS = Object.freeze(["AA01", "AA02", "AA06", "AA08", "AA09", "AA11", "AA12", "AA13"]);
export const tierOf = (result) => (result?.tier === HOST_PROMOTION_TIER ? HOST_PROMOTION_TIER : FULL_QUALIFICATION_TIER);
export function hostPromotionAppOf(appConfigBytes, configuredApps, problems) {
  let name = null;
  try { name = JSON.parse(String(appConfigBytes)).hostPromotion?.app ?? null; } catch { name = null; }
  if (typeof name !== "string" || !name) { problems.push("app-acceptance.json names no hostPromotion.app, so the Tier 1 app (GC-A34) is not known"); return null; }
  if (!configuredApps.includes(name)) { problems.push(`app-acceptance.json hostPromotion.app ${JSON.stringify(name)} is not one of its apps`); return null; }
  return name;
}

const MIN_ACCEPTANCE_APPS = 3;
function requiredAppNames(appConfigBytes, problems) {
  let names = null;
  try { names = JSON.parse(String(appConfigBytes)).apps.map((a) => a.name); } catch { names = null; }
  if (!Array.isArray(names) || names.some((n) => typeof n !== "string" || !n) || new Set(names).size !== names.length || names.length < MIN_ACCEPTANCE_APPS) {
    problems.push(`app-acceptance.json does not name at least ${MIN_ACCEPTANCE_APPS} distinct apps (GC-A27), so the required apps are not known`);
    return [];
  }
  return names;
}

// GATE-CONTRACT GC-A27 / AA14: every limit the config declares must be a positive finite number. A null limit is "not measured" and can never admit a release, whatever the verdict's AA14 line says.
const REQUIRED_LIMIT_PHASES = Object.freeze(["first", "repeat", "next"]);
const validLimit = (v) => typeof v === "number" && Number.isFinite(v) && v > 0;
function verifyConfiguredLimits(appConfigBytes, requiredApps, problems) {
  let cfg = null;
  try { cfg = JSON.parse(String(appConfigBytes)); } catch { cfg = null; }
  const limits = cfg?.limitsMs;
  if (!limits || typeof limits !== "object" || Array.isArray(limits)) {
    problems.push("app-acceptance.json has no limitsMs object, so the time limits (AA14, GC-A27) are not set");
    return;
  }
  const unset = [];
  for (const app of requiredApps) {
    const phases = limits[app];
    if (!phases || typeof phases !== "object" || Array.isArray(phases)) { unset.push(`${app} (no limits at all)`); continue; }
    const need = new Set([...REQUIRED_LIMIT_PHASES, ...Object.keys(phases)]);
    if (cfg.twiceApp === app) { need.add("twice-1"); need.add("twice-2"); }
    for (const phase of need) if (!validLimit(phases[phase])) unset.push(`${app}/${phase}`);
  }
  if (unset.length) problems.push(`app-acceptance.json limitsMs leaves ${unset.length} limit(s) unset or not a positive finite number (${unset.join(", ")}): AA14 / GC-A27 cannot be judged, a null limit is "not measured"`);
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
    if (onPayload(name, payload, job)) facts.jobsVerified += 1;
  }
}

export function admitAppAcceptanceResult({ result, readJob, archiveBytes, commit = null, tree = null, pipeline, appJudgeFiles, appConfigBytes, manifestBytes = null, sourceBytes = null }) {
  const problems = [];
  const tier = tierOf(result);
  const facts = { host: result?.host ?? null, tier, version: null, sealedSha256: result?.gate?.sealedSha256 ?? null, archiveSha256: null, jobsListed: 0, jobsVerified: 0, signedSteps: [], nnBasis: tier === HOST_PROMOTION_TIER ? "app-acceptance-judge (tier 1, host promotion)" : "app-acceptance-judge" };
  if (result?.schema !== APP_ACCEPTANCE_VERDICT_SCHEMA) {
    problems.push(`the record's schema is ${JSON.stringify(result?.schema ?? null)}, not ${APP_ACCEPTANCE_VERDICT_SCHEMA}`);
    return { ok: false, problems, facts };
  }
  const lines = result.lines && typeof result.lines === "object" ? result.lines : {};
  for (const id of tier === HOST_PROMOTION_TIER ? HOST_PROMOTION_LINE_IDS : APP_LINE_IDS) {
    const st = lines[id]?.status ?? null;
    if (st !== "pass") problems.push(`${id} is ${JSON.stringify(st)}, not "pass"`);
  }
  if (result.pass !== true) problems.push(`the result's pass is ${JSON.stringify(result.pass ?? null)}, not true`);
  if (result.judgedAgain === true) problems.push("the verdict was produced with --judge-only (judgedAgain=true) and cannot admit a gate release: only an original run can");
  for (const name of APP_JUDGE_FILES) {
    const have = result.judgeFiles?.[name]; const mine = appJudgeFiles?.[name] ?? null;
    if (typeof have !== "string" || mine === null || have !== mine) problems.push(`judge file ${name} is ${have ?? "absent"} in the result, this checkout's is ${mine ?? "absent"}`);
  }
  if (result.judgeFilesAreRunners !== true) problems.push("the judge that ran is not the judge the result names (judgeFilesAreRunners is not true)");
  if (commit && result.commit !== commit) problems.push(`the result is for commit ${String(result.commit).slice(0, 12)}, the release commit is ${commit.slice(0, 12)}`);
  if (tree && result.tree !== tree) problems.push(`the result's tree ${String(result.tree).slice(0, 12)} is not the release commit's tree ${tree.slice(0, 12)}`);
  const pins = verifyHostPins({ host: result.host, pipeline, problems });
  verifySealedArchive({ gate: result.gate, archiveBytes, manifestBytes, sourceBytes, problems, facts });
  const configuredApps = requiredAppNames(appConfigBytes, problems);
  let requiredApps = configuredApps;
  if (tier === HOST_PROMOTION_TIER) { const app = configuredApps.length ? hostPromotionAppOf(appConfigBytes, configuredApps, problems) : null; requiredApps = app ? [app] : []; }
  else verifyConfiguredLimits(appConfigBytes, configuredApps, problems);
  const appOfTarget = new Map();
  const listed = Array.isArray(result.apps) ? result.apps : [];
  for (const app of listed) {
    for (const [c, t] of [[app?.base, app?.baseTree], [app?.next, app?.nextTree]]) {
      if (typeof c !== "string" || typeof t !== "string") problems.push(`app ${JSON.stringify(app?.name ?? null)} names no commit and tree for both its base and its next`);
      else if (appOfTarget.has(`${c}|${t}`) && appOfTarget.get(`${c}|${t}`) !== app.name) problems.push(`apps ${appOfTarget.get(`${c}|${t}`)} and ${app.name} name the same commit and tree, so one signed job would stand for both`);
      else appOfTarget.set(`${c}|${t}`, app.name);
    }
  }
  const listedNames = listed.map((a) => a?.name);
  // Exact distinct multiplicity, as trusted_gate.rs: every entry named, no name twice, sorted names equal the required sorted names.
  const namedListed = listedNames.filter((n) => typeof n === "string" && n);
  if (namedListed.length !== listedNames.length) problems.push("the result lists an app with no name");
  for (const name of new Set(namedListed)) {
    const times = namedListed.filter((n) => n === name).length;
    if (times > 1) problems.push(`the result lists app ${name} ${times} times, each required app must appear exactly once`);
  }
  for (const name of requiredApps) if (!listedNames.includes(name)) problems.push(`the result has no run of ${name}, which app-acceptance.json requires`);
  for (const name of new Set(listedNames)) if (!requiredApps.includes(name)) problems.push(`the result names ${JSON.stringify(name ?? null)}, which ${tier === HOST_PROMOTION_TIER ? "a Tier 1 verdict (app-acceptance.json hostPromotion.app)" : "app-acceptance.json"} does not`);
  const appsSigned = new Set();
  verifyClaimBundle({
    jobs: result.jobs,
    pins,
    readJob,
    problems,
    facts,
    onPayload: (name, payload, job) => {
      if (typeof payload.nonce !== "string" || !payload.nonce.trim()) { problems.push(`${name}: the broker signed no nonce for it`); return false; }
      const status = payload.result?.status ?? null; const exitCode = payload.result?.exitCode ?? null;
      const killRecover = job.killRecover === true || job.probe === "killRecover";
      if (!((status === "SUCCEEDED" && exitCode === 0) || (status === "CANCELLED" && killRecover))) { problems.push(`${name}: the broker signed terminal status ${JSON.stringify(status)} exitCode ${JSON.stringify(exitCode)}, not SUCCEEDED/0`); return false; }
      const c = payload.gate?.commit; const t = payload.gate?.tree;
      const app = typeof c === "string" && typeof t === "string" ? appOfTarget.get(`${c}|${t}`) : undefined;
      if (app === undefined) {
        problems.push(`${name}: the broker signed ${String(c).slice(0, 12)}/${String(t).slice(0, 12)}, which is not one of the result's app commits/trees`);
        return false;
      }
      appsSigned.add(app);
      return true;
    },
  });
  for (const name of requiredApps) if (listedNames.includes(name) && !appsSigned.has(name)) problems.push(`no verified broker job is signed for ${name}`);
  return { ok: problems.length === 0, problems, facts };
}

// R2.2 shadow: stage claims correspond to retained requests, not cargo commands.
// Does not satisfy the legacy app acceptance admission.
export { verifyConsolidatedPublicationClaim as verifyConsolidatedAppClaim } from "./receipt-signature.mjs";
