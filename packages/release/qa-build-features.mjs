import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { expandRecipeBuildCommands } from "./recipe-build.mjs";

const featureRegistry = JSON.parse(readFileSync(new URL("./release-switch-registry.json", import.meta.url), "utf8"));
const DEVTOOLS_FEATURES = Object.freeze(featureRegistry.conditionalForbiddenFeatures["content-only"]);
export const FORBIDDEN_FEATURES = Object.freeze([...featureRegistry.forbiddenFeatures.filter((name) => !name.includes("/")), ...DEVTOOLS_FEATURES]);
export const QUALIFIED_FORBIDDEN_FEATURES = Object.freeze(featureRegistry.forbiddenFeatures.filter((name) => name.includes("/")));
const FORBIDDEN_DEPENDENCY = "tauri-plugin-wdio-webdriver";
export const DEV_TIER_FEATURES = Object.freeze([]);
const MANAGERS = new Set(["pnpm", "npm", "yarn", "bun", "npx"]);

function featureName(item) {
  const bare = String(item).trim().replace(/^dep:/, "");
  return bare.includes("/") ? bare.slice(bare.lastIndexOf("/") + 1) : bare;
}
export function isForbiddenFeature(item, { allowDevtools = false, tier = "release" } = {}) {
  const text = String(item).trim();
  const name = featureName(text);
  if (allowDevtools && DEVTOOLS_FEATURES.includes(name)) return false;
  if (tier === "dev" && DEV_TIER_FEATURES.includes(name)) return false;
  if (QUALIFIED_FORBIDDEN_FEATURES.includes(text.replace(/\s+/g, "").replace("?/", "/"))) return true;
  return text === `dep:${FORBIDDEN_DEPENDENCY}` || FORBIDDEN_FEATURES.includes(name);
}

export function tokenize(text) {
  return (String(text).match(/"[^"]*"|'[^']*'|[^\s"']+/g) ?? []).map((t) => t.replace(/^["']|["']$/g, ""));
}

export function featuresInTokens(tokens) {
  const enabled = []; let allFeatures = false;
  const take = (value) => { for (const part of String(value).split(/[,\s]+/)) if (part) enabled.push(part); };
  for (let i = 0; i < tokens.length; i += 1) {
    const t = tokens[i];
    if (t === "--all-features") allFeatures = true;
    else if (t === "--features" || t === "-F" || t === "-f" || t === "--feature") { if (i + 1 < tokens.length) take(tokens[i + 1]); }
    else if (t.startsWith("--features=")) take(t.slice("--features=".length));
    else if (/^-F.+/.test(t)) take(t.slice(2));
  }
  return { enabled, allFeatures };
}

export function scriptTarget(tokens) {
  const first = tokens.findIndex((t) => MANAGERS.has(path.basename(t).replace(/\.(cmd|exe)$/i, "")));
  if (first < 0) return null;
  let i = first + 1;
  while (i < tokens.length && tokens[i].startsWith("-")) i += 1;
  if (["run", "run-script"].includes(tokens[i])) { i += 1; while (i < tokens.length && tokens[i].startsWith("-")) i += 1; }
  return tokens[i] ?? null;
}

export function commandFeatureIssues(command, { label = "command", scripts = {}, depth = 0, seen = new Set(), allowDevtools = false, tier = "release" } = {}) {
  const parts = typeof command === "string" ? [command] : [command?.cmd, ...(command?.args ?? [])].filter((v) => v !== undefined).map(String);
  const views = [parts, parts.flatMap((p) => tokenize(p))];
  const issues = new Set();
  for (const tokens of views) {
    const { enabled, allFeatures } = featuresInTokens(tokens);
    if (allFeatures) issues.add(`${label}: --all-features enables every feature including ${FORBIDDEN_FEATURES.join(", ")}`);
    for (const feature of enabled) if (isForbiddenFeature(feature, { allowDevtools, tier })) issues.add(`${label}: enables feature \`${feature}\``);
  }
  if (command && typeof command === "object") {
    for (const [key, value] of Object.entries(command.env ?? {})) {
      if (/FEATURES$/i.test(key)) for (const feature of String(value).split(/[,\s]+/)) if (feature && isForbiddenFeature(feature, { allowDevtools, tier })) issues.add(`${label}: env ${key} enables feature \`${feature}\``);
    }
  }
  const script = views.map(scriptTarget).find(Boolean);
  if (script && depth < 3 && Object.hasOwn(scripts, script) && !seen.has(script)) {
    for (const issue of commandFeatureIssues(String(scripts[script]), { label: `${label} -> package script \`${script}\``, scripts, depth: depth + 1, seen: new Set([...seen, script]), allowDevtools, tier })) issues.add(issue);
  }
  return [...issues];
}

function stripComments(text) {
  let out = ""; let quote = null;
  for (let i = 0; i < text.length; i += 1) {
    const c = text[i];
    if (quote) { out += c; if (c === quote && text[i - 1] !== "\\") quote = null; continue; }
    if (c === '"' || c === "'") { quote = c; out += c; continue; }
    if (c === "#") { while (i < text.length && text[i] !== "\n") i += 1; out += "\n"; continue; }
    out += c;
  }
  return out;
}

function sectionsOf(text) {
  const sections = []; let current = { name: "", body: "" };
  for (const line of text.split(/\r?\n/)) {
    const header = line.match(/^\s*\[\s*([^\[\]]+?)\s*\]\s*$/);
    if (header) { sections.push(current); current = { name: header[1].replace(/\s+/g, ""), body: "" }; }
    else current.body += `${line}\n`;
  }
  sections.push(current);
  return sections;
}

function balanced(text, from, open, close) {
  let depth = 0; let quote = null;
  for (let i = from; i < text.length; i += 1) {
    const c = text[i];
    if (quote) { if (c === quote && text[i - 1] !== "\\") quote = null; continue; }
    if (c === '"' || c === "'") quote = c;
    else if (c === open) depth += 1;
    else if (c === close) { depth -= 1; if (depth === 0) return text.slice(from, i + 1); }
  }
  return text.slice(from);
}

const strings = (text) => [...String(text).matchAll(/"([^"]*)"|'([^']*)'/g)].map((m) => m[1] ?? m[2]);
const unquote = (key) => key.replace(/^["']|["']$/g, "");

export function parseCargoFeaturesAndDependencies(manifestText) {
  const sections = sectionsOf(stripComments(manifestText));
  const features = new Map(); const dependencies = new Map();
  for (const { name, body } of sections) {
    if (name === "features") {
      for (const m of body.matchAll(/^\s*([A-Za-z0-9_\-"']+)\s*=\s*\[/gm)) {
        features.set(unquote(m[1]), strings(balanced(body, m.index + m[0].length - 1, "[", "]")));
      }
    } else if (/^(?:target\.[^\n]+\.)?dependencies$/.test(name)) {
      for (const m of body.matchAll(/^\s*([A-Za-z0-9_\-"']+)\s*=\s*(\{)?/gm)) {
        const depName = unquote(m[1]);
        const spec = m[2] ? balanced(body, m.index + m[0].length - 1, "{", "}") : "";
        dependencies.set(depName, dependencyInfo(spec));
      }
    } else {
      const table = name.match(/^(?:target\.[^\n]+\.)?dependencies\.([A-Za-z0-9_\-]+)$/);
      if (table) dependencies.set(table[1], dependencyInfo(body));
    }
  }
  return { features, dependencies };
}
function dependencyInfo(spec) {
  const list = spec.match(/features\s*=\s*(\[)/);
  return {
    package: spec.match(/package\s*=\s*["']([^"']+)["']/)?.[1],
    optional: /optional\s*=\s*true/.test(spec),
    features: list ? strings(balanced(spec, list.index + list[0].length - 1, "[", "]")) : [],
  };
}

export function cargoManifestIssues(manifestText, label = "Cargo.toml", { allowDevtools = false, tier = "release" } = {}) {
  const { features, dependencies } = parseCargoFeaturesAndDependencies(manifestText);
  const issues = [];
  const canonicalFeature = (item) => {
    const match = /^([^/]+?)(\?)?\/(.+)$/.exec(item);
    return match ? `${dependencies.get(match[1])?.package ?? match[1]}/${match[3]}` : item;
  };
  for (const [alias, dep] of dependencies) {
    if (dep.package && dep.package !== alias && !dep.optional) for (const feature of dep.features) {
      if (isForbiddenFeature(`${dep.package ?? alias}/${feature}`, { allowDevtools, tier })) issues.push(`${label}: dependency \`${alias}\` enables forbidden feature \`${dep.package ?? alias}/${feature}\``);
    }
  }
  const tauri = dependencies.get("tauri");
  if (!allowDevtools && tauri?.features.includes("devtools")) issues.push(`${label}: dependency \`tauri\` lists feature \`devtools\` unconditionally (inspector ships in release builds)`);
  for (const name of ["rightkit-qa-driver", "rightkit-control"]) {
    const control = dependencies.get(name);
    if (control && !control.optional && control.features.includes("qa-control")) issues.push(`${label}: dependency \`${name}\` lists \`qa-control\` unconditionally`);
  }
  const qa = dependencies.get("rightkit-qa");
  if (qa && !qa.optional && qa.features.includes("control")) issues.push(`${label}: dependency \`rightkit-qa\` lists \`control\` unconditionally`);
  for (const name of ["rightkit-tauri-shell", "rightkit-shell"]) {
    const shell = dependencies.get(name);
    if (shell && !shell.optional && shell.features.includes("dev-inspect")) issues.push(`${label}: dependency \`${name}\` lists \`dev-inspect\` unconditionally (developer inspection ships in release builds)`);
  }
  const isTestModeName = (name) => name === "test-mode" || name.endsWith("-test-mode");
  for (const name of features.keys()) {
    if (isTestModeName(name)) issues.push(`${label}: declares feature \`${name}\` (no test-mode feature may exist: tests inject a temp data root, journeys run on the real data under the rightkit-qa [snapshot] and restore)`);
  }
  for (const [alias, dep] of dependencies) {
    for (const feature of dep.features) {
      if (isTestModeName(feature)) issues.push(`${label}: dependency \`${alias}\` enables feature \`${feature}\` (no test-mode feature may exist: tests inject a temp data root, journeys run on the real data under the rightkit-qa [snapshot] and restore)`);
    }
  }
  const wdio = dependencies.get(FORBIDDEN_DEPENDENCY);
  if (wdio && !wdio.optional) issues.push(`${label}: dependency \`${FORBIDDEN_DEPENDENCY}\` is not optional`);
  const reached = new Set(); const stack = [...(features.get("default") ?? [])];
  while (stack.length) {
    const item = stack.pop();
    if (reached.has(item)) continue;
    reached.add(item);
    if (isForbiddenFeature(canonicalFeature(item), { allowDevtools, tier })) issues.push(`${label}: default feature set reaches \`${item}\``);
    if (features.has(item)) stack.push(...features.get(item));
  }
  return issues;
}

export function resolveCargoManifestPath({ root, cargoManifest, manifest } = {}) {
  const declared = [cargoManifest, manifest].filter(Boolean);
  const candidates = [...declared, path.join("src-tauri", "Cargo.toml"), "Cargo.toml"];
  return { rel: candidates.find((c) => existsSync(path.join(root, c))), declared, candidates };
}

export function buildFeatureIssues({ root, commands, devtools, cargoManifest, manifest, tier = "release" }) {
  const allowDevtools = devtools?.mode === "content-only";
  let scripts = {};
  try { scripts = JSON.parse(readFileSync(path.join(root, "package.json"), "utf8")).scripts ?? {}; } catch {  }
  const issues = [];
  for (const { label, command } of commands) {
    if (!command) continue;
    const expanded = expandRecipeBuildCommands(command, { root });
    expanded.forEach((part, index) => issues.push(...commandFeatureIssues(part, { label: index === 0 ? label : `${label} -> recipe-build step ${index}`, scripts, allowDevtools, tier })));
  }
  const { rel } = resolveCargoManifestPath({ root, cargoManifest, manifest });
  if (rel) issues.push(...cargoManifestIssues(readFileSync(path.join(root, rel), "utf8"), rel, { allowDevtools, tier }));
  return issues;
}

export function assertNoForbiddenBuildFeatures({ root, commands, tier = "release", devtools, cargoManifest, manifest }) {
  const issues = buildFeatureIssues({ root, commands, devtools, cargoManifest, manifest, tier: tier === "dev" ? "dev" : "release" });
  if (issues.length === 0) return;
  if (tier === "dev") {
    throw new Error(`dev build refused: it enables a feature other than ${DEV_TIER_FEATURES.join(", ")} (the dev copy is the release build plus exactly that feature, GATE-CONTRACT GC-A07):\n- ${issues.join("\n- ")}\n`);
  }
  throw new Error(
    `${tier} build refused: it enables a test-automation or debugging feature (${FORBIDDEN_FEATURES.join(", ")}); none may ship:\n- ${issues.join("\n- ")}\n`
    + "Remove the feature from the release build command, the app's default features and its tauri dependency; dev builds (`right-release dev`) may keep it. "
    + "No app may ship devtools unless it is on the allow-list in devtools-policy.json and declares `devtools: \"content-only\"` (rightkit-tauri-shell DevToolsPolicy::ContentOnly).",
  );
}
