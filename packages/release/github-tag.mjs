import { PublicationError } from "./publication-artifacts.mjs";

// The updater version and its GitHub tag. A leaf module: the GitHub upload gate and the updater both read it,
// so neither imports the other (github-release.mjs reaches the gate, and the updater imports github-release.mjs).
const SEMVER_RE = /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[0-9A-Za-z.-]+)?$/;

export function assertUpdaterVersion(version) {
  if (!SEMVER_RE.test(version ?? "")) throw new PublicationError("PUBLICATION_VERSION_INVALID", `updater version must be SemVer, got: ${version}`);
  return version;
}

export const githubTag = (version) => `v${assertUpdaterVersion(version)}`;
