import { existsSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";
import { verifyOwnershipEvidence } from "./ownership-evidence.mjs";
import { assertPrimaryReleaseCheckout } from "./release-invocation.mjs";
import { verifySealedRelease } from "./release-state.mjs";
import { gateAdmissionRefusal, readGateStored } from "./gate-release-admission.mjs";
import { assertCleanSource } from "./source-gate.mjs";
import { platformDirOf } from "./platform-dir.mjs";

export function assertUploadTier(tier) {
  if (tier !== "patch" && tier !== "update") throw new Error("tier is required (patch|update)");
  return tier;
}

export function resolveGitHubDistribution(releaseConfig, requestedRepo = "") {
  if (releaseConfig?.distribution?.provider !== "github-releases") {
    throw new Error("release config distribution.provider must be github-releases");
  }
  const configuredRepo = releaseConfig?.distribution?.repository ?? "";
  if (!configuredRepo) throw new Error("release config distribution.repository is required for github-releases");
  if (requestedRepo && requestedRepo !== configuredRepo) throw new Error(`--repo must match configured distribution.repository (${configuredRepo})`);
  return configuredRepo;
}

export async function authorizeGitHubUpload({
  command = "right-release upload",
  tier,
  releaseId,
  platform,
  cwd = process.cwd(),
  configName = defaultReleaseConfigFile(cwd),
  repo = "",
  readStored = readGateStored,
}) {
  assertUploadTier(tier);
  if (!releaseId) throw new Error("--release is required");
  if (platform !== "win" && platform !== "mac") throw new Error("--platform must be win or mac");

  const repoRoot = git(cwd, ["rev-parse", "--show-toplevel"]);
  assertPrimaryReleaseCheckout(repoRoot);
  const candidateCommit = git(repoRoot, ["rev-parse", "HEAD"]);
  assertCleanSource({
    status: git(repoRoot, ["status", "--porcelain=v1", "-z", "--untracked-files=all"]),
    commandId: command,
  });
  const platformDir = platformDirOf(platform);
  const sealed = verifySealedRelease(path.join(repoRoot, ".right-release", "sealed", releaseId, platformDir));
  if (sealed.manifest.commit !== candidateCommit) throw new Error("sealed release was built from a different commit than the current checkout");
  // The seal must name what the gate stored for this commit, and the gate must still say so (orthic#36 RK-03). Asked once, `gate stored` only.
  const admissionRefusal = gateAdmissionRefusal({ gateAdmission: sealed.manifest.gateAdmission, commit: candidateCommit, readStored: ({ commit, to, requireOutputs }) => readStored({ commit, repo: repoRoot, ...(to ? { to } : {}), ...(requireOutputs !== undefined ? { requireOutputs } : {}) }), files: sealed.manifest.files, manifest: sealed.manifest });
  if (admissionRefusal) throw new Error(`gate admission refused: ${admissionRefusal}`);

  const configPath = path.resolve(cwd, configName);
  if (!existsSync(configPath)) throw new Error(`release config is required: ${configName}`);
  const releaseConfig = await importReleaseConfig(configPath, { query: `upload=${Date.now()}` });
  const ownership = verifyOwnershipEvidence(sealed.manifest.ownershipEvidence, repoRoot, path.dirname(configPath));
  if (!ownership.ok) throw new Error(`sealed ownership evidence rejected: ${ownership.reason}`);
  const configuredRepo = resolveGitHubDistribution(releaseConfig, repo);

  return { repoRoot, platformDir, sealed, configPath, releaseConfig, repo: configuredRepo };
}

function git(cwd, runArgs) {
  const result = spawnSync("git", runArgs, { cwd, encoding: "utf8", windowsHide: true });
  if (result.status !== 0) throw new Error(`git ${runArgs.join(" ")} failed: ${result.stderr}`);
  return result.stdout.trim();
}
