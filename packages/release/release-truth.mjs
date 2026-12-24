// Release facts a product checks before a release: one version everywhere, and installer and updater keys on the right
// channel. The product passes its names, key prefixes and manifest texts; nothing here reads a file. Each function
// returns the problems found, empty when the facts hold.
import { basename } from "node:path";

/**
 * One valid version in package.json, the release config, the Tauri config and every Cargo manifest.
 * `cargoManifests` maps the manifest path, used in the message, to its text.
 */
export function releaseVersionProblems({ product, app, version, releaseConfig, tauriVersion, cargoManifests }) {
  const problems = [];
  const requireFact = (condition, message) => { if (!condition) problems.push(message); };
  requireFact(/^\d+\.\d+\.\d+(?:[-+][\w.-]+)?$/.test(version), `Invalid ${product} version`);
  requireFact(releaseConfig.app === app && releaseConfig.version === version, "Release identity disagrees with package.json");
  requireFact(tauriVersion === "../package.json" || tauriVersion === version, "Tauri must use the package version");
  problems.push(...cargoVersionProblems(version, cargoManifests));
  return problems;
}

/**
 * Each Cargo manifest whose `[package]` version is not `version`, for a release with no Tauri side.
 * `cargoManifests` maps the manifest path, used in the message, to its text.
 */
export function cargoVersionProblems(version, cargoManifests) {
  return Object.entries(cargoManifests).flatMap(([manifest, text]) => {
    const [, crateVersion] = text.match(/^\[package\][^[]*?^version = "([^"]+)"/m) ?? [];
    return crateVersion && crateVersion === version ? [] : [`${manifest} must use the package version ${version}, not ${crateVersion}`];
  });
}

/**
 * One installer per platform under its installer prefix, updater files under the update prefix each with its `.sig`,
 * the Mac DMG among the release artifacts and the Windows installer among the signed files.
 * `channels` is `{ mac?, win? }`, each `{ installer, installerPrefix, updatePrefix }`.
 */
export function releaseChannelProblems({ product, targets, channels }) {
  if (!channels.mac && !channels.win) throw new Error("releaseChannelProblems needs a mac or win channel");
  const problems = [];
  const requireFact = (condition, message) => { if (!condition) problems.push(message); };
  for (const platform of ["mac", "win"]) {
    if (!channels[platform]) continue;
    const { installer, installerPrefix, updatePrefix } = channels[platform];
    const target = targets[platform];
    const downloads = target.installer?.artifacts ?? [];
    const updates = target.updater?.artifacts ?? [];
    requireFact(downloads.length === 1 && basename(downloads[0].file) === installer,
      `Expected the ${platform} installer ${installer}`);
    requireFact(downloads.every((a) => a.key?.startsWith(installerPrefix)),
      `Unexpected ${product} ${platform} installer channel`);
    requireFact(updates.length > 0 && updates.every((a) => a.key?.startsWith(updatePrefix) && a.signature === a.file + ".sig"),
      `Invalid ${product} ${platform} update channel or signature`);
  }
  if (channels.mac) requireFact(targets.mac.artifacts?.includes(channels.mac.installer), "The Mac DMG must be a release artifact");
  if (channels.win) {
    requireFact(targets.win.sign?.files?.some((file) => basename(file) === channels.win.installer),
      `Windows signing must include the ${product} installer`);
  }
  return problems;
}
