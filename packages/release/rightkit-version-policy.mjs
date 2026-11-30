import { compareVersions } from "./rightkit-sync.mjs";

const EXACT_SEMVER = /^\d+\.\d+\.\d+$/;

export function rightKitVersionAllowed(allowed, specifier) {
  if (allowed.has(specifier)) return true;
  if (typeof specifier !== "string" || !EXACT_SEMVER.test(specifier)) return false;
  const known = [...allowed].filter((v) => typeof v === "string" && EXACT_SEMVER.test(v)).sort(compareVersions);
  if (!known.length) return false;
  return compareVersions(specifier, known[0]) >= 0 && compareVersions(specifier, known.at(-1)) <= 0;
}
