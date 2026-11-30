import { hasHostScopedSets, unlintedFeatures } from "./feature-sets.mjs";
import { createRequire } from "node:module";

export class FeatureManifestError extends Error {
  constructor(kind, detail) { super(`FEATURE_MANIFEST_${kind.toUpperCase().replace(/-/g, "_")}: ${detail}`); this.name = "FeatureManifestError"; this.kind = kind; }
}

let smolTomlParse;
export function decodedManifest(text, where = "Cargo.toml") {
  if (typeof text !== "string") throw new FeatureManifestError("missing", `${where} could not be read`);
  let parse;
  try { parse = (smolTomlParse ??= createRequire(import.meta.url)("smol-toml").parse); } catch (e) { throw new FeatureManifestError("parser-missing", `${where}: smol-toml cannot be loaded (${e.message}); install @rightkit/release's dependencies where the gate runs`); }
  try { return parse(text.replace(/^﻿/, "")); } catch (e) { throw new FeatureManifestError("malformed", `${where} is not valid TOML: ${String(e?.message ?? e).split("\n")[0]}`); }
}

const isTable = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

function featuresOfDoc(doc, where) {
  const table = doc.features === undefined ? {} : doc.features;
  if (!isTable(table)) throw new FeatureManifestError("malformed", `${where}: [features] is not a table`);
  const out = new Map();
  for (const [name, members] of Object.entries(table)) {
    if (!Array.isArray(members) || members.some((m) => typeof m !== "string")) throw new FeatureManifestError("malformed", `${where}: feature "${name}" is not a list of strings`);
    out.set(name, [...members]);
  }
  return out;
}

function optionalDependenciesOfDoc(doc, where) {
  const tables = [doc.dependencies, doc["build-dependencies"], doc.build_dependencies, ...(isTable(doc.target) ? Object.values(doc.target).flatMap((t) => (isTable(t) ? [t.dependencies, t["build-dependencies"], t.build_dependencies] : [null])) : [])];
  const optional = new Set();
  for (const t of tables) {
    if (t === undefined) continue;
    if (!isTable(t)) throw new FeatureManifestError("malformed", `${where}: a dependency table is not a table`);
    for (const [name, spec] of Object.entries(t)) if (isTable(spec) && spec.optional === true) optional.add(name);
  }
  return optional;
}

export function manifestFeatures(text, where = "Cargo.toml") { return featuresOfDoc(decodedManifest(text, where), where); }

export const declaredFeatureNames = (text, where) => [...manifestFeatures(text, where).keys()].filter((name) => name !== "default");

export function crateFeatureModel(text, where = "Cargo.toml") {
  const doc = decodedManifest(text, where);
  const features = featuresOfDoc(doc, where);
  const referenced = new Set([...features.values()].flat().filter((v) => v.startsWith("dep:")).map((v) => v.slice(4)));
  const implicit = new Set([...optionalDependenciesOfDoc(doc, where)].filter((name) => !referenced.has(name) && !features.has(name)));
  for (const name of implicit) features.set(name, [`dep:${name}`]);
  return { features, implicit };
}

export function allFeatureNamesOf(text) {
  try { return [...crateFeatureModel(text).features.keys()].filter((name) => name !== "default"); } catch { return null; }
}

export function featuresEnabledBy(features, set, implicit = new Set()) {
  const names = new Set(features.keys());
  let all = false; let noDefault = false; const asked = [];
  const words = Array.isArray(set) ? set : [];
  for (let k = 0; k < words.length; k += 1) {
    const w = String(words[k]);
    if (w === "--all-features") all = true;
    else if (w === "--no-default-features") noDefault = true;
    else if (w === "--features" || w === "-F") { asked.push(...String(words[k + 1] ?? "").split(/[,\s]+/)); k += 1; }
    else if (w.startsWith("--features=")) asked.push(...w.slice("--features=".length).split(/[,\s]+/));
    else if (w.startsWith("-F") && w.length > 2) asked.push(...w.slice(2).split(/[,\s]+/));
  }
  if (all) return new Set(names);
  const enabled = new Set();
  const queue = [...asked.filter(Boolean)];
  if (!noDefault && names.has("default")) queue.push("default");
  while (queue.length) {
    const name = queue.pop();
    if (enabled.has(name) || name.startsWith("dep:")) continue;
    if (name.includes("/")) {
      const dep = name.slice(0, name.indexOf("/"));
      if (!dep.endsWith("?") && implicit.has(dep)) queue.push(dep);
      continue;
    }
    enabled.add(name);
    for (const member of features.get(name) ?? []) queue.push(member);
  }
  return enabled;
}

export function uncoveredFeatures(manifestText, sets, unlinted = {}, where = "Cargo.toml") {
  const { features, implicit } = crateFeatureModel(manifestText, where);
  const declared = [...features.keys()].filter((name) => name !== "default" && !Object.hasOwn(unlinted, name));
  const covered = new Set();
  for (const set of sets) for (const f of featuresEnabledBy(features, set, implicit)) covered.add(f);
  return declared.filter((name) => !covered.has(name)).sort();
}

export function unlintedFeatureProblems({ name, manifestText, sets, unlinted = {} }) {
  const { features, implicit } = crateFeatureModel(manifestText, `crate ${name} Cargo.toml`);
  const enabled = new Set();
  for (const set of sets) for (const f of featuresEnabledBy(features, set, implicit)) enabled.add(f);
  const problems = [];
  for (const feature of Object.keys(unlinted).sort()) {
    if (feature === "default" || !features.has(feature)) problems.push(`UNLINTED_FEATURE_UNKNOWN ${name}: unlintedFeatures names "${feature}", which the crate's Cargo.toml does not declare; remove it from ci/gate.config.json rust.${name}.unlintedFeatures`);
    else if (enabled.has(feature)) problems.push(`UNLINTED_FEATURE_ENABLED ${name}: unlintedFeatures names "${feature}" but a declared feature set enables it; it is linted, so remove it from ci/gate.config.json rust.${name}.unlintedFeatures`);
  }
  return problems;
}

export function featureCoverageProblems({ name, manifestText, sets, unlinted = {} }) {
  try {
    const missing = uncoveredFeatures(manifestText, sets, unlinted, `crate ${name} Cargo.toml`);
    const planned = sets.map((s) => (s.length ? s.join(" ") : "default features")).join("; ");
    return [
      ...missing.map((feature) => `FEATURE_UNCOVERED ${name}: feature "${feature}" is enabled by none of the planned feature sets (${planned}); add a set that enables it to ci/gate.config.json rust.${name}.featureSets, or --all-features where the features do not conflict, or name it with a reason in rust.${name}.unlintedFeatures`),
      ...unlintedFeatureProblems({ name, manifestText, sets, unlinted }),
    ];
  } catch (error) {
    if (error instanceof FeatureManifestError) return [`${error.message}; feature coverage of ${name} cannot be judged`];
    throw error;
  }
}

export function effectiveCrateFeatures({ crateFeatures = {}, units, manifestOf }) {
  const out = { ...crateFeatures };
  for (const name of units) {
    const own = crateFeatures?.[name] ?? {};
    const unlinted = Object.keys(unlintedFeatures(own, name));
    hasHostScopedSets(own, name);
    if (Array.isArray(own.featureSets) && own.featureSets.length) continue;
    let text;
    try { text = manifestOf(name); } catch (error) { throw new FeatureManifestError("missing", `crate ${name} Cargo.toml could not be read (${error?.message ?? error})`); }
    const { features } = crateFeatureModel(text, `crate ${name} Cargo.toml`);
    const declared = [...features.keys()].filter((feature) => feature !== "default");
    if (!declared.length) continue;
    if (unlinted.length) {
      const rest = declared.filter((feature) => !unlinted.includes(feature)).sort();
      if (rest.length) out[name] = { ...own, autoAllFeatures: true, autoFeatures: rest };
    } else out[name] = { ...own, autoAllFeatures: true };
  }
  return out;
}
