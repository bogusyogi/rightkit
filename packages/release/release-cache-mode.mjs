import { isManagedHost } from "./managed-host-secrets.mjs";

export function resolveReleaseCacheMode({ requested, platform, env = process.env } = {}) {
  const fallback = env.GITHUB_ACTIONS === "true"
    ? "legacy"
    : platform === "mac" || platform === "win" ? "shared" : "legacy";
  const mode = requested ?? fallback;
  if (mode !== "legacy" && mode !== "shared") throw new Error("RIGHT_RELEASE_CACHE_MODE must be legacy or shared");
  return mode;
}

export function ensureLegacyTargetLink({ targetLink, cacheTarget, platform = process.platform, env = process.env, fs, now = () => Date.now() }) {
  const linkType = platform === "win32" ? "junction" : "dir";
  if (!fs.existsSync(targetLink)) { fs.symlinkSync(cacheTarget, targetLink, linkType); return { action: "linked" }; }
  if (fs.realpathSync(targetLink) === fs.realpathSync(cacheTarget)) return { action: "current" };
  if (env.GITHUB_ACTIONS !== "true" || isManagedHost(env)) {
    return { action: "refused", reason: `primary checkout target exists and is not the release cache link: ${targetLink}` };
  }
  const aside = `${targetLink}.pre-right-release-${now()}`;
  fs.renameSync(targetLink, aside);
  fs.symlinkSync(cacheTarget, targetLink, linkType);
  return { action: "moved-aside", aside };
}
