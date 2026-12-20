import { realpathSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { assertPrimaryReleaseCheckout } from "./release-invocation.mjs";
import { assertCleanSource } from "./source-gate.mjs";
import { platformDirOf } from "./platform-dir.mjs";

// A provider is selected by committed config and bound again by the seal.
// No caller infers GitHub from a missing or unknown provider.
export function desktopPublisher(config, manifest) {
  const provider = config?.distribution?.provider;
  if (provider !== "r2-rightapps" && provider !== "github-releases") {
    throw new Error("release config distribution.provider must be r2-rightapps or github-releases");
  }
  if (manifest && manifest.distribution?.provider !== provider) throw new Error("sealed distribution provider does not match the release config");
  return provider === "r2-rightapps" ? "publish-update" : "upload";
}

export function assertDesktopSeal({ config, manifest, releaseId, commit, platform }) {
  desktopPublisher(config, manifest);
  if (!manifest || manifest.releaseId !== releaseId || manifest.platform !== platform
    || manifest.app !== config.app || manifest.version !== config.version || manifest.commit !== commit) {
    throw new Error("sealed desktop release does not match the selected app, version, platform and commit");
  }
  if (manifest.gateAdmission?.binding !== "producer") throw new Error("desktop publication requires a producer-bound seal");
}

// Always check the checkout containing --config, before executing its code.
// The publisher still verifies the bytes, signing receipts, gate and installed QA.
export function desktopPublicationCheckout({ configName, releaseId, platform, tier, cwd = process.cwd() }) {
  if (!["patch", "update"].includes(tier)) throw new Error("--tier patch|update is required");
  if (!/^[A-Za-z0-9][A-Za-z0-9._+-]{0,150}-[a-f0-9]{8}$/.test(releaseId ?? "")) throw new Error("--release <sealed-id> is required");
  if (!["mac", "win"].includes(platform)) throw new Error("--platform must be win or mac");
  if (process.platform !== (platform === "mac" ? "darwin" : "win32")) throw new Error(`desktop publication requires the native ${platform} host to verify platform trust`);
  const configPath = realpathSync.native(path.resolve(cwd, configName));
  const root = path.dirname(configPath);
  const git = (...args) => {
    const result = spawnSync("git", args, { cwd: root, encoding: "utf8", windowsHide: true });
    if (result.status !== 0) throw new Error("cannot resolve the desktop release source or tracked config");
    return result.stdout;
  };
  const repoRoot = git("rev-parse", "--show-toplevel").trim();
  assertPrimaryReleaseCheckout(repoRoot);
  const commit = git("rev-parse", "HEAD").trim();
  git("ls-files", "--error-unmatch", "--", path.basename(configPath));
  assertCleanSource({ status: git("status", "--porcelain=v1", "-z", "--untracked-files=all"), commandId: "right-release upload" });
  if (!releaseId.endsWith("-" + commit.slice(0, 8))) throw new Error("--release must identify the current commit");
  const platformDir = platformDirOf(platform);
  return { configPath, root, repoRoot, commit, releaseId, platform, platformDir, sealedDir: path.join(repoRoot, ".right-release", "sealed", releaseId, platformDir) };
}
