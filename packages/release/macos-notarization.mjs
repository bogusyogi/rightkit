import { assertNoPrivateDevEntry } from "./qa-control-scan.mjs";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { RELEASE_CHILD_TIMEOUT_MS, childFailureText, releaseChildSync } from "./release-child.mjs";
import { MACOS_PORTABLE_SIGNING_CONTRACT } from "./macos-signing-contract.mjs";
import { detectMacSigningSession, runMacGuiNotarization } from "./macos-signing-session.mjs";
import { notarytoolAuthArgs } from "./notary-auth.mjs";

function checkedRun(args, run) {
  const result = run("xcrun", args, { encoding: "utf8", timeout: RELEASE_CHILD_TIMEOUT_MS.long });
  if (result.error || result.status !== 0) throw new Error(`xcrun ${args.slice(0, 2).join(" ")} failed: ${childFailureText(result)}`);
  return result.stdout ?? "";
}

export function stapleMacosArtifact(file, options = {}) {
  const { run = releaseChildSync, env = process.env } = options;
  file = path.resolve(file);
  if (!/\.(dmg|pkg|app)$/i.test(file)) throw new Error(`not a stapleable macOS artifact: ${file}`);
  if (detectMacSigningSession({ env, run }).guiRunner) {
    return { ...runMacGuiNotarization({ ...options, kind: "staple", file }).stapling[0], file };
  }
  const probe = run("xcrun", ["stapler", "validate", file], { encoding: "utf8", timeout: RELEASE_CHILD_TIMEOUT_MS.quick });
  if (probe.error) throw new Error(`cannot validate macOS staple: ${probe.error.message}`);
  const alreadyStapled = probe.status === 0;
  if (!alreadyStapled) checkedRun(["stapler", "staple", file], run);
  checkedRun(["stapler", "validate", file], run);
  return { file, alreadyStapled, validated: true };
}

function fileEvidence(file) {
  return { sha256: createHash("sha256").update(readFileSync(file)).digest("hex"), sizeBytes: statSync(file).size };
}

export const STAPLING_SKIPPED_PORTABLE = "portable-executables";

// The accepted record sits beside the receipt. It is not a receipt: sealing reads only the receipt, which is written after stapling.
function acceptedRecordPath(receiptPath) {
  return `${path.resolve(receiptPath)}.accepted.json`;
}

function readAcceptedRecord(file, archive) {
  let record;
  try { record = JSON.parse(readFileSync(file, "utf8")); }
  catch { return null; }
  if (record?.status !== "Accepted" || record.archive?.sha256 !== fileEvidence(archive).sha256) return null;
  return { status: record.status, id: record.id ?? null };
}

function writeAcceptedRecord(file, archive, result) {
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, `${JSON.stringify({ status: result.status, id: result.id ?? result.submissionId ?? null, archive: fileEvidence(archive) }, null, 2)}\n`);
}

export function notarizeMacosArtifact({ archive, receiptPath, authArgs, profile, app, staple = true, run = releaseChildSync, env = process.env, ...agentOptions }) {
  archive = path.resolve(archive);
  const stapleTargets = /\.(dmg|pkg)$/i.test(archive) ? [archive] : [];
  if (app) {
    const bundle = path.resolve(app);
    if (!/\.app$/i.test(bundle)) throw new Error(`notarize.app must name an app bundle: ${bundle}`);
    stapleTargets.push(bundle);
  }
  if (staple === false) {
    if (stapleTargets.length) throw new Error("notarize.staple: false applies only to archives of bare executables (no .dmg/.pkg archive and no notarize.app)");
  } else if (!stapleTargets.length) {
    throw new Error("notarization archives require notarize.app (or --app) for stapling their app bundle, or notarize.staple: false for bare executables");
  }
  assertNoPrivateDevEntry([archive, app && path.resolve(app)], "macOS notarization");
  let result, stapling;
  if (detectMacSigningSession({ env, run }).guiRunner) {
    const selectedProfile = profile ?? (authArgs?.[0] === "--keychain-profile" && authArgs.length === 2 ? authArgs[1] : undefined);
    const report = runMacGuiNotarization({ ...agentOptions, kind: "notarize", file: archive, app, profile: selectedProfile, env, run });
    result = report.notarization;
    stapling = report.stapling.map((item) => ({ ...item, file: stapleTargets.find((file) => realpathSync.native(file) === item.file) ?? item.file }));
  } else {
    authArgs ??= notarytoolAuthArgs({ profile, env });
    const saved = readAcceptedRecord(acceptedRecordPath(receiptPath), archive);
    if (saved) result = saved;
    else {
      try { result = JSON.parse(checkedRun(["notarytool", "submit", archive, "--wait", "--output-format", "json", ...authArgs], run)); }
      catch (error) { throw new Error(`macOS notarization failed for ${archive}: ${error.message}`); }
      if (result.status !== "Accepted") throw new Error(`notarization was not accepted for ${archive}: ${result.status ?? "missing status"}`);
      // The accepted submission is kept before stapling, so a stopped release staples it instead of notarizing again.
      writeAcceptedRecord(acceptedRecordPath(receiptPath), archive, result);
    }
    stapling = [...new Set(stapleTargets)].map((file) => stapleMacosArtifact(file, { run, env }));
  }
  const receipt = {
    schema: 1,
    signingContract: MACOS_PORTABLE_SIGNING_CONTRACT,
    archive: { file: archive, ...fileEvidence(archive) },
    notarization: { status: result.status, id: result.id ?? result.submissionId ?? null },
    stapling,
    ...(staple === false ? { staplingSkipped: STAPLING_SKIPPED_PORTABLE } : {}),
  };
  mkdirSync(path.dirname(path.resolve(receiptPath)), { recursive: true });
  writeFileSync(receiptPath, `${JSON.stringify(receipt, null, 2)}\n`);
  rmSync(acceptedRecordPath(receiptPath), { force: true });
  return receipt;
}

export function notarizeAppBundle({ app, receiptPath, profile, authArgs, zip, run = releaseChildSync, env = process.env, ...agentOptions }) {
  app = path.resolve(app);
  if (!/\.app$/i.test(app)) throw new Error(`notarize.app must name an app bundle: ${app}`);
  zip = path.resolve(zip ?? `${app}.zip`);
  rmSync(zip, { force: true });
  checkedDitto(["-c", "-k", "--keepParent", app, zip], run);
  return notarizeMacosArtifact({ archive: zip, receiptPath, profile, authArgs, app, run, env, ...agentOptions });
}

function checkedDitto(args, run) {
  const result = run("/usr/bin/ditto", args, { encoding: "utf8", timeout: RELEASE_CHILD_TIMEOUT_MS.long });
  if (result.error || result.status !== 0) throw new Error(`ditto failed: ${childFailureText(result)}`);
}

export function validateNotarizationReceipt({ receiptPath, archive, run = releaseChildSync }) {
  let receipt;
  try { receipt = JSON.parse(readFileSync(receiptPath, "utf8")); }
  catch { throw new Error(`missing or invalid macOS notarization receipt: ${receiptPath}`); }
  archive = path.resolve(archive);
  if (receipt.schema !== 1 || receipt.signingContract !== MACOS_PORTABLE_SIGNING_CONTRACT
    || path.resolve(receipt.archive?.file ?? "") !== archive || receipt.archive.sha256 !== fileEvidence(archive).sha256
    || receipt.notarization?.status !== "Accepted") throw new Error(`invalid macOS notarization receipt evidence: ${receiptPath}`);
  const stapling = receipt.stapling;
  if (receipt.staplingSkipped === STAPLING_SKIPPED_PORTABLE) {
    if (/\.(dmg|pkg|app)$/i.test(archive) || !Array.isArray(stapling) || stapling.length) {
      throw new Error(`invalid macOS notarization receipt: stapling may be skipped only for archives of bare executables: ${receiptPath}`);
    }
    return receipt;
  }
  if (!Array.isArray(stapling) || !stapling.length || stapling.some((item) => item.validated !== true || !/\.(dmg|pkg|app)$/i.test(item.file ?? ""))
    || (/\.(dmg|pkg|app)$/i.test(archive) && !stapling.some((item) => path.resolve(item.file) === archive))) {
    throw new Error(`missing macOS stapling evidence: ${receiptPath}; rerun notarization before sealing`);
  }
  for (const item of stapling) checkedRun(["stapler", "validate", path.resolve(item.file)], run);
  return receipt;
}
