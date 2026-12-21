import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";

// One version can be sealed for multiple platforms, but only from one commit.
// Doctor, packaging preflight and the last check under the release lock agree.
export function assertVersionCommit({ root, app, version, commit }) {
  const sealedRoot = path.join(root, ".right-release", "sealed");
  if (existsSync(sealedRoot)) {
    for (const releaseEntry of readdirSync(sealedRoot, { withFileTypes: true })) {
      if (!releaseEntry.isDirectory()) continue;
      const releaseRoot = path.join(sealedRoot, releaseEntry.name);
      for (const platformEntry of readdirSync(releaseRoot, { withFileTypes: true })) {
        if (!platformEntry.isDirectory()) continue;
        const manifestPath = path.join(releaseRoot, platformEntry.name, "release-manifest.json");
        if (!existsSync(manifestPath)) continue;
        const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
        if (manifest.app === app && manifest.version === version && manifest.commit !== commit) {
          throw new Error(
            `${app} version ${version} is already sealed from commit ${manifest.commit} (${manifest.releaseId}); bump the version before rebuilding`,
          );
        }
      }
    }
  }
}
