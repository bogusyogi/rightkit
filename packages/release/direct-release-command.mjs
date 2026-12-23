#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { CommandSpecError, loadAppConfig, relativeInside } from "./command-spec.mjs";
import {
  collectReleaseAsset,
  createPortableArchive,
  materializeDirectRelease,
  planBootstrapPublication,
  planPosixBootstrapPublication,
  renderPosixBootstrap,
  renderPowerShellBootstrap,
  sha256File,
  signReleaseManifestPosix,
  validatePosixBootstrap,
  validatePowerShellBootstrap,
} from "./direct-bootstrap.mjs";
import { defaultReleaseConfigFile } from "./release-config.mjs";
import { assertCleanSource } from "./source-gate.mjs";
import { assertIdentity, materializeCycloneDxSbom, materializeInTotoSlsaProvenance } from "./supply-chain-evidence.mjs";

const fail = (message) => { throw new CommandSpecError(message); };
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const KEYS = ["product", "repository", "minimumBootstrapVersion", "bootstrapVersion", "outputDir", "assets", "bootstrap"];
const ASSET_KEYS = ["target", "name", "archive", "sourceDir", "executablePath", "executablePaths", "nativeSignaturePolicy", "provenance", "sbom"];
const BOOTSTRAP_KEYS = [
  "installRootSubdir",
  "executablePath",
  "posixInstallRootSubdir",
  "posixExecutablePath",
  "acceptedPosixManifestSigners",
  "macosTeamId",
  "activationArgs",
  "statusArgs",
  "preflightArgs",
  "postSwapArgs",
  "windowsSwitchWaitSeconds",
  "expectedStatusKind",
  "expectedStatus",
  "healthAssertions",
  "priorExecutableMinVersion",
  "allowLocalReleaseRoot",
  "generatePosixBootstrap",
];

export function resolveDirectReleaseOptions(config, flags = {}) {
  const declared = config?.directRelease;
  if (!isObject(declared)) fail("no directRelease block in the release config; see right-release direct-release --help");
  const unknown = Object.keys(declared).filter((key) => !KEYS.includes(key));
  if (unknown.length) fail(`directRelease has unknown key(s): ${unknown.join(", ")} (allowed: ${KEYS.join(", ")})`);
  for (const key of ["product", "repository", "minimumBootstrapVersion", "bootstrapVersion"]) if (typeof declared[key] !== "string" || !declared[key]) fail(`directRelease.${key} is required`);
  if (typeof config.version !== "string" || !config.version) fail("the release config has no version");
  const outputDir = relativeInside(flags.outputDir ?? declared.outputDir ?? "dist/direct-release", "directRelease.outputDir");
  if (!Array.isArray(declared.assets) || declared.assets.length === 0) fail("directRelease.assets must list at least one asset");
  const assets = declared.assets.map((asset, index) => {
    const where = `directRelease.assets[${index}]`;
    if (!isObject(asset)) fail(`${where} must be an object`);
    const bad = Object.keys(asset).filter((key) => !ASSET_KEYS.includes(key));
    if (bad.length) fail(`${where} has unknown key(s): ${bad.join(", ")} (allowed: ${ASSET_KEYS.join(", ")})`);
    for (const key of ["target", "name", "archive", "executablePath", "nativeSignaturePolicy"]) if (typeof asset[key] !== "string" || !asset[key]) fail(`${where}.${key} is required`);
    for (const key of ["archive", "sourceDir", "provenance", "sbom"]) if (asset[key] !== undefined) relativeInside(asset[key], `${where}.${key}`);
    if (asset.executablePaths !== undefined) {
      if (!Array.isArray(asset.executablePaths) || asset.executablePaths.some((p) => typeof p !== "string" || !p.trim())) {
        fail(`${where}.executablePaths must be an array of relative paths`);
      }
      for (const p of asset.executablePaths) relativeInside(p, `${where}.executablePaths`);
    }
    if (asset.target.startsWith("windows-")) {
      if (!asset.archive.endsWith(".zip") || !asset.name.endsWith(".zip")) fail(`${where}: Windows direct-release archives must use .zip`);
    } else if (asset.target.startsWith("macos-") || asset.target.startsWith("linux-")) {
      if (asset.archive.endsWith(".tar.xz") || asset.name.endsWith(".tar.xz")) {
        fail(`${where}: macOS/Linux direct-release archives must use .tar.gz (not .tar.xz) for minimal Linux/Alpine compatibility`);
      }
      if (!asset.archive.endsWith(".tar.gz") || !asset.name.endsWith(".tar.gz")) {
        fail(`${where}: macOS/Linux direct-release archives must use .tar.gz`);
      }
    }
    if (asset.provenance !== undefined && !asset.provenance.endsWith(".intoto.jsonl")) fail(`${where}.provenance must end in .intoto.jsonl`);
    if (asset.sbom !== undefined && !asset.sbom.endsWith(".cdx.json")) fail(`${where}.sbom must end in .cdx.json`);
    return asset;
  });
  for (const key of ["provenance", "sbom"]) {
    const seen = new Set();
    for (const asset of assets) {
      if (asset[key] !== undefined) continue;
      if (seen.has(asset.target)) fail(`directRelease.assets share target ${asset.target} and omit provenance or sbom: their materialized file names would collide; name provenance and sbom for each`);
      seen.add(asset.target);
    }
  }
  if (!isObject(declared.bootstrap)) fail("directRelease.bootstrap is required (installRootSubdir, executablePath, activationArgs, statusArgs, health)");
  const badBootstrap = Object.keys(declared.bootstrap).filter((key) => !BOOTSTRAP_KEYS.includes(key));
  if (badBootstrap.length) fail(`directRelease.bootstrap has unknown key(s): ${badBootstrap.join(", ")} (allowed: ${BOOTSTRAP_KEYS.join(", ")})`);
  if (declared.bootstrap.postSwapArgs !== undefined && (!Array.isArray(declared.bootstrap.postSwapArgs) || declared.bootstrap.postSwapArgs.some((v) => typeof v !== "string"))) {
    fail("directRelease.bootstrap.postSwapArgs must be an array of strings");
  }
  if (declared.bootstrap.generatePosixBootstrap !== undefined && typeof declared.bootstrap.generatePosixBootstrap !== "boolean") {
    fail("directRelease.bootstrap.generatePosixBootstrap must be boolean");
  }
  for (const key of ["posixInstallRootSubdir", "posixExecutablePath"]) {
    if (declared.bootstrap[key] !== undefined && (typeof declared.bootstrap[key] !== "string" || !declared.bootstrap[key].trim())) {
      fail(`directRelease.bootstrap.${key} must be a non-empty string`);
    }
  }
  return { ...declared, outputDir, assets, version: config.version };
}

const gitText = (cwd, args) => {
  const result = spawnSync("git", args, { cwd, encoding: "utf8", windowsHide: true });
  if (result.status !== 0) throw new Error(`git ${args.join(" ")} failed: ${result.stderr || result.stdout}`);
  return String(result.stdout ?? "");
};

export function finalizeDirectRelease({
  appRoot,
  config,
  flags = {},
  dryRun = false,
  repoRoot = gitText(appRoot, ["rev-parse", "--show-toplevel"]).trim(),
  materialize = materializeDirectRelease,
  posixManifestSigner = null,
}) {
  const options = resolveDirectReleaseOptions(config, flags);
  const inApp = (relative) => path.join(appRoot, relative);
  const sourceCommit = gitText(repoRoot, ["rev-parse", "HEAD"]).trim();
  for (const asset of options.assets) {
    if (asset.sourceDir !== undefined && !(existsSync(inApp(asset.sourceDir)) && statSync(inApp(asset.sourceDir)).isDirectory())) fail(`${asset.name}: sourceDir ${asset.sourceDir} is not a directory`);
    if (asset.sourceDir === undefined && !existsSync(inApp(asset.archive))) fail(`${asset.name}: archive ${asset.archive} does not exist (name a sourceDir to have it built)`);
    for (const key of ["provenance", "sbom"]) if (asset[key] !== undefined && !existsSync(inApp(asset[key]))) fail(`${asset.name}: ${key} ${asset[key]} does not exist`);
    if (asset.provenance === undefined || asset.sbom === undefined) {
      try {
        assertIdentity({ product: options.product, version: options.version, target: asset.target, sourceCommit });
      } catch (error) {
        fail(`${asset.name}: ${error.message}`);
      }
    }
  }
  if (dryRun) return { dryRun: true, product: options.product, version: options.version, assets: options.assets.map((asset) => asset.name), outputDir: inApp(options.outputDir) };
  assertCleanSource({ status: gitText(repoRoot, ["status", "--porcelain=v1", "-z", "--untracked-files=all"]), commandId: "right-release direct-release finalize" });
  const outputDir = inApp(options.outputDir);
  mkdirSync(outputDir, { recursive: true });
  const tag = `v${options.version}`;
  const evidence = [];
  const assets = options.assets.map((asset) => {
    if (asset.sourceDir !== undefined) {
      createPortableArchive({
        sourceDir: inApp(asset.sourceDir),
        outputPath: inApp(asset.archive),
        executablePaths: [asset.executablePath, ...(asset.executablePaths ?? [])],
      });
    }
    const archivePath = inApp(asset.archive);
    const archiveFile = { name: asset.name, sha256: sha256File(archivePath), size: statSync(archivePath).size };
    const provenancePath = asset.provenance ? inApp(asset.provenance) : path.join(outputDir, `provenance-${asset.target}.intoto.jsonl`);
    const sbomPath = asset.sbom ? inApp(asset.sbom) : path.join(outputDir, `sbom-${asset.target}.cdx.json`);
    if (!asset.provenance) materializeInTotoSlsaProvenance({ outputPath: provenancePath, product: options.product, version: options.version, target: asset.target, sourceCommit, sourceRepository: `https://github.com/${options.repository}`, subjects: [archiveFile] });
    if (!asset.sbom) materializeCycloneDxSbom({ outputPath: sbomPath, product: options.product, version: options.version, target: asset.target, sourceCommit, files: [archiveFile] });
    evidence.push({ target: asset.target, provenancePath, sbomPath, materialized: !asset.provenance || !asset.sbom });
    return collectReleaseAsset({
      target: asset.target,
      name: asset.name,
      url: `https://github.com/${options.repository}/releases/download/${tag}/${asset.name}`,
      archivePath,
      executablePath: asset.executablePath,
      nativeSignaturePolicy: asset.nativeSignaturePolicy,
      provenancePath,
      sbomPath,
    });
  });
  const release = materialize({
    outputDir,
    manifestInput: { product: options.product, version: options.version, tag, sourceCommit, minimumBootstrapVersion: options.minimumBootstrapVersion, assets },
  });
  const hasWindows = options.assets.some((asset) => asset.target.startsWith("windows-"));
  const hasPosix = options.assets.some((asset) => asset.target.startsWith("macos-") || asset.target.startsWith("linux-")) || options.bootstrap.generatePosixBootstrap === true;
  let scriptPath;
  let planPath;
  let bootstrapSha256;
  if (hasWindows || !hasPosix) {
    const script = renderPowerShellBootstrap({
      product: options.product,
      repository: options.repository,
      bootstrapVersion: options.bootstrapVersion,
      acceptedManifestSigners: [release.signing.signer],
      ...options.bootstrap,
    });
    const validation = validatePowerShellBootstrap(script, { product: options.product, acceptedSignerIds: [release.signing.signer.id], allowLocalReleaseRoot: options.bootstrap.allowLocalReleaseRoot === true });
    if (!validation.valid) throw new Error(`generated bootstrap violates its own contract: ${validation.errors.join("; ")}`);
    scriptPath = path.join(outputDir, "install.ps1");
    writeFileSync(scriptPath, script);
    const plan = planBootstrapPublication({ product: options.product, bootstrapVersion: options.bootstrapVersion, scriptPath });
    planPath = path.join(outputDir, "bootstrap-publication-plan.json");
    writeFileSync(planPath, `${JSON.stringify(plan, null, 2)}\n`);
    bootstrapSha256 = plan.sha256;
  }
  let posixScriptPath;
  let posixPlanPath;
  let posixBootstrapSha256;
  let posixSignaturePath;
  if (hasPosix) {
    const envKeyPath = process.env.RIGHTKIT_POSIX_MANIFEST_PRIVATE_KEY_PATH;
    const signerConfig = posixManifestSigner ?? (envKeyPath ? {
      privateKeyPem: readFileSync(envKeyPath, "utf8"),
      keyId: process.env.RIGHTKIT_POSIX_MANIFEST_KEY_ID ?? options.bootstrap.acceptedPosixManifestSigners?.[0]?.id ?? "posix-manifest-signer",
    } : null);
    if (signerConfig) {
      const signedPosix = signReleaseManifestPosix({
        manifestPath: release.manifestPath,
        signaturePath: path.join(outputDir, "release-manifest.sig"),
        privateKeyPem: signerConfig.privateKeyPem,
        keyId: signerConfig.keyId,
      });
      posixSignaturePath = signedPosix.signaturePath;
    }
    const posixExecutablePath = options.bootstrap.posixExecutablePath ?? String(options.bootstrap.executablePath).replace(/\.exe$/i, "");
    const posixScript = renderPosixBootstrap({
      product: options.product,
      repository: options.repository,
      bootstrapVersion: options.bootstrapVersion,
      installRootSubdir: options.bootstrap.posixInstallRootSubdir ?? options.bootstrap.installRootSubdir,
      executablePath: posixExecutablePath,
      acceptedPosixManifestSigners: options.bootstrap.acceptedPosixManifestSigners ?? [],
      macosTeamId: options.bootstrap.macosTeamId ?? null,
      preflightArgs: options.bootstrap.preflightArgs ?? [],
      postSwapArgs: options.bootstrap.postSwapArgs ?? [],
      statusArgs: options.bootstrap.statusArgs ?? [],
      expectedStatusKind: options.bootstrap.expectedStatusKind,
      expectedStatus: options.bootstrap.expectedStatus,
      healthAssertions: options.bootstrap.healthAssertions ?? null,
      allowLocalReleaseRoot: options.bootstrap.allowLocalReleaseRoot === true,
    });
    const posixValidation = validatePosixBootstrap(posixScript, {
      product: options.product,
      allowLocalReleaseRoot: options.bootstrap.allowLocalReleaseRoot === true,
      acceptedPosixSignerIds: (options.bootstrap.acceptedPosixManifestSigners ?? []).map((signer) => signer.id),
    });
    if (!posixValidation.valid) throw new Error(`generated posix bootstrap violates its own contract: ${posixValidation.errors.join("; ")}`);
    posixScriptPath = path.join(outputDir, "install.sh");
    writeFileSync(posixScriptPath, posixScript, { mode: 0o755 });
    const posixPlan = planPosixBootstrapPublication({ product: options.product, bootstrapVersion: options.bootstrapVersion, scriptPath: posixScriptPath });
    posixPlanPath = path.join(outputDir, "bootstrap-posix-publication-plan.json");
    writeFileSync(posixPlanPath, `${JSON.stringify(posixPlan, null, 2)}\n`);
    posixBootstrapSha256 = posixPlan.sha256;
  }
  return {
    dryRun: false,
    product: options.product,
    version: options.version,
    sourceCommit,
    outputDir,
    manifestPath: release.manifestPath,
    signaturePath: release.signaturePath,
    ...(posixSignaturePath ? { posixSignaturePath } : {}),
    ...(scriptPath ? { scriptPath, planPath, bootstrapSha256 } : {}),
    ...(posixScriptPath ? { posixScriptPath, posixPlanPath, posixBootstrapSha256 } : {}),
    evidence,
  };
}

export function parseDirectReleaseArgs(argv) {
  const opts = { config: defaultReleaseConfigFile(), outputDir: undefined, dryRun: false };
  const [operation, ...rest] = argv;
  if (operation !== "finalize") throw new Error("expected: direct-release finalize [--config <file>] [--output-dir <dir>] [--dry-run]");
  for (let i = 0; i < rest.length; i += 1) {
    const arg = rest[i];
    if (arg === "--config" || arg === "--output-dir") {
      const value = rest[i + 1];
      if (!value || value.startsWith("--")) throw new Error(`${arg} needs a value`);
      opts[arg === "--output-dir" ? "outputDir" : "config"] = value;
      i += 1;
    } else if (arg === "--dry-run") opts.dryRun = true;
    else throw new Error(`unknown direct-release argument: ${arg}`);
  }
  return opts;
}

export async function main(argv = process.argv.slice(2)) {
  const opts = parseDirectReleaseArgs(argv);
  const { config, appRoot } = await loadAppConfig(opts.config);
  const outcome = finalizeDirectRelease({ appRoot, config, flags: { outputDir: opts.outputDir }, dryRun: opts.dryRun });
  if (outcome.dryRun) {
    console.log(`right-release direct-release finalize dry-run: ${outcome.product} ${outcome.version}: ${outcome.assets.join(", ")} -> ${outcome.outputDir}; nothing signed or written`);
    return 0;
  }
  console.log(`right-release direct-release finalize: ${outcome.product} ${outcome.version} at ${outcome.sourceCommit.slice(0, 12)}`);
  console.log(`manifest: ${outcome.manifestPath}\nsignature: ${outcome.signaturePath}`);
  if (outcome.scriptPath) console.log(`bootstrap (windows): ${outcome.scriptPath} (sha256 ${outcome.bootstrapSha256})\nplan (windows): ${outcome.planPath}`);
  if (outcome.posixScriptPath) console.log(`bootstrap (posix): ${outcome.posixScriptPath} (sha256 ${outcome.posixBootstrapSha256})\nplan (posix): ${outcome.posixPlanPath}`);
  for (const item of outcome.evidence) console.log(`evidence: ${item.provenancePath} and ${item.sbomPath} (${item.materialized ? "materialized" : "given"})`);
  return 0;
}

if (invokedDirectly(import.meta.url)) {
  main().then((code) => { process.exitCode = code; }, (error) => {
    console.error(`right-release direct-release: ${error.code ? `[${error.code}] ` : ""}${error.message}`);
    process.exitCode = 1;
  });
}
