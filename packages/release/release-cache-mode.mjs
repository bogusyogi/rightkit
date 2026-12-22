import path from "node:path";
import { isManagedHost } from "./managed-host-secrets.mjs";
import { underGateStep } from "./gate-step-env.mjs";

export function resolveReleaseCacheMode({ requested, platform, env = process.env } = {}) {
  const fallback = env.GITHUB_ACTIONS === "true"
    ? "legacy"
    : platform === "mac" || platform === "win" ? "shared" : "legacy";
  const mode = requested ?? fallback;
  if (mode !== "legacy" && mode !== "shared") throw new Error("RIGHT_RELEASE_CACHE_MODE must be legacy or shared");
  // A step the RustRight gate runs never builds in shared mode, whatever the machine's default or the caller's request.
  // Shared mode is the shared cache's bookkeeping: its root (a Mac must be told one, and the gate passes no such name),
  // the suite build slot it waits up to 900 s for, the entry's lease, the prune of old entries, the 25 GiB floor on the
  // cache volume, the entry's success mark. A gate step compiles into the gate's target behind the gate's stand-in with
  // the gate's Cargo home (gate-step-env.mjs), so nothing it builds goes into a shared-cache entry and none of that
  // bookkeeping has anything to guard. Legacy mode has none of it: what stays is the free-space floor on the
  // checkout's volume and the link from the checkout's `target` to the build's target folder, here the gate's.
  return underGateStep(env) ? "legacy" : mode;
}

/** Removes a link on the way to `file` that points at nothing: a target folder's old link, which made every write below it fail with ENOENT. */
export function removeDanglingLinks(file, { fs, below = path.dirname(path.resolve(file)) }) {
  if (!fs.lstatSync || !fs.unlinkSync) return [];
  const removed = [];
  for (let at = path.resolve(file); at !== path.dirname(at) && at.startsWith(below); at = path.dirname(at)) {
    let link = false;
    try { link = fs.lstatSync(at).isSymbolicLink(); } catch { continue; }
    if (link && !fs.existsSync(at)) { fs.unlinkSync(at); removed.push(at); }
  }
  return removed;
}

export function ensureLegacyTargetLink({ targetLink, cacheTarget, platform = process.platform, env = process.env, fs, now = () => Date.now() }) {
  const linkType = platform === "win32" ? "junction" : "dir";
  removeDanglingLinks(targetLink, { fs });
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
