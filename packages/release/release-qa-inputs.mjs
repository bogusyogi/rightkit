import { createHash } from "node:crypto";
import { existsSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { loadTomlParse, rethrowIfTomlLoadError } from "./toml-parser.mjs";
import { realHostPaths, resolveManagedRoots } from "./managed-roots.mjs";
import { checkWindowsQaInstall } from "./release-qa-installed.mjs";
import { isRunnerVersion, resolveManagedQaRunner } from "./qa-runner.mjs";
import { assertInsideSource } from "./release-source-identity.mjs";
import { loadQaFloor, validateAppQaConfig } from "./release-qa-receipt.mjs";
import { loadAdmissionPolicy } from "./release-qa-policy.mjs";
import { criticalJourneySelectionProblems, runnerApprovalProblem } from "./release-qa-hardening.mjs";
import { journeyIdsOf } from "./qa-journeys-prebuilt.mjs";

export const sha256File = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");

function resolveRunner({ qa, appRoot, platform = process.platform, runner = spawnSync }) {
  if (qa.runner) { const file = path.resolve(appRoot, qa.runner); if (!existsSync(file)) throw new Error(`qa.runner does not exist: ${file}`); return realpathSync(file); }
  const found = runner(platform === "win32" ? "where" : "which", ["rightkit-qa"], { encoding: "utf8", windowsHide: true });
  const file = String(found.stdout ?? "").split(/\r?\n/)[0].trim();
  if (found.status !== 0 || !file) throw new Error("rightkit-qa runner not found on PATH; install it (RightKit crates/rightkit-qa) or set qa.runner in the release config");
  return realpathSync(file);
}

export function assertSnapshotConfigured(qaConfigFile) {
  let table;
  try { table = loadTomlParse()(readFileSync(qaConfigFile, "utf8")); } catch (error) {
    rethrowIfTomlLoadError(error);
    throw new Error(`qa.config ${qaConfigFile} is not readable TOML: ${error.message}`);
  }
  const snapshot = table?.snapshot;
  const named = snapshot && typeof snapshot === "object" && (
    (typeof snapshot.app_name === "string" && snapshot.app_name.trim()) || (Array.isArray(snapshot.extra_paths) && snapshot.extra_paths.length) || snapshot.suite_shared === true || snapshot.android);
  if (!named) throw new Error(`QA journeys run on the real app data under a snapshot and restore (GATE-CONTRACT GC-A10, rightkit#1437): ${qaConfigFile} has no usable [snapshot] table (app_name, extra_paths, suite_shared or android, plus process_names and the [[snapshot.credentials]] items a journey changes). Declare it; no memory backend, test-mode or dummy data stands in for it`);
}

export function qaPlan(qa, stage, floorDir) {
  const { floor, digest: floorDigest } = loadQaFloor(floorDir);
  const problems = validateAppQaConfig(qa, floor, stage);
  if (problems.length) throw new Error(`release config QA plan does not meet the protected QA floor:\n- ${problems.join("\n- ")}`);
  return { floor, floorDigest };
}

// Resolve once per invocation, from the same selected source as packaging.
// Looking up a runner must never provision keys, install the app or launch a journey.
export function qaExecutionInputs({ qa, appRoot, platform, release, deps = {} }) {
  const inside = (file, label) => { if (release) assertInsideSource(release, file, label); };
  const journeysConfig = qa.journeys ?? null;
  inside(path.resolve(appRoot, qa.config), "qa.config");
  if (journeysConfig) {
    inside(path.resolve(appRoot, journeysConfig.manifest ?? "journeys.toml"), "qa.journeys.manifest");
    if (journeysConfig.receipt) inside(path.resolve(appRoot, String(journeysConfig.receipt)), "qa.journeys.receipt");
  }
  if (qa.runner && !deps.runnerFile) inside(path.resolve(appRoot, qa.runner), "qa.runner");
  let managedRunner = null;
  let runnerFile = deps.runnerFile;
  if (!runnerFile) {
    if (!qa.runner && isRunnerVersion(qa.version)) {
      managedRunner = (deps.resolveManagedRunner ?? resolveManagedQaRunner)({ dataRoot: resolveManagedRoots({ env: deps.env ?? process.env }).gateRoot, platform, version: String(qa.version) });
      runnerFile = managedRunner.file;
    } else runnerFile = resolveRunner({ qa, appRoot });
  }
  const runnerSha = sha256File(runnerFile);
  if (managedRunner && managedRunner.sha256 !== runnerSha) throw new Error(`the managed rightkit-qa ${managedRunner.version} changed between its verification and its digest; refusing to seal`);
  const qaConfig = path.resolve(appRoot, qa.config);
  if (!existsSync(qaConfig)) throw new Error(`qa.config does not exist: ${qaConfig}`);
  if (journeysConfig) assertSnapshotConfigured(qaConfig);
  return { journeysConfig, qaConfig, managedRunner, runnerFile, runnerSha };
}

export function checkInstalledQaInputs({ qa, appRoot, platform, release, env = process.env }) {
  qaPlan(qa, "installed");
  if (qa.installed === false || !qa.journeys) throw new Error("installed QA requires a real installation and qa.journeys before publication");
  const problems = [];
  if (platform === "win" && process.platform === "win32") {
    try { checkWindowsQaInstall({ env, tmpdir: realHostPaths({ env }).tmpdir, installDir: qa.installed?.installDir }); }
    catch (error) { problems.push(error.message); }
  }
  // Report selection problems even when this host still needs its runner.
  // Use the same argv parser as the installed run and bind the read to the selected source.
  const manifest = path.resolve(appRoot, qa.journeys.manifest ?? "journeys.toml");
  try {
    if (release) assertInsideSource(release, manifest, "qa.journeys.manifest");
    const ids = qa.journeys.receipt ? [] : journeyIdsOf(qa.journeys.args?.installed ?? []);
    problems.push(...criticalJourneySelectionProblems(readFileSync(manifest, "utf8"), platform, ids));
  } catch (error) { problems.push(error.message); }
  let runnerSha;
  try {
    const input = qaExecutionInputs({ qa, appRoot, platform, release, deps: { env } });
    runnerSha = input.runnerSha;
    const refusal = runnerApprovalProblem(loadAdmissionPolicy({ env }).policy, runnerSha, platform);
    if (refusal) problems.push(refusal);
    else if (manifest === path.resolve(appRoot, "journeys.toml")) {
      // The runner owns the manifest schema and the static journey checks. Do
      // this before signing, without launching the app or executing a journey.
      const check = spawnSync(input.runnerFile, ["journeys", "check", "--root", appRoot], {
        cwd: appRoot, env, encoding: "utf8", windowsHide: true, timeout: 60_000,
      });
      if (check.status !== 0) problems.push(`rightkit-qa journeys check --root ${appRoot} failed (${check.error?.code ?? check.signal ?? check.status}). Resolve the manifest and source diagnostics before signing.`);
    }
  } catch (error) { problems.push(error.message); }
  if (problems.length) throw new Error(problems.join("; "));
  return `approved rightkit-qa ${runnerSha.slice(0, 16)} and critical journeys for ${platform}`;
}
