// What a signed desktop release and its QA separation must look like, for an app that declares `releasePolicy` in
// its release config. Preflight fails the release on any problem here. The app supplies its own names:
//   releasePolicy.signing  { teamId, notaryProfile, macEntitlements, windowsExe, provisioningProfiles? }
//   releasePolicy.qa       { installKind: "<kind>" | { mac, win }, distMarkers? }
// A string installKind is for a payload with no desktop shell: every development target installs that way. An object
// names the desktop systems that ship one build, which therefore enables no cargo feature.
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { windowsTargetTriple } from "./cross-targets.mjs";
import { shippedTemplate } from "./nsis-upgrade-contract.mjs";

const QA_FORBIDDEN = [/test-mode/, /qa-native/, /qa-control/, /rightkit-qa\/control/, /--features[^"'\]]*\bcontrol\b/];
const DEV_BUILD_FORBIDDEN = /--debug|--profile|"debug"|test-mode|qa-control|--no-default-features/;
const WINDOWS_CONTRACT = "windows-raw-exe-authenticode-before-nsis-v1";
const MAC_CONTRACT = "macos-developer-id-notarized-portable-v1";
const MAC_TRIPLE = "aarch64-apple-darwin";

const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const list = (value) => (Array.isArray(value) ? value : []);

function unknownKeys(value, allowed, label) {
  if (!isObject(value)) return [`${label} must be an object`];
  return Object.keys(value).filter((key) => !allowed.includes(key)).map((key) => `${label}.${key} is not a known setting`);
}

function devFeatureValues(build) {
  const values = [];
  for (const step of build) {
    const args = Array.isArray(step) ? step : list(step?.args);
    args.forEach((arg, i) => {
      if (arg === "--features") values.push(args[i + 1]);
      else if (typeof arg === "string" && arg.startsWith("--features=")) values.push(arg.slice("--features=".length));
    });
  }
  return values;
}

function qaProblems(config, policy) {
  const failures = unknownKeys(policy, ["installKind", "distMarkers"], "releasePolicy.qa");
  if (failures.length) return failures;
  const desktop = isObject(policy.installKind);
  if (!desktop && (typeof policy.installKind !== "string" || !policy.installKind)) return ["releasePolicy.qa.installKind is missing"];
  if (desktop) {
    const systems = Object.entries(policy.installKind);
    if (!systems.length) return ["releasePolicy.qa.installKind names no system, so no desktop build would be checked"];
    const wrong = unknownKeys(policy.installKind, ["mac", "win", "linux"], "releasePolicy.qa.installKind");
    if (wrong.length) return wrong;
    if (systems.some(([, kind]) => typeof kind !== "string" || !kind)) return ["releasePolicy.qa.installKind has a system without a kind"];
  }
  // Only a payload with no web build has nothing for dist-scan to read.
  if ((desktop || config.web !== undefined) && !list(policy.distMarkers).length) failures.push("releasePolicy.qa.distMarkers is missing");
  const { development, releasePolicy: _policy, ...shipping } = config;
  const shippingText = JSON.stringify(shipping);
  for (const re of QA_FORBIDDEN) if (re.test(shippingText)) failures.push(`the shipping release config matches ${re}`);

  const targets = Object.entries(development?.targets ?? {});
  if (!targets.length) failures.push("development.targets is missing, so no development build is checked");
  // Both ways round: a system that names a kind has a development build to hold to it.
  if (desktop && targets.length) {
    for (const system of Object.keys(policy.installKind)) {
      if (!Object.hasOwn(development.targets, system)) failures.push(`releasePolicy.qa.installKind.${system} has no development.targets.${system}, so nothing checks it`);
    }
  }
  for (const [system, target] of targets) {
    const fail = (reason) => failures.push(`development.targets.${system}: ${reason}`);
    const build = list(target?.build);
    if (!build.length) fail("there is no build step to check");
    if (DEV_BUILD_FORBIDDEN.test(JSON.stringify(build))) fail("a build step uses a debug, profile, test-mode, qa-control or no-default-features argument");
    const expected = desktop ? policy.installKind[system] : policy.installKind;
    if (expected === undefined) continue;
    if (desktop) {
      const features = devFeatureValues(build);
      if (features.length) fail(`the build must enable no cargo feature: one build ships, and QA drives it through rightkit-control (found ${features.join(", ")})`);
      for (const re of QA_FORBIDDEN) if (re.test(JSON.stringify(build))) fail(`a build step matches ${re}`);
    }
    if (target?.install?.kind !== expected) fail(`install.kind must be ${expected}`);
  }

  const markers = list(policy.distMarkers);
  if (markers.length) {
    const scans = list(config.web?.build).map((step) => list(step?.args)).filter((args) => args.includes("dist-scan"));
    if (!scans.length) failures.push("web.build no longer runs right-release dist-scan");
    for (const marker of markers) {
      if (!scans.some((args) => args.some((arg, i) => arg === "--forbid" && args[i + 1] === marker))) {
        failures.push(`the release dist-scan no longer forbids ${marker}`);
      }
    }
  }
  return failures;
}

function signingProblems({ config, policy, appRoot, env, platform, arch }) {
  const failures = unknownKeys(policy, ["teamId", "notaryProfile", "macEntitlements", "windowsExe", "provisioningProfiles"], "releasePolicy.signing");
  const warnings = [];
  if (failures.length) return { failures, warnings };
  for (const key of ["teamId", "notaryProfile", "macEntitlements", "windowsExe"]) {
    if (typeof policy[key] !== "string" || !policy[key]) failures.push(`releasePolicy.signing.${key} is missing`);
  }
  if (failures.length) return { failures, warnings };
  const need = (condition, message) => { if (!condition) failures.push(message); };

  const tauriPath = path.resolve(appRoot, config.legal?.tauriConfig ?? "src-tauri/tauri.conf.json");
  let tauri;
  try {
    tauri = JSON.parse(readFileSync(tauriPath, "utf8"));
  } catch (error) {
    return { failures: [`${path.relative(appRoot, tauriPath)} is not readable JSON: ${error.message}`], warnings };
  }
  const { productName, version } = tauri;
  need(productName, "tauri.conf.json has no productName");
  need(version, "tauri.conf.json has no version");

  const updater = tauri.plugins?.updater;
  need(updater?.pubkey, "Tauri updater pubkey is missing from tauri.conf.json");
  need(updater?.endpoints === undefined, "Tauri updater endpoints must be absent from tauri.conf.json (the native update host takes the feed from the Right Suite API contract)");
  need(existsSync(path.join(appRoot, policy.macEntitlements)), `macOS ${policy.macEntitlements} is missing`);

  const windowsPath = path.join(path.dirname(tauriPath), "tauri.windows.conf.json");
  let windowsNsis;
  try {
    windowsNsis = existsSync(windowsPath) ? JSON.parse(readFileSync(windowsPath, "utf8")).bundle?.windows?.nsis : undefined;
  } catch (error) {
    failures.push(`${path.relative(appRoot, windowsPath)} is not readable JSON: ${error.message}`);
  }
  const nsis = { ...tauri.bundle?.windows?.nsis, ...windowsNsis };
  need(nsis.template, "tauri.conf.json declares no bundle.windows.nsis.template");
  for (const name of [nsis.template, nsis.installerHooks]) {
    if (!name) continue;
    const declared = path.resolve(path.dirname(tauriPath), name);
    // Preflight runs before the app's packages are installed, so a template this package ships is read from the tool.
    const file = existsSync(declared) ? declared : shippedTemplate(declared);
    if (!file) failures.push(`the NSIS template or hooks file is missing: ${name}`);
    else need(!readFileSync(file, "utf8").includes("inert source compatibility"), "NSIS installer must not carry the dead upstream Tauri install/uninstall sections");
  }

  const system = platform === "win32" ? "win" : platform === "darwin" ? "mac" : null;
  for (const sidecar of list(config.sidecars)) {
    if (sidecar?.dest && list(sidecar.platforms).includes(system) && !existsSync(path.join(appRoot, sidecar.dest))) {
      warnings.push(`${sidecar.dest} is not staged yet; stage it with 'right-release stage-sidecar' before release verification`);
    }
  }

  const windowsRelease = `src-tauri/target/${windowsTargetTriple(arch)}/release`;
  const rawExe = `${windowsRelease}/${policy.windowsExe}`;
  const installer = `${windowsRelease}/bundle/nsis/${productName}_${version}_x64-setup.exe`;
  const win = config.targets?.win ?? {};
  const winUpdater = list(win.updater?.artifacts);
  need(win.signed === true, "right-release Windows target must declare signed: true");
  need(win.signingContract === WINDOWS_CONTRACT, `right-release Windows target must use ${WINDOWS_CONTRACT}`);
  need(win.winPackage?.installer === "nsis" && win.winPackage.updater === true && win.prePackage === undefined && win.package === undefined,
    "right-release Windows target must package through winPackage (nsis, updater) with no prePackage/package hook");
  need(win.sign?.prePackageFiles?.length === 1 && win.sign.prePackageFiles[0] === rawExe,
    `right-release Windows target must sign the target-specific raw EXE before NSIS: ${policy.windowsExe}`);
  need(win.sign?.files?.length === 1 && win.sign.files[0] === installer, `right-release Windows target must sign ${path.posix.basename(installer)}`);
  need(winUpdater.length === 1 && winUpdater[0]?.file === installer && winUpdater[0]?.signature === `${installer}.sig`,
    "right-release Windows updater artifact must be the Authenticode-signed NSIS installer");

  const bundle = tauri.bundle?.macOS ?? {};
  need(String(bundle.signingIdentity ?? "").startsWith("Developer ID Application:"), "macOS signingIdentity must be a Developer ID Application identity");
  need(bundle.providerShortName === policy.teamId, `macOS providerShortName must be the Developer ID team ${policy.teamId}`);
  // Development signing reads the entitlements from the Tauri config, release signing from the entry checked below.
  need(bundle.entitlements && path.resolve(path.dirname(tauriPath), bundle.entitlements) === path.resolve(appRoot, policy.macEntitlements),
    `tauri.conf.json bundle.macOS.entitlements must name ${policy.macEntitlements}: development signing reads it`);
  const mac = config.targets?.mac ?? {};
  const macApp = `src-tauri/target/${MAC_TRIPLE}/release/bundle/macos/${productName}.app`;
  const dmg = `${productName}_${version}_aarch64.dmg`;
  const macUpdater = list(mac.updater?.artifacts)[0];
  const signed = list(mac.sign?.prePackageFiles);
  need(mac.signed === true, "right-release macOS target must declare signed: true");
  need(mac.signingContract === MAC_CONTRACT, `right-release macOS target must use ${MAC_CONTRACT}`);
  need(mac.macPackage?.triple === MAC_TRIPLE && mac.macPackage?.universal === false,
    `right-release macOS target must package the ${MAC_TRIPLE} triple with universal: false`);
  need(mac.prePackage === undefined && mac.package === undefined, "right-release macOS target must have no prePackage/package hook scripts");
  need(mac.notarize?.app === macApp && mac.notarize?.file === dmg && mac.notarize?.profile === policy.notaryProfile,
    `right-release macOS target must notarize ${productName}.app and ${dmg} with profile ${policy.notaryProfile}`);
  need(mac.sign?.entitlements === undefined && signed.length === 1 && signed[0]?.file === macApp && signed[0]?.entitlements === policy.macEntitlements,
    `right-release macOS target must name ${policy.macEntitlements} once, for ${productName}.app in sign.prePackageFiles`);
  need(macUpdater?.file === `${productName}.app.tar.gz` && macUpdater?.signature === `${productName}.app.tar.gz.sig` && macUpdater?.platform === "darwin-aarch64",
    `right-release macOS updater artifact must be ${productName}.app.tar.gz with its .sig for darwin-aarch64`);
  const installers = list(mac.installer?.artifacts);
  need(installers.length, "right-release macOS target declares no installer artifact");
  need(installers.every((artifact) => String(artifact.versionedKey ?? "").includes("/versions/")),
    "right-release macOS installer artifacts must each carry a versionedKey containing /versions/");

  for (const profile of list(policy.provisioningProfiles)) {
    if (!existsSync(path.join(appRoot, profile))) {
      (env.RIGHT_RELEASE_SIGNING_STRICT ? failures : warnings).push(`${profile} is missing: the helper it provisions cannot launch without it`);
    }
  }
  return { failures, warnings };
}

export function releasePolicyProblems({ config, appRoot, env = process.env, platform = process.platform, arch = process.arch }) {
  const policy = config.releasePolicy;
  const shape = unknownKeys(policy, ["signing", "qa"], "releasePolicy");
  if (shape.length) return { failures: shape, warnings: [] };
  if (!policy.signing && !policy.qa) return { failures: ["releasePolicy names neither signing nor qa"], warnings: [] };
  const signing = policy.signing
    ? signingProblems({ config, policy: policy.signing, appRoot, env, platform, arch })
    : { failures: [], warnings: [] };
  const qa = policy.qa ? qaProblems(config, policy.qa) : [];
  return { failures: [...signing.failures, ...qa], warnings: signing.warnings };
}
