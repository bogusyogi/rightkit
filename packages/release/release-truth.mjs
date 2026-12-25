// Release facts a product checks before a release: one version everywhere, and installer and updater keys on the right
// channel. The product passes its names, key prefixes and manifest texts. Each `...Problems` function reads no file and
// returns the problems found, empty when the facts hold. The two helpers at the end are for a module release config,
// which gets no `{{...}}` templates.
import { readFileSync } from "node:fs";
import os from "node:os";
import path, { basename } from "node:path";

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

/**
 * The facts a product fixes for good: its bundle name and identifier, its update provider, its own check among the
 * build inputs, and every name its binary scan must forbid. `forbidden` is written out by the product, so a name
 * dropped from the release config fails.
 */
export function releaseIdentityProblems({ product, tauriConfig, releaseConfig, productName, identifier, provider, checkScript, forbidden }) {
  const problems = [];
  const requireFact = (condition, message) => { if (!condition) problems.push(message); };
  requireFact(tauriConfig.productName === productName && tauriConfig.identifier === identifier, `${product} bundle identity changed`);
  requireFact(releaseConfig.distribution?.provider === provider, `${product} needs the ${provider} update provider`);
  requireFact(releaseConfig.buildInputs?.include?.includes(checkScript), "The product check is missing from build inputs");
  const blocked = new Set(releaseConfig.releaseSwitches?.forbid?.map((entry) => entry.name ?? entry));
  for (const name of forbidden) requireFact(blocked.has(name), `The ${product} binary scan must forbid ${name}`);
  return problems;
}

/**
 * For a module release config: throws unless its `version` is the one in the app's package.json and Tauri config.
 */
export function requireAppReleaseVersion({ appRoot, product, app, version, tauriConfig = "src-tauri/tauri.conf.json" }) {
  const readJson = (file) => JSON.parse(readFileSync(path.join(appRoot, file), "utf8"));
  const problems = releaseVersionProblems({
    product,
    app,
    version: readJson("package.json").version,
    releaseConfig: { app, version },
    tauriVersion: readJson(tauriConfig).version,
    cargoManifests: {},
  });
  if (problems.length) throw new Error(`right-release.config.mjs version ${version}: ${problems.join("; ")}`);
}

/** A path under %LOCALAPPDATA%, resolved as a JSON config's {{localAppData}} is. */
export function localAppDataPath(...segments) {
  return path.join(process.env.LOCALAPPDATA || path.join(os.homedir(), "AppData", "Local"), ...segments);
}
