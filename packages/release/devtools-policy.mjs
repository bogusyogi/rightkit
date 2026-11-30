import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseCargoFeaturesAndDependencies } from "./qa-build-features.mjs";

export const CONTENT_ONLY_MARKER = "RIGHTKIT-SHELL-DEVTOOLS-CONTENT-ONLY-COMPILED";
export const DEVTOOLS_POLICY_FILE = path.join(path.dirname(fileURLToPath(import.meta.url)), "devtools-policy.json");
const SHELL_CRATE = "rightkit-tauri-shell";
const SHELL_CRATES = [SHELL_CRATE, "rightkit-shell"];
const SHELL_FEATURE = "content-devtools";

export function readContentOnlyApps(file = DEVTOOLS_POLICY_FILE) {
  const parsed = JSON.parse(readFileSync(file, "utf8"));
  if (parsed.schema !== 1 || !Array.isArray(parsed.contentOnlyApps) || parsed.contentOnlyApps.some((a) => typeof a !== "string")) {
    throw new Error(`${file}: expected { schema: 1, contentOnlyApps: [string] }`);
  }
  return Object.freeze([...parsed.contentOnlyApps]);
}

export function declaredDevtools(config) {
  const value = config?.devtools;
  if (value === undefined || value === null || value === "denied") return "denied";
  if (value === "content-only") return "content-only";
  throw new Error(`right-release config: devtools must be "denied" or "content-only", got ${JSON.stringify(value)}`);
}

export function selectedContentDevtoolsCrate(manifestText) {
  const { features, dependencies } = parseCargoFeaturesAndDependencies(manifestText);
  for (const crate of SHELL_CRATES) {
    const shell = dependencies.get(crate);
    if (!shell) continue;
    if (shell.features.includes(SHELL_FEATURE)) return crate;
    for (const items of features.values()) {
      if (items.some((item) => item === `${crate}/${SHELL_FEATURE}` || item === `${crate}?/${SHELL_FEATURE}`)) return crate;
    }
  }
  return null;
}
export function manifestSelectsContentDevtools(manifestText) {
  return selectedContentDevtoolsCrate(manifestText) !== null;
}

function appManifestDeclared(buildRsText) {
  return /\bAppManifest\b/.test(buildRsText) && /\.commands\s*\(/.test(buildRsText);
}

function readIfExists(file) {
  return existsSync(file) ? readFileSync(file, "utf8") : null;
}

export function resolveDevtoolsAllowance({ config, root, contentOnlyApps = readContentOnlyApps() }) {
  const declared = declaredDevtools(config);
  const app = config?.app;
  const manifests = ["src-tauri/Cargo.toml", "Cargo.toml"].map((rel) => ({ rel, text: readIfExists(path.join(root, rel)) })).filter((m) => m.text !== null);
  const selecting = manifests.filter((m) => manifestSelectsContentDevtools(m.text));
  if (declared === "denied") {
    if (selecting.length) {
      throw new Error(`${app ?? "app"}: ${selecting.map((m) => m.rel).join(", ")} enables rightkit-tauri-shell \`${SHELL_FEATURE}\` but the right-release config does not declare devtools: "content-only"; no app ships DevTools without that declaration`);
    }
    return { mode: "denied" };
  }
  const problems = [];
  if (typeof app !== "string" || !contentOnlyApps.includes(app)) {
    problems.push(`app \`${app ?? "<unnamed>"}\` is not on the content-only DevTools allow-list (${contentOnlyApps.join(", ") || "empty"}); only ViewRight may inspect opened content, and no Right app may inspect its own UI or shell`);
  }
  if (selecting.length === 0) {
    problems.push(`the Cargo manifest does not depend on ${SHELL_CRATE} with the \`${SHELL_FEATURE}\` feature, so rightkit-tauri-shell's DevToolsPolicy::ContentOnly cannot be selected`);
  }
  const shellCrate = selecting.length ? selectedContentDevtoolsCrate(selecting[0].text) : SHELL_CRATE;
  const buildRs = readIfExists(path.join(root, "src-tauri", "build.rs")) ?? readIfExists(path.join(root, "build.rs"));
  if (buildRs === null || !appManifestDeclared(buildRs)) {
    problems.push("build.rs declares no application ACL manifest (tauri_build AppManifest with commands(..)); without one local content can call every app command");
  }
  if (problems.length) throw new Error(`devtools: "content-only" refused:\n- ${problems.join("\n- ")}`);
  return {
    mode: "content-only",
    app,
    allowListed: true,
    shellFeature: `${shellCrate}/${SHELL_FEATURE}`,
    appAclManifest: true,
    marker: CONTENT_ONLY_MARKER,
    evidence: `${app} is allow-listed for content-only DevTools (devtools-policy.json); ${selecting[0].rel} selects ${shellCrate}/${SHELL_FEATURE}; build.rs declares an application ACL manifest`,
  };
}

export function devtoolsEvidence(allowance) {
  return allowance?.mode === "content-only"
    ? { mode: "content-only", app: allowance.app, shellFeature: allowance.shellFeature, appAclManifest: true, marker: allowance.marker, evidence: allowance.evidence }
    : { mode: "denied" };
}

export function sealedManifestAllowsContentDevtools(manifest, contentOnlyApps = readContentOnlyApps()) {
  const devtools = manifest?.devtools;
  return devtools?.mode === "content-only" && typeof manifest.app === "string" && devtools.app === manifest.app && contentOnlyApps.includes(manifest.app);
}
