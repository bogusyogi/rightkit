import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { loadTomlParse } from "./toml-parser.mjs";
import { spawnSync } from "./background-process.mjs";
import { approvedRunnerDigests } from "./release-qa-policy.mjs";
import { QaAdmissionError, qaCommandFor } from "./release-qa-receipt.mjs";

export const JOURNEYS_RECEIPT_SCHEMA = "rightkit.journeys.receipt/2";
export const JOURNEYS_RECEIPT_SCHEMAS = Object.freeze(new Set(["rightkit.journeys.receipt/1", JOURNEYS_RECEIPT_SCHEMA]));
export const PLATFORM_OS = Object.freeze({ mac: "macos", win: "windows" });
export const QA_RUN_ENV = "RIGHT_RELEASE_QA_STAGE";
const CLOCK_SKEW_MS = 60_000;
const HEX64 = /^[a-f0-9]{64}$/;

const sha256Of = (bytes) => createHash("sha256").update(bytes).digest("hex");

export function criticalJourneyIds(manifestText, platform) {
  const os = PLATFORM_OS[platform];
  if (!os) throw new Error(`unknown platform ${platform}`);
  const journeys = loadTomlParse()(manifestText).journey;
  if (!Array.isArray(journeys)) return [];
  return journeys.filter((journey) => journey?.release_critical === true && Array.isArray(journey.platforms) && journey.platforms.includes(os))
    .map((journey) => String(journey.id)).sort();
}

export function criticalJourneySelectionProblems(manifestText, platform, selected = []) {
  const os = PLATFORM_OS[platform];
  if (!os) throw new Error(`unknown platform ${platform}`);
  const journeys = loadTomlParse()(manifestText).journey;
  const critical = (Array.isArray(journeys) ? journeys : []).filter((journey) => journey?.release_critical === true && Array.isArray(journey.platforms) && journey.platforms.includes(os));
  if (!critical.length) return [`the journeys manifest declares no release-critical journey for ${os}; zero is never a pass`];
  const problems = [];
  // The runner defaults to every critical ID only when no --id was supplied.
  // The receipt always requires the entire platform set, even after an explicit selection.
  if (selected.length) {
    const missing = critical.map((journey) => String(journey.id)).filter((id) => !selected.includes(id));
    if (missing.length) problems.push(`qa.journeys.args.installed omits release-critical journeys for ${os}: ${missing.join(", ")}`);
  }
  const adapterJourneys = critical.filter((journey) => journey.runner === "adapter");
  const scenarioJourneys = critical.filter((journey) => journey.runner !== "adapter");
  if (adapterJourneys.length && scenarioJourneys.length) {
    problems.push(`the release-critical journeys for ${os} mix adapter journeys (${adapterJourneys.map((j) => j.id).join(", ")}) and scenario journeys (${scenarioJourneys.map((j) => j.id).join(", ")}); one run builds once, so they cannot share the installed-QA run`);
  }
  const adapters = [...new Set(adapterJourneys.map((journey) => String(journey.adapter ?? "")))].sort();
  if (adapters.length > 1) {
    problems.push(`the release-critical journeys for ${os} name ${adapters.length} adapters (${adapters.join(", ")}); one run builds for exactly one adapter, and every release-critical journey must be in the one receipt: put them behind one adapter, or leave one journey release-critical`);
  }
  return problems;
}

export function validateJourneysReceipt({ runnerFile, runnerSha256, receiptFile, manifestFile, manifestRelPath, platform, spawn = spawnSync }) {
  const problems = [];
  let bytes, receipt, manifestBytes;
  try { bytes = readFileSync(receiptFile); receipt = JSON.parse(bytes.toString("utf8")); }
  catch (error) { return { ok: false, problems: [`journeys receipt is unreadable (${receiptFile}): ${error.message}`], block: null }; }
  try { manifestBytes = readFileSync(manifestFile); }
  catch (error) { return { ok: false, problems: [`journeys manifest is unreadable (${manifestFile}): ${error.message}`], block: null }; }
  const os = PLATFORM_OS[platform];
  if (!JOURNEYS_RECEIPT_SCHEMAS.has(receipt.schema)) problems.push(`journeys receipt schema is ${JSON.stringify(receipt.schema)}, expected one of ${[...JOURNEYS_RECEIPT_SCHEMAS].join(", ")}`);
  if (receipt.runner !== "rightkit-qa") problems.push("journeys receipt was not produced by the rightkit-qa runner");
  if (receipt.host?.os !== os) problems.push(`journeys receipt ran on ${receipt.host?.os}, this release is ${os}`);
  if (receipt.selection?.platform !== os) problems.push(`journeys receipt selected platform ${receipt.selection?.platform}, this release is ${os}`);
  if (receipt.manifest?.sha256 !== sha256Of(manifestBytes)) problems.push("journeys receipt was run against a different journeys manifest than the committed one");
  if (!/^[a-f0-9]{40}$/.test(receipt.source?.tree ?? "")) problems.push("journeys receipt source.tree is not a 40-hex tree");
  if (receipt.source?.dirty !== false) problems.push("journeys receipt records a dirty source tree");

  const run = spawn(runnerFile, ["journeys", "validate-receipt", receiptFile, "--manifest", manifestFile, "--tree", String(receipt.source?.tree ?? "")], { encoding: "utf8", windowsHide: true, maxBuffer: 16 * 1024 * 1024 });
  const lines = String(run?.stdout ?? "").split(/\r?\n/).filter(Boolean);
  const accepted = run?.status === 0 && /: ACCEPTED$/.test(lines.at(-1) ?? "");
  if (!accepted) problems.push(`rightkit-qa journeys validate-receipt refused the receipt (exit ${run?.status ?? "none"}): ${lines.slice(0, 5).join(" | ") || String(run?.stderr ?? "").trim() || "no output"}`);

  let required = [];
  try { required = criticalJourneyIds(manifestBytes.toString("utf8"), platform); }
  catch (error) { problems.push(`journeys manifest cannot be parsed: ${error.message}`); }
  if (!required.length) problems.push(`the journeys manifest declares no release-critical journey for ${os}; zero is never a pass`);
  const byId = new Map((receipt.journeys ?? []).map((journey) => [journey.id, journey]));
  for (const id of required) {
    const journey = byId.get(id);
    if (!journey) problems.push(`release-critical journey ${id} has no result in the receipt`);
    else if (journey.status !== "passed") problems.push(`release-critical journey ${id} is ${journey.status}`);
    else if (journey.release_critical !== true) problems.push(`release-critical journey ${id} is not marked release_critical in the receipt`);
  }
  const driven = (Array.isArray(receipt.launched) ? receipt.launched : []).filter((item) => item?.role === "app")
    .map((item) => ({ name: path.win32.basename(String(item.path ?? "")), sha256: String(item.sha256 ?? "") }));
  const block = {
    schema: JOURNEYS_RECEIPT_SCHEMAS.has(receipt.schema) ? receipt.schema : JOURNEYS_RECEIPT_SCHEMA, receiptSha256: sha256Of(bytes), runId: String(receipt.run_id ?? ""), verdict: String(receipt.verdict ?? ""),
    hostOs: String(receipt.host?.os ?? ""), selectionPlatform: String(receipt.selection?.platform ?? ""), tree: String(receipt.source?.tree ?? ""),
    startedAt: String(receipt.started_at ?? ""), endedAt: String(receipt.ended_at ?? ""), runnerVersion: String(receipt.runner_version ?? ""),
    validator: { runnerSha256, exitCode: run?.status ?? null, accepted },
    manifest: { path: manifestRelPath, sha256: sha256Of(manifestBytes) },
    required, results: (receipt.journeys ?? []).map((journey) => ({ id: String(journey.id), status: String(journey.status), releaseCritical: journey.release_critical === true })),
    // The app executable the adapter reported driving (role "app"); hardenQaReceipt refuses one that is not the sealed build.
    ...(driven.length ? { drivenExecutables: driven } : {}),
  };
  return { ok: problems.length === 0, problems, block };
}

export function journeyRequiredItem({ floorId, validation }) {
  const results = validation.block?.results ?? [];
  const status = validation.ok ? "passed" : validation.block ? "failed" : "missing";
  return { id: floorId, status, evidenceChecks: results.map((result) => ({ name: result.id, status: result.status })), ...(validation.ok ? {} : { problems: validation.problems }) };
}

const readCommitted = ({ repoRoot, commit, file, gitRunner = spawnSync }) => {
  const result = gitRunner("git", ["-C", repoRoot, "show", `${commit}:${file}`], { encoding: "utf8", windowsHide: true, maxBuffer: 64 * 1024 * 1024 });
  if (result?.status !== 0) throw new Error(`git show ${commit.slice(0, 12)}:${file} failed`);
  return String(result.stdout);
};

export function runnerApprovalProblem(policy, digest, platform) {
  if (policy.revokedRunners?.includes(digest)) return "rightkit-qa runner digest was revoked";
  const approved = approvedRunnerDigests(policy);
  if (!approved.length) return "no rightkit-qa runner digest is approved in qa-admission-policy.json";
  if (!approved.includes(digest)) return `rightkit-qa runner sha256 ${String(digest).slice(0, 16)} is not an approved runner`;
  const entries = policy.approvedRunners.filter((runner) => runner.sha256 === digest);
  if (!entries.some((runner) => !runner.platform || runner.platform === platform)) {
    return `rightkit-qa runner sha256 ${digest.slice(0, 16)} is approved only for ${[...new Set(entries.map((runner) => runner.platform))].sort().join(", ")}, this is ${platform}`;
  }
  return null;
}

export function hardenQaReceipt({
  receipt, stage, platform, releaseId, policy, floor, repoRoot, configName, gitRunner, env = process.env, now = () => new Date(), pid = process.pid, signingStartedAt,
}) {
  const command = qaCommandFor({ stage, platform, releaseId, configName });
  const refuse = (reason) => { throw new QaAdmissionError(`${stage} QA receipt rejected: ${reason}`, { command }); };

  if (receipt.platform !== platform) refuse(`receipt is for platform ${receipt.platform}, this is ${platform}`);
  if (receipt.releaseId !== releaseId) refuse(`receipt is for release ${receipt.releaseId}, this is ${releaseId}`);

  const problem = runnerApprovalProblem(policy, receipt.runner?.sha256, platform);
  if (problem) refuse(problem);

  const mapping = floor?.journeys;
  if (!mapping?.floorId) refuse("the QA floor does not map the journey floor id to a journeys receipt");
  const journeys = receipt.journeys;
  if (!journeys) refuse("receipt carries no journeys receipt block; run `rightkit-qa journeys run` through `right-release qa` (qa.journeys in the release config)");
  const os = PLATFORM_OS[platform];
  if (!JOURNEYS_RECEIPT_SCHEMAS.has(journeys.schema)) refuse(`journeys receipt schema is ${journeys.schema}`);
  if (journeys.verdict !== "passed" || journeys.validator?.accepted !== true || journeys.validator?.exitCode !== 0) refuse("the journeys receipt was not accepted by rightkit-qa journeys validate-receipt");
  if (journeys.validator?.runnerSha256 !== receipt.runner?.sha256) refuse("the journeys receipt was validated by a different runner than the one pinned");
  if (journeys.hostOs !== os || journeys.selectionPlatform !== os) refuse(`journeys receipt is for ${journeys.hostOs}/${journeys.selectionPlatform}, this is ${os}`);
  if (journeys.tree !== receipt.tree) refuse("journeys receipt source tree differs from the QA receipt tree");
  if (!HEX64.test(journeys.receiptSha256 ?? "") || !HEX64.test(journeys.manifest?.sha256 ?? "")) refuse("journeys block has malformed digests");
  let committedManifest;
  try { committedManifest = readCommitted({ repoRoot, commit: receipt.commit, file: journeys.manifest.path, gitRunner }); }
  catch (error) { refuse(`the journeys manifest at the receipt's commit cannot be read: ${error.message}`); }
  if (sha256Of(committedManifest) !== journeys.manifest.sha256) refuse("the journeys manifest committed at the receipt's commit differs from the one the journeys run used");
  let required;
  try { required = criticalJourneyIds(committedManifest, platform); } catch (error) { refuse(`journeys manifest cannot be parsed: ${error.message}`); }
  if (!required.length) refuse(`the journeys manifest declares no release-critical journey for ${os}; zero is never a pass`);
  const byId = new Map((journeys.results ?? []).map((result) => [result.id, result]));
  const notPassed = required.filter((id) => byId.get(id)?.status !== "passed" || byId.get(id)?.releaseCritical !== true);
  if (notPassed.length) refuse(`release-critical journeys not passed on ${os}: ${notPassed.map((id) => `${id} (${byId.get(id)?.status ?? "missing"})`).join(", ")}`);
  if (stage === "installed") {
    const sealed = new Set((receipt.tested?.sealed ?? []).map((entry) => entry?.sha256));
    const driven = [...(journeys.drivenExecutables ?? []).map((entry) => entry?.sha256), ...(journeys.results ?? []).filter((result) => result.drivenExecutableSha256 !== undefined).map((result) => result.drivenExecutableSha256)];
    const foreign = driven.find((sha) => !sealed.has(sha));
    if (foreign !== undefined) refuse(`a journey drove an executable that is not the sealed build (sha256 ${String(foreign).slice(0, 16)})`);
  }
  const item = (receipt.required ?? []).find((entry) => entry.id === mapping.floorId);
  if (item?.status !== "passed") refuse(`floor id ${mapping.floorId} is ${item?.status ?? "not recorded"}`);

  const exec = receipt.execution;
  if (!exec) refuse("receipt records no execution window; it predates the signing/test separation rule");
  const at = (value) => Date.parse(value);
  const [started, finished, created, nowMs] = [at(exec.startedAt), at(exec.finishedAt), at(receipt.createdAt), now().getTime()];
  if ([started, finished, created].some(Number.isNaN)) refuse("execution window has malformed timestamps");
  if (!(started <= finished)) refuse("execution window ends before it starts");
  if (finished > created) refuse("the receipt was sealed before the test run finished (sealing overlapped test execution)");
  const signing = signingStartedAt ? at(signingStartedAt) : nowMs;
  if (Number.isNaN(signing) || finished > signing) refuse("signing began before the test run finished (signing overlapped test execution)");
  if (created > nowMs + CLOCK_SKEW_MS) refuse("receipt is dated in the future");
  const jStart = at(journeys.startedAt), jEnd = at(journeys.endedAt);
  if (Number.isNaN(jStart) || Number.isNaN(jEnd) || jStart < started - CLOCK_SKEW_MS || jEnd > finished + CLOCK_SKEW_MS) refuse("the journeys run is not inside the recorded execution window");
  const testPids = exec.runnerPids;
  if (!Array.isArray(testPids) || !testPids.length || testPids.some((value) => !Number.isInteger(value) || value < 1)) refuse("receipt records no test process ids");
  if (testPids.includes(exec.sealerPid)) refuse("the sealing process is a test process");
  if (testPids.includes(pid)) refuse("admission is running inside a test process");
  if (env?.[QA_RUN_ENV]) refuse(`${QA_RUN_ENV} is set: admission or signing was invoked from inside a QA run`);
  return { requiredJourneyIds: required, testPids };
}

export const relativePosix = (root, file) => path.relative(root, file).split(path.sep).join("/");
