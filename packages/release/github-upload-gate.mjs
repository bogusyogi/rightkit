import { verifyLockfileDigestForSeal } from "./sealed-file-binding.mjs";
import { readFileSync } from "node:fs";
import { verifySealedRelease } from "./release-state.mjs";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";
import { gateAdmissionRefusal, readGateStored } from "./gate-release-admission.mjs";
import { assertDesktopSeal, desktopPublicationCheckout, desktopPublisher } from "./desktop-publication.mjs";
import { digestBytes, verifyPublicationRelease } from "./publication-artifacts.mjs";
import { spawnSync } from "./background-process.mjs";
import { githubTag } from "./github-tag.mjs";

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

// Both publication commands must admit the sealed producer before executing
// the app's release config. Only a committed, hash-bound config chooses a provider.
export async function desktopPublicationSource({
  tier, releaseId, platform, cwd = process.cwd(), configName = defaultReleaseConfigFile(cwd), readStored = readGateStored,
}) {
  assertUploadTier(tier);
  const checkout = desktopPublicationCheckout({ cwd, configName, releaseId, platform, tier });
  const { configPath, repoRoot, commit: candidateCommit, sealedDir } = checkout;
  const sealed = verifySealedRelease(sealedDir);
  if (sealed.manifest.commit !== candidateCommit) throw new Error("sealed release was built from a different commit than the current checkout");
  if (sealed.manifest.releaseId !== releaseId || sealed.manifest.platform !== platform || sealed.manifest.gateAdmission?.binding !== "producer") {
    throw new Error("the selected desktop seal requires a matching platform, release and producer");
  }
  const admissionRefusal = gateAdmissionRefusal({ gateAdmission: sealed.manifest.gateAdmission, commit: candidateCommit, repoRoot, readStored: ({ commit, to, requireOutputs }) => readStored({ commit, repo: repoRoot, ...(to ? { to } : {}), ...(requireOutputs !== undefined ? { requireOutputs } : {}) }), files: sealed.manifest.files, manifest: sealed.manifest });
  if (admissionRefusal) throw new Error(`gate admission refused: ${admissionRefusal}`);
  const proof = { repoRoot, commit: candidateCommit, lockfiles: sealed.manifest.producer?.lockfiles };

  if (digestBytes(readFileSync(configPath)) !== sealed.manifest.signing?.configSha256) throw new Error("release config differs from the sealed signing policy");
  const config = await importReleaseConfig(configPath, { query: "upload=" + candidateCommit });
  verifyLockfileDigestForSeal(proof);
  const after = desktopPublicationCheckout({ cwd, configName, releaseId, platform, tier });
  if (after.commit !== candidateCommit || after.repoRoot !== repoRoot || after.configPath !== configPath) throw new Error("release source changed during publication admission");
  if (!config.app || !config.version || releaseId !== `${config.app}-${config.version}-${candidateCommit.slice(0, 8)}`) throw new Error("--release must identify the configured app, version and current commit");
  assertDesktopSeal({ ...checkout, config, manifest: sealed.manifest });
  return { ...checkout, config, publisher: desktopPublisher(config, sealed.manifest), manifestSha256: digestBytes(JSON.stringify(sealed.manifest)) };
}

const FULL_COMMIT = /^[0-9a-f]{40}$/;

// The commit the store holds for a version: the target GitHub recorded when the version's release was first created (one tag serves
// every system of the version). No release yet means nothing to compare with; any other read failure is refused.
export function readStoredReleaseTarget({ repo, version, run = spawnSync }) {
  const tag = githubTag(version);
  const result = run("gh", ["release", "view", tag, "--repo", repo, "--json", "targetCommitish"], { encoding: "utf8", windowsHide: true });
  if (result.status !== 0) {
    if (/not found/i.test(String(result.stderr ?? ""))) return null;
    throw new Error(`cannot read the stored release ${tag} of ${repo}: ${String(result.stderr || result.error?.message || "no output").trim()}`);
  }
  let target;
  try { target = JSON.parse(String(result.stdout ?? "")).targetCommitish; }
  catch { throw new Error(`cannot read the stored release ${tag} of ${repo}: its answer is not JSON`); }
  return { tag, commit: typeof target === "string" ? target : "" };
}

// Mac and Windows of one version come from one commit. A store that names no full commit cannot be compared, and says so; a different
// full commit is refused, with both named.
// A record written before the full commit was kept names only its first 8 characters; those are compared as they are.
const SHORT_COMMIT = /^[0-9a-f]{8}$/;

export function assertSameCommitAsOtherSystem({ commit, platform, version, stored }) {
  if (!stored) return { checked: false, reason: `no release of ${version} on the store yet` };
  const storedCommit = String(stored.commit ?? "");
  if (SHORT_COMMIT.test(storedCommit)) {
    if (commit.slice(0, 8) === storedCommit) return { checked: true, commit, by: "8 characters" };
    throw new Error(`${platform} of ${version} is from commit ${commit}, but the store holds ${version} from commit ${storedCommit} (8 characters): the systems of one version must come from one commit`);
  }
  if (!FULL_COMMIT.test(storedCommit)) return { checked: false, reason: `the store names no commit for ${version}` };
  if (storedCommit !== commit) {
    throw new Error(`${platform} of ${version} is from commit ${commit}, but the store holds ${version} from commit ${storedCommit}: the systems of one version must come from one commit`);
  }
  return { checked: true, commit, by: "full commit" };
}

export async function authorizeGitHubUpload({ source, repo = "", storedTarget = readStoredReleaseTarget, ...options }) {
  source ??= await desktopPublicationSource(options);
  const { repoRoot, root, configPath, config: releaseConfig, platformDir, platform } = source;
  const configuredRepo = resolveGitHubDistribution(releaseConfig, repo);
  assertSameCommitAsOtherSystem({ commit: source.commit, platform, version: releaseConfig.version, stored: storedTarget({ repo: configuredRepo, version: releaseConfig.version }) });
  const sealed = verifyPublicationRelease({ ...source, appRoot: root, app: releaseConfig.app, version: releaseConfig.version, target: releaseConfig.targets?.[platform] });
  if (digestBytes(JSON.stringify(sealed.manifest)) !== source.manifestSha256) throw new Error("sealed manifest changed during publication admission");
  return { repoRoot, platformDir, sealed, configPath, releaseConfig, repo: configuredRepo };
}
