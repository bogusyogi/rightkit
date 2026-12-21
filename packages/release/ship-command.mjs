#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { gateAdmissionRefusal, readGateStored } from "./gate-release-admission.mjs";
import { locateManagedGate } from "./gate/go-door.mjs";
import { platformDirOf } from "./platform-dir.mjs";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";
import { assertDesktopSeal, desktopPublisher } from "./desktop-publication.mjs";
import { admitInstalledQa, sealedL18Problem } from "./release-qa-audit.mjs";
import { digestBytes } from "./publication-artifacts.mjs";
import { verifySealedRelease } from "./release-state.mjs";
import { selectStoredApp } from "./stored-app-input.mjs";
import { verifyLockfileDigestForSeal } from "./sealed-file-binding.mjs";
import { validateUnsignedApp } from "./unsigned-app.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const CLI = path.join(here, "cli", "right-release.mjs");
const UPLOAD_RECEIPT_SCHEMA = "rightkit.upload-receipt/1";
const TIERS = new Set(["patch", "update"]);

export function uploadReceiptPath({ repoRoot, releaseId, platform }) {
  return path.join(repoRoot, ".right-release", "uploaded", releaseId, platformDirOf(platform), "upload.receipt.json");
}

export function readUploadReceipt(file) {
  try { return JSON.parse(readFileSync(file, "utf8")); } catch { return null; }
}

export function writeUploadReceipt(file, receipt) {
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, `${JSON.stringify(receipt, null, 2)}\n`);
}

export function uploadReceiptValid(receipt, { commit, platform, tier, files }) {
  if (!receipt || receipt.schema !== UPLOAD_RECEIPT_SCHEMA) return false;
  if (receipt.commit !== commit || receipt.platform !== platform || receipt.tier !== tier) return false;
  if (receipt.status !== "passed") return false;
  const want = [...(files ?? [])].map((f) => `${f.name}:${f.sha256}`).sort();
  const have = [...(receipt.files ?? [])].map((f) => `${f.name}:${f.sha256}`).sort();
  return want.length > 0 && JSON.stringify(want) === JSON.stringify(have);
}

const defaultRun = (cmd, args, cwd) => spawnSync(cmd, args, { cwd, stdio: "inherit", windowsHide: true });
const defaultGit = (cwd, args) => {
  const result = spawnSync("git", ["-C", cwd, ...args], { encoding: "utf8", windowsHide: true });
  if (result.status !== 0) throw new Error(`git ${args.join(" ")} failed: ${String(result.stderr ?? "").trim()}`);
  return String(result.stdout ?? "").trim();
};

export async function runShip({ platform, tier = null, configPath, dryRun = false, noUpload = false, deps = {} } = {}) {
  if (platform !== "mac" && platform !== "win") throw new Error("--platform must be mac or win");
  if (!noUpload && !TIERS.has(tier)) throw new Error("--tier must be patch or update (or pass --no-upload)");
  const resolvedConfig = path.resolve(configPath ?? defaultReleaseConfigFile());
  const appRoot = path.dirname(resolvedConfig);
  const git = deps.git ?? defaultGit;
  const repoRoot = deps.repoRoot ?? git(appRoot, ["rev-parse", "--show-toplevel"]);
  const commit = deps.commit ?? git(repoRoot, ["rev-parse", "HEAD"]);
  const config = deps.config ?? await importReleaseConfig(resolvedConfig, { query: `ship=${commit}` });
  if (!config?.app || !config?.version) throw new Error("release config must expose app and version");
  const releaseId = `${config.app}-${config.version}-${commit.slice(0, 8)}`;
  if (!/^[A-Za-z0-9][A-Za-z0-9._+-]{0,150}-[a-f0-9]{8}$/.test(releaseId)) throw new Error("invalid desktop release id");
  const sealedDir = path.join(repoRoot, ".right-release", "sealed", releaseId, platformDirOf(platform));
  const readStored = deps.readGateStored ?? readGateStored;
  const verifySealed = deps.verifySealedRelease ?? verifySealedRelease;
  const checkAdmission = deps.gateAdmissionRefusal ?? gateAdmissionRefusal;
  const admitQa = deps.admitInstalledQa ?? admitInstalledQa;
  const writeUpload = deps.writeUploadReceipt ?? writeUploadReceipt;
  const locateGate = deps.locateManagedGate ?? locateManagedGate;
  const run = deps.run ?? defaultRun;
  const log = deps.log ?? ((line) => console.log(line));
  const steps = [];

  const execStep = (step, cmd, args, cwd = appRoot) => {
    if (dryRun) {
      steps.push({ step, status: "would-run", reason: `${cmd} ${args.join(" ")}` });
      log(`[ship] ${step}: would run ${cmd} ${args.join(" ")}`);
      return true;
    }
    log(`[ship] ${step}: running`);
    const result = run(cmd, args, cwd);
    if (result?.status !== 0) {
      const reason = `${cmd} ${args.join(" ")} exited ${result?.status ?? result?.error?.message ?? "none"}`;
      steps.push({ step, status: "failed", reason });
      throw new Error(`ship stopped at ${step}: ${reason}`);
    }
    steps.push({ step, status: "passed", reason: "completed" });
    return true;
  };

  // 1. Up-front doctor checks (always run first).
  execStep("doctor", process.execPath, [CLI, "doctor", "--platform", platform, "--config", resolvedConfig]);

  const publisher = noUpload ? null : desktopPublisher(config);

  // 2. Build (skip when gate stored already holds the unsigned app for this commit).
  const stored = readStored({ commit, to: "build", repo: repoRoot });
  // A cold commit has a workspace report. A timeout or unreadable reply tells us nothing about whether a build is needed.
  if (!stored || stored.early) throw new Error(`ship stopped before build: ${stored?.problems?.join("; ") || "gate stored returned no build report"}`);
  const selected = stored.ok === true ? selectStoredApp(stored, { commit, platform, allowMissing: true }) : null;
  if (selected) {
    validateUnsignedApp(selected.metadata, { commit, platform, app: config.app, version: config.version });
    verifyLockfileDigestForSeal({ repoRoot, commit, lockfiles: selected.metadata.lockfiles });
    steps.push({ step: "build", status: "skipped", reason: `stored unsigned app already present for ${commit.slice(0, 12)}` });
    log(`[ship] build: skipped (stored unsigned app already present for ${commit.slice(0, 12)})`);
  } else {
    const located = locateGate({ env: process.env });
    if (!located?.gate) throw new Error(`ship stopped at build: ${located?.problem ?? "no managed gate located"}`);
    // The gate builds only the workspaces it is told to name. Its preflight record for the commit lists them, so ask it once.
    if (dryRun) {
      steps.push({ step: "preflight", status: "would-run", reason: `${located.gate} preflight ${repoRoot} --commit ${commit}` });
      log(`[ship] preflight: would run ${located.gate} preflight ${repoRoot} --commit ${commit}`);
      steps.push({ step: "build", status: "would-run", reason: `${located.gate} build ${repoRoot} --commit ${commit} --workspace <each workspace of the commit>` });
      log(`[ship] build: would run ${located.gate} build ${repoRoot} --commit ${commit} --workspace <each workspace of the commit>`);
    } else {
      log("[ship] preflight: running");
      const pre = run(located.gate, ["preflight", repoRoot, "--commit", commit], repoRoot);
      if (pre?.status !== 0) {
        const reason = `${located.gate} preflight ${repoRoot} --commit ${commit} exited ${pre?.status ?? pre?.error?.message ?? "none"}`;
        steps.push({ step: "preflight", status: "failed", reason });
        throw new Error(`ship stopped at preflight: ${reason}`);
      }
      steps.push({ step: "preflight", status: "passed", reason: "completed" });
      const record = readStored({ commit, to: "preflight", repo: repoRoot, requireOutputs: false });
      const workspaces = record?.ok === true && Array.isArray(record.workspaces) ? record.workspaces : [];
      if (!workspaces.length) {
        const reason = record?.problems?.join("; ") || `the gate's preflight record for ${commit.slice(0, 12)} names no workspace to build`;
        steps.push({ step: "build", status: "failed", reason });
        throw new Error(`ship stopped at build: ${reason}`);
      }
      execStep("build", located.gate, ["build", repoRoot, "--commit", commit, ...workspaces.flatMap((workspace) => ["--workspace", workspace])], repoRoot);
    }
  }

  // 3. Package / sign / seal (skip when a valid producer-bound seal already exists for this commit).
  let sealed = null;
  if (existsSync(path.join(sealedDir, "release-manifest.json"))) {
    try {
      const candidate = verifySealed(sealedDir, { allowTestSeal: noUpload });
      const refusal = candidate.manifest.commit === commit && candidate.manifest.gateAdmission?.binding === "producer"
        ? checkAdmission({ gateAdmission: candidate.manifest.gateAdmission, commit, repoRoot, readStored: (opts) => readStored({ ...opts, repo: repoRoot }), files: candidate.manifest.files, manifest: candidate.manifest })
        : "seal does not carry a producer admission for the current commit";
      if (!refusal) sealed = candidate;
    } catch { sealed = null; }
  }
  if (sealed) {
    steps.push({ step: "package", status: "skipped", reason: `sealed release ${releaseId} already verified for ${commit.slice(0, 12)}` });
    log(`[ship] package: skipped (sealed release ${releaseId} already verified)`);
  } else {
    execStep("package", process.execPath, [CLI, "package", "--platform", platform, "--config", resolvedConfig]);
    if (!dryRun) sealed = verifySealed(sealedDir, { allowTestSeal: noUpload });
  }

  // 4. Installed QA (skip when a verified passing receipt exists for this commit and sealed artifacts).
  if (sealed && !noUpload) assertDesktopSeal({ config, manifest: sealed.manifest, releaseId, commit, platform });
  let qaReady = false;
  if (sealed) {
    try {
      const admitted = admitQa({
        repoRoot, manifest: sealed.manifest, platform, configName: resolvedConfig,
        releaseConfigSha256: digestBytes(readFileSync(resolvedConfig)),
      }, { provider: config.distribution?.provider, recordResult: false });
      const sealedDigests = [digestBytes(readFileSync(sealed.manifestPath)), ...sealed.manifest.files.map((file) => file.sha256)];
      qaReady = admitted.status === "passed" && !sealedL18Problem({ verifiedReceipt: admitted.verifiedReceipt, platform, sealedPackageSha256: sealedDigests });
    } catch { qaReady = false; }
  }
  if (qaReady) {
    steps.push({ step: "qa", status: "skipped", reason: `installed QA receipt already passed for ${commit.slice(0, 12)}` });
    log(`[ship] qa: skipped (installed QA receipt already passed for ${commit.slice(0, 12)})`);
  } else {
    execStep("qa", process.execPath, [CLI, "qa", "--stage", "installed", "--platform", platform, "--release", releaseId, "--config", resolvedConfig]);
  }

  // A local receipt says what was uploaded previously. Only the provider can
  // establish that the same bytes and manifest are still served now.
  if (noUpload) {
    steps.push({ step: "upload", status: "skipped", reason: "--no-upload" });
    log("[ship] upload: skipped (--no-upload)");
  } else {
    execStep("upload", process.execPath, [CLI, publisher, "--release", releaseId, "--platform", platform, "--tier", tier, "--config", resolvedConfig]);
    if (!dryRun) {
      writeUpload(uploadReceiptPath({ repoRoot, releaseId, platform }), {
        schema: UPLOAD_RECEIPT_SCHEMA, releaseId, commit, platform, tier, status: "passed",
        provider: config.distribution.provider,
        files: sealed.manifest.files.map(({ name, sha256 }) => ({ name, sha256 })),
        uploadedAt: new Date().toISOString(),
      });
    }
  }

  return { releaseId, commit, platform, tier, steps };
}

export async function main(argv = process.argv.slice(2)) {
  let platform = process.platform === "win32" ? "win" : "mac";
  let tier = null;
  let configPath = defaultReleaseConfigFile();
  let dryRun = false;
  let noUpload = false;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--platform") platform = argv[++i];
    else if (arg === "--tier") tier = argv[++i];
    else if (arg === "--config") configPath = argv[++i];
    else if (arg === "--dry-run") dryRun = true;
    else if (arg === "--no-upload") noUpload = true;
    else if (arg === "-h" || arg === "--help") {
      console.log("usage: right-release ship --platform mac|win [--tier patch|update] [--config <file>] [--dry-run] [--no-upload]");
      return 0;
    } else {
      console.error(`right-release ship: unknown argument: ${arg}`);
      return 2;
    }
  }
  try {
    const result = await runShip({ platform, tier, configPath, dryRun, noUpload });
    console.log(`right-release ship: ${result.releaseId} (${platform}) done`);
    return 0;
  } catch (error) {
    console.error(`right-release ship: ${error.message}`);
    return 1;
  }
}

if (invokedDirectly(import.meta.url)) {
  main().then((code) => { process.exitCode = code; });
}
