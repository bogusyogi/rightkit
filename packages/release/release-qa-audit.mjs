import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { hardenQaReceipt } from "./release-qa-hardening.mjs";
import { admissionModeFor, loadAdmissionPolicy } from "./release-qa-policy.mjs";
import { assertInstalledQaAdmission, loadQaFloor, QaAdmissionError, qaReceiptPath, readQaReceipt } from "./release-qa-receipt.mjs";
import { platformDirOf, platformOfDir } from "./platform-dir.mjs";
import { sealedQaReceiptProblem } from "./step1c.mjs";


const MOBILE_PLATFORMS = new Set(["ios", "android"]);

const refusalReason = (error) => String(error.message).split("\n  run:")[0];

export const appOfReleaseId = (releaseId) => String(releaseId).match(/^(.+?)-\d+\.\d+\.\d+(?:[-+].*)?-[0-9a-f]{8}$/)?.[1] ?? String(releaseId);

// The installed floor requires launch and critical journeys on desktop.
// A per-app policy can add refusal context, but cannot waive this floor.
function admitInstalled(check, { mode, app }) {
  try { return check(); }
  catch (error) {
    if (error?.code !== "QA_ADMISSION_REFUSED" || mode.mode !== "refuse") throw error;
    throw new QaAdmissionError(`QA admission refused for ${app} (policy refuse since ${mode.since} by ${mode.set_by}): ${refusalReason(error)}`, { command: error.command ?? undefined });
  }
}

function policyContext(opts, hooks = {}, stage) {
  const loaded = hooks.policy ?? loadAdmissionPolicy({ dir: hooks.policyDir, env: opts.env });
  const app = opts.app ?? opts.manifest?.app ?? appOfReleaseId(opts.releaseId ?? opts.manifest?.releaseId);
  return { loaded, app, mode: admissionModeFor(loaded.policy, app, stage) };
}

function hardening(stage, opts, loaded, hooks) {
  const releaseId = opts.releaseId ?? opts.manifest?.releaseId;
  return (receipt) => hardenQaReceipt({
    receipt, stage, platform: opts.platform, releaseId, policy: loaded.policy, floor: loadQaFloor(opts.floorDir).floor,
    repoRoot: opts.repoRoot, configName: opts.configName, gitRunner: opts.gitRunner, env: opts.env ?? process.env, now: hooks.now, pid: hooks.pid, signingStartedAt: hooks.signingStartedAt,
  });
}

export const installedQaRecordPath = ({ repoRoot, releaseId, platform }) =>
  path.join(repoRoot, ".right-release", "state", releaseId, platformDirOf(platform), "qa-installed.json");

export function admitInstalledQa(opts, { provider, recordResult = true, now = () => new Date(), ...hooks } = {}) {
  if (MOBILE_PLATFORMS.has(opts.platform)) {
    const record = { status: "not-applicable", reason: `${opts.platform} has no installed QA lane; qualification is the store test track`, checkedAt: now().toISOString(), provider };
    if (!recordResult) return record;
    const file = installedQaRecordPath({ repoRoot: opts.repoRoot, releaseId: opts.manifest.releaseId, platform: opts.platform });
    try {
      mkdirSync(path.dirname(file), { recursive: true });
      writeFileSync(file, `${JSON.stringify(record, null, 2)}\n`);
    } catch (error) {
      (hooks.warn ?? ((line) => console.error(line)))(`[right-release] could not record the ${opts.platform} QA status at ${file} (${error.message}); release continues.`);
    }
    return record;
  }
  const { loaded, app, mode } = policyContext(opts, hooks, "installed");
  const harden = hardening("installed", opts, loaded, { ...hooks, now });
  let verifiedReceipt = null;
  const result = admitInstalled(() => assertInstalledQaAdmission({
    ...opts,
    afterVerify: (receipt) => { verifiedReceipt = receipt; return harden(receipt); },
  }), { mode, app });
  const record = {
    status: "passed",
    receiptDigest: result.digest,
    checkedAt: now().toISOString(),
    provider,
  };
  if (!recordResult) return { ...record, verifiedReceipt };
  const file = installedQaRecordPath({ repoRoot: opts.repoRoot, releaseId: opts.manifest.releaseId, platform: opts.platform });
  try {
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, `${JSON.stringify(record, null, 2)}\n`);
  } catch (error) {
    (hooks.warn ?? ((line) => console.error(line)))(`[right-release] QA warning: could not record installed QA status at ${file} (${error.message}); release continues.`);
  }
  // The verified receipt object is returned for L18 only; it is never written to qa-installed.json.
  return { ...record, verifiedReceipt };
}

// QA informs the owner and never decides a publication (docs/design/SUITE-QA-ARCHITECTURE.md, section 4): a missing or
// refused receipt is reported here, and the publisher goes on.
export function reportInstalledQa({ sealedPackageSha256, ...opts }, { log = (line) => console.log(line), ...hooks } = {}) {
  let problem;
  try {
    const admitted = admitInstalledQa(opts, hooks);
    problem = sealedL18Problem({ verifiedReceipt: admitted.verifiedReceipt, platform: opts.platform, sealedPackageSha256 });
  } catch (error) { problem = error.message; }
  // An earlier run's "passed" must not outlive the receipt it was read from.
  if (problem && hooks.recordResult !== false) rmSync(installedQaRecordPath({ repoRoot: opts.repoRoot, releaseId: opts.manifest.releaseId, platform: opts.platform }), { force: true });
  log(`[right-release] installed QA: ${problem ? `not passed (${problem})` : "passed"}; publication does not depend on it`);
  return { passed: !problem, problem: problem ?? null };
}

// L18 evaluates the receipt object that admitInstalledQa verified, never a second read of the file on disk.
// A mobile platform has no installed QA lane and no receipt, so there is nothing to derive.
export function sealedL18Problem({ verifiedReceipt, platform, sealedPackageSha256 }) {
  if (MOBILE_PLATFORMS.has(platform)) return null;
  return sealedQaReceiptProblem(verifiedReceipt ?? null, { sealedPackageSha256 });
}
const readJson = (file) => { try { return JSON.parse(readFileSync(file, "utf8")); } catch { return null; } };
const subdirs = (dir) => (existsSync(dir) ? readdirSync(dir, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name) : []);

function installedStatus({ repoRoot, releaseId, platformDir }) {
  const stateDir = path.join(repoRoot, ".right-release", "state", releaseId, platformDir);
  const record = readJson(path.join(stateDir, "qa-installed.json"));
  const published = existsSync(stateDir) && readdirSync(stateDir).some((name) => /^verified-.*\.json$/.test(name));
  if (record) return { uploaded: true, status: record.status, ...(record.reason ? { reason: record.reason } : {}), ...(record.checkedAt ? { checkedAt: record.checkedAt } : {}) };
  if (!published) return { uploaded: false, status: "not-uploaded" };
  if (MOBILE_PLATFORMS.has(platformDir)) return { uploaded: true, status: "not-applicable", reason: `${platformDir} has no installed QA lane; qualification is the store test track` };
  const receipt = readQaReceipt(qaReceiptPath({ repoRoot, releaseId, platform: platformOfDir(platformDir), stage: "installed" }));
  if (receipt?.status === "passed") return { uploaded: true, status: "passed", reason: "legacy upload; receipt file present, not re-verified" };
  return { uploaded: true, status: "missing", reason: "uploaded with no recorded installed QA outcome" };
}

export function auditQa({ repoRoot, since } = {}) {
  const sealedRoot = path.join(repoRoot, ".right-release", "sealed");
  const rows = [];
  for (const releaseId of subdirs(sealedRoot).sort()) {
    for (const platformDir of subdirs(path.join(sealedRoot, releaseId)).sort()) {
      const manifest = readJson(path.join(sealedRoot, releaseId, platformDir, "release-manifest.json"));
      if (!manifest) continue;
      if (since && String(manifest.sealedAt ?? "") < since) continue;
      const installed = installedStatus({ repoRoot, releaseId, platformDir });
      const { uploaded, ...installedRest } = installed;
      rows.push({
        releaseId, platform: platformDir, version: manifest.version ?? null, sealedAt: manifest.sealedAt ?? null, uploaded,
        installed: installedRest,
        ok: !uploaded || installedRest.status === "passed" || installedRest.status === "not-applicable",
      });
    }
  }
  return { repoRoot, since: since ?? null, rows, ok: rows.every((row) => row.ok) };
}

export function formatAuditTable(report) {
  if (!report.rows.length) return "right-release qa audit: no sealed releases found";
  const header = ["release", "platform", "installed", "result"];
  const body = report.rows.map((row) => [row.releaseId, row.platform, row.installed.status, row.ok ? (row.uploaded ? "ok" : "ok (not uploaded)") : "FLAG"]);
  const widths = header.map((_, column) => Math.max(header[column].length, ...body.map((line) => line[column].length)));
  const line = (cells) => cells.map((cell, column) => cell.padEnd(widths[column])).join("  ").trimEnd();
  const flagged = report.rows.filter((row) => !row.ok);
  return [
    line(header), ...body.map(line),
    "",
    flagged.length
      ? `${flagged.length} uploaded build(s) lack passing QA:\n${flagged.map((row) => `  ${row.releaseId} ${row.platform}: ${[row.installed.status !== "passed" && row.installed.status !== "not-applicable" && `installed ${row.installed.status}${row.installed.reason ? ` (${row.installed.reason})` : ""}`].filter(Boolean).join("; ")}`).join("\n")}`
      : "all uploaded builds have passing QA",
  ].join("\n");
}

function repoRootOf(dir) {
  const result = spawnSync("git", ["-C", dir, "rev-parse", "--show-toplevel"], { encoding: "utf8", windowsHide: true });
  const top = result.status === 0 ? String(result.stdout ?? "").trim() : "";
  return top && existsSync(path.join(top, ".right-release")) ? top : path.resolve(dir);
}

export function auditMain(args, { stdout = (text) => console.log(text), stderr = (text) => console.error(text) } = {}) {
  let app = process.cwd(), json = false, since;
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (arg === "--app") app = args[++index];
    else if (arg === "--json") json = true;
    else if (arg === "--since") since = args[++index];
    else if (arg === "-h" || arg === "--help") { stdout("usage: right-release qa audit [--app <dir>] [--json] [--since <YYYY-MM-DD>]"); return 0; }
    else { stderr(`right-release qa audit: unknown argument: ${arg}`); return 2; }
  }
  if (!app) { stderr("right-release qa audit: --app requires a directory"); return 2; }
  if (since !== undefined && !/^\d{4}-\d{2}-\d{2}$/.test(since)) { stderr("right-release qa audit: --since must be YYYY-MM-DD"); return 2; }
  const report = auditQa({ repoRoot: repoRootOf(app), since });
  stdout(json ? JSON.stringify(report, null, 2) : formatAuditTable(report));
  return report.ok ? 0 : 1;
}
