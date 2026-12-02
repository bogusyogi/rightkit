import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { featuresInTokens, scriptTarget } from "./qa-build-features.mjs";
import { WEB_QA_MARKER, scanWebBundle } from "./qa-control-scan.mjs";
import { commandTokens } from "./release-switch-scan.mjs";

export const NATIVE_QA_FEATURE = "qa-native";

export function commandsEnableFeature(commands, { root, feature = NATIVE_QA_FEATURE } = {}) {
  let scripts = {};
  try { scripts = JSON.parse(readFileSync(path.join(root, "package.json"), "utf8")).scripts ?? {}; } catch {  }
  const visit = (command, depth, seen) => {
    const tokens = commandTokens(command);
    if (featuresInTokens(tokens).enabled.includes(feature)) return true;
    if (command && typeof command === "object") {
      for (const [key, value] of Object.entries(command.env ?? {})) if (/FEATURES$/i.test(key) && String(value).split(/[,\s]+/).includes(feature)) return true;
    }
    const script = scriptTarget(tokens);
    if (script && depth < 3 && Object.hasOwn(scripts, script) && !seen.has(script)) return visit(String(scripts[script]), depth + 1, new Set([...seen, script]));
    return false;
  };
  return commands.filter(Boolean).some((command) => visit(command, 0, new Set()));
}

export function frontendBundleDirectories(root) {
  const confPath = path.join(root, "src-tauri", "tauri.conf.json");
  if (!existsSync(confPath)) return [];
  const build = JSON.parse(readFileSync(confPath, "utf8")).build ?? {};
  const dist = build.frontendDist ?? build.distDir;
  if (typeof dist !== "string" || /^[a-z][a-z0-9+.-]*:\/\//i.test(dist)) return [];
  return [path.resolve(root, "src-tauri", dist)];
}

export function webBundleCarriesQaMarker(dirs) {
  const { findings, files } = scanWebBundle(dirs, { requireFiles: true });
  return { files, carries: findings.some((finding) => finding.marker === "web-qa-marker"), unscannable: findings.filter((finding) => finding.rule === "unscannable") };
}

export function devWebQaPairingFindings({ nativeQa, webQa, webQaDeclared }) {
  const findings = [];
  if (nativeQa && webQaDeclared && !webQa) findings.push({ rule: "web-qa-missing", reason: `web-qa-missing: the dev build enables ${NATIVE_QA_FEATURE} and the app declares releaseSwitches.webQa, but the frontend bundle does not carry ${WEB_QA_MARKER} (build the bundle with \`define: { ...rightkitQaDefine() }\`, which is true when RIGHTKIT_BUILD_MODE=dev)` });
  if (!nativeQa && webQa) findings.push({ rule: "web-qa-unpaired", reason: `web-qa-unpaired: the frontend bundle carries ${WEB_QA_MARKER} but the build does not enable ${NATIVE_QA_FEATURE}; the web and native QA halves must be built together` });
  return findings;
}

export function devWebQaPairing({ root, config, commands }) {
  const dirs = frontendBundleDirectories(root).filter((dir) => existsSync(dir));
  if (dirs.length === 0) return { checked: false, findings: [] };
  const declared = config?.releaseSwitches?.webQa;
  if (declared !== undefined && typeof declared !== "boolean") throw new Error(`releaseSwitches.webQa must be true or false, got ${JSON.stringify(declared)}`);
  const bundle = webBundleCarriesQaMarker(dirs);
  const unscannable = bundle.unscannable.map((finding) => ({ rule: "unscannable", reason: `unscannable: ${finding.file}: ${finding.reason}` }));
  const nativeQa = commandsEnableFeature(commands, { root });
  return { checked: true, nativeQa, webQa: bundle.carries, findings: [...unscannable, ...devWebQaPairingFindings({ nativeQa, webQa: bundle.carries, webQaDeclared: declared === true })] };
}
