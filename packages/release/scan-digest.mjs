import crypto from "node:crypto";
import { allFeatureSets, crossFeatureSets, defaultCheckFeatureSets, hostFeatureSets } from "./feature-sets.mjs";

const sha256 = (value) => crypto.createHash("sha256").update(value).digest("hex");

export function canonicalJson(value) {
  if (value === null || typeof value === "string" || typeof value === "boolean") return JSON.stringify(value);
  if (typeof value === "number") {
    if (!Number.isFinite(value)) throw new TypeError("canonicalJson: non-finite number");
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (typeof value === "object") {
    const keys = Object.keys(value).sort();
    for (const key of keys) if (value[key] === undefined) throw new TypeError(`canonicalJson: undefined at ${key}`);
    return `{${keys.map((key) => `${JSON.stringify(key)}:${canonicalJson(value[key])}`).join(",")}}`;
  }
  throw new TypeError(`canonicalJson: unsupported ${typeof value}`);
}

export function digestScanSet(entries) {
  const rows = entries.map((e) => [String(e.id), String(e.class), String(e.command)]).sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
  return sha256(canonicalJson(rows));
}

export const rustScanId = Object.freeze({
  check: (name) => `check:${name}`,
  checkFeatures: (name, index) => `check-features:${name}:${index}`,
  clippy: (name, count, index) => (count === 1 ? `clippy:${name}` : `clippy:${name}:${index}`),
  doc: (name) => `doc:${name}`,
  testRust: (name, count, index) => `test:rust:${name}${count === 1 ? "" : `:${index}`}`,
  testRustSerial: (name, count, index) => `test:rust-serial:${name}${count === 1 ? "" : `:${index}`}`,
  packageList: (name) => `cargo-package-list:${name}`,
  changelog: (name) => `changelog-version:${name}`,
});

export function allFeaturesCheckIsRedundant({ set, declared, lintSets, explicit = false }) {
  if (explicit || !Array.isArray(declared) || !(set.length === 1 && set[0] === "--all-features")) return false;
  const enabledBy = (l) => {
    if (l.includes("--all-features")) return null;
    const on = new Set();
    for (let i = 0; i < l.length; i += 1) {
      const v = l[i] === "--features" || l[i] === "-F" ? l[i + 1] : l[i].startsWith("--features=") ? l[i].slice(11) : null;
      if (v) for (const f of v.split(/[\s,]+/).filter(Boolean)) on.add(f);
    }
    return on;
  };
  return lintSets.some((l) => { const on = enabledBy(l); return on !== null && declared.every((f) => on.has(f)); });
}

export function rustCratePlan(own = {}, platform = undefined, crate = "<crate>", declaredFeatures = null) {
  const configured = Array.isArray(own?.featureSets) && own.featureSets.length > 0;
  const declaredSets = configured ? hostFeatureSets(own, platform, "featureSets", crate) : [[]];
  const crossSets = configured ? crossFeatureSets(own, platform, "featureSets", crate) : declaredSets;
  const checkList = Array.isArray(own?.checkFeatureSets) ? hostFeatureSets(own, platform, "checkFeatureSets", crate) : null;
  const plan = planFrom(own, { configured, declaredSets, crossSets, checkList, crate });
  return { ...plan, checkSets: plan.checkSets.filter((set) => !allFeaturesCheckIsRedundant({ set, declared: declaredFeatures, lintSets: plan.lintSets, explicit: checkList !== null })) };
}

export function rustCoverageSets(own = {}, crate = "<crate>") {
  const configured = Array.isArray(own?.featureSets) && own.featureSets.length > 0;
  const declaredSets = configured ? allFeatureSets(own, "featureSets", crate) : [[]];
  const checkList = Array.isArray(own?.checkFeatureSets) ? allFeatureSets(own, "checkFeatureSets", crate) : null;
  const plan = planFrom(own, { configured, declaredSets, crossSets: declaredSets, checkList, crate });
  return [...(plan.defaultCheck ? [[]] : []), ...plan.lintSets, ...plan.checkSets];
}

function planFrom(own, { configured, declaredSets, crossSets, checkList, crate }) {
  const auto = own?.autoAllFeatures === true && !configured;
  const generated = Array.isArray(own?.autoFeatures) ? ["--features", own.autoFeatures.join(",")] : ["--all-features"];
  const lintSets = auto ? [[], generated] : declaredSets;
  const defaultCheck = lintSets.length > 0 && !lintSets.some((set) => set.length === 0);
  const remaining = auto && Array.isArray(own?.autoFeatures) ? [] : (checkList ?? defaultCheckFeatureSets(own, crate));
  const checkSets = (lintSets.some((set) => set.includes("--all-features")) ? [] : remaining).filter((set) => set.length);
  return { lintSets, baseSets: declaredSets, crossSets, defaultCheck, checkSets, none: configured && lintSets.length === 0 };
}

export const CLIPPY_UNIVERSAL_FEATURE_FLAGS = Object.freeze(["--all-features", "--no-default-features"]);
const optionValue = (set, names) => {
  for (let i = 0; i < set.length; i += 1) for (const n of names) { if (set[i] === n) return set[i + 1] ?? null; if (set[i].startsWith(`${n}=`)) return set[i].slice(n.length + 1); }
  return null;
};
export const clippySelectionOf = (set) => ({ target: optionValue(set, ["--target"]), profile: set.includes("--release") || set.includes("-r") ? "release" : optionValue(set, ["--profile"]) });

export function clippyBatchPlan(entries, { solo = [], separate = new Map(), sidecarBound = new Set(), toolchain = null, lint = ["-D", "warnings"] } = {}) {
  const soloSet = new Set(solo);
  const groups = new Map();
  for (const e of entries) {
    const set = [...e.set];
    const crate = e.crate ?? e.name;
    const sel = clippySelectionOf(set);
    let reason = null;
    if (soloSet.has(e.name) || soloSet.has(crate)) reason = "ci/shards.json solo: the crate always gets an invocation of its own";
    else if (separate instanceof Map && separate.has(e.name)) reason = separate.get(e.name);
    else if (set.some((w) => !CLIPPY_UNIVERSAL_FEATURE_FLAGS.includes(w))) reason = `ci/gate.config.json featureSets names crate-specific features (${set.join(" ")})${e.count > 1 ? `; ${crate} declares ${e.count} feature configurations that are separate invocations by construction` : ""}`;
    const bound = sidecarBound.has(e.name) || sidecarBound.has(crate);
    const identity = { ws: e.ws, set, target: sel.target, profile: sel.profile, lint, ...(reason || bound ? { only: e.name, sidecar: bound } : {}) };
    const key = canonicalJson({ ...identity, toolchain, env: e.env ?? null });
    if (!groups.has(key)) groups.set(key, { key, identity: canonicalJson(identity), ws: e.ws, set, target: sel.target, profile: sel.profile, units: [], crates: [], reason: reason ?? (bound ? "sidecar-bound: scheduled after its sidecar prerequisite, never batched with independent crates" : null), order: bound ? "sidecar" : "independent" });
    const g = groups.get(key);
    g.units.push(e.name); if (!g.crates.includes(crate)) g.crates.push(crate);
  }
  const batches = [...groups.values()].map((g) => ({ ...g, units: g.units.sort(), crates: g.crates.sort() })).map((g) => ({ ...g, id: `clippy:batch:${g.ws === "." ? "" : `${g.ws}:`}${sha256(`${g.identity}\0${g.units.join("\0")}`).slice(0, 8)}` }));
  batches.sort((a, b) => (a.order === b.order ? (a.ws === b.ws ? (a.key < b.key ? -1 : 1) : a.ws < b.ws ? -1 : 1) : a.order === "independent" ? -1 : 1));
  const notes = batches.filter((b) => b.reason).map((b) => `clippy batching: ${b.units.join(", ")} (${b.set.join(" ") || "default features"}) stays its own invocation: ${b.reason}`);
  notes.push(`clippy batching: ${entries.length} crate configuration(s) in ${batches.length} invocation(s), each \`-p\` list exactly its members, \`--locked\` and \`--no-deps\` on every one; no batch is \`--workspace\``);
  return { batches, notes };
}

export const WORKSPACE_SCAN_IDS = Object.freeze(["cargo-metadata", "cargo-deny", "cargo-audit", "actionlint", "yaml-parse", "toml-parse", "json-parse", "license", "secret-scan"]);
export const REQUIRED_SCAN_PREFIXES = Object.freeze(["rustfmt:"]);

export function requiredScanIds({ units, crateFeatures = {}, platform = undefined, exists, declaredFeaturesOf = () => null, includeTests = false, perCrateWorkspaces = undefined, clippyBatching = false, shardSolo = [], sidecarBound = new Set() }) {
  if (!Array.isArray(units) || units.length === 0 || !units.every((n) => typeof n === "string" && n)) throw new TypeError("requiredScanIds: units must be a non-empty array of names");
  if (typeof exists !== "function") throw new TypeError("requiredScanIds: exists(repoPath) is required");
  const perCrate = perCrateWorkspaces ?? units.every((n) => exists(`crates/${n}/Cargo.lock`));
  const ids = new Set(WORKSPACE_SCAN_IDS.filter((id) => !(perCrate && /^cargo-(metadata|deny|audit)$/.test(id))));
  if (!perCrate && exists("ci/advisory-exceptions.json")) ids.add("advisory-exceptions");
  if (exists("packages/release/rightkit-ownership.json") && exists("crates/rightkit-ownership/catalog/ownership-catalog.json")) ids.add("ownership-catalog");
  if (exists("scripts/generate-index.mjs")) ids.add("generated-docs");
  const clippyEntries = [];
  for (const name of units) {
    const own = crateFeatures?.[name] ?? {};
    const { lintSets, baseSets, defaultCheck, checkSets, none } = rustCratePlan(own, platform, name, declaredFeaturesOf(name));
    if (perCrate) {
      for (const id of ["cargo-metadata", "cargo-deny", "cargo-audit"]) ids.add(`${id}:${name}`);
      if (exists(`crates/${name}/.rightkit/advisory-exceptions.json`)) ids.add(`advisory-exceptions:${name}`);
    }
    ids.add(rustScanId.packageList(name));
    if (exists(`crates/${name}/CHANGELOG.md`)) ids.add(rustScanId.changelog(name));
    if (none) continue;
    if (defaultCheck) ids.add(rustScanId.check(name));
    checkSets.forEach((_set, i) => ids.add(rustScanId.checkFeatures(name, i)));
    if (clippyBatching) lintSets.forEach((set) => clippyEntries.push({ name, crate: name, ws: ".", set, count: lintSets.length, env: null }));
    else lintSets.forEach((_set, i) => ids.add(rustScanId.clippy(name, lintSets.length, i)));
    if (exists(`crates/${name}/src/lib.rs`)) ids.add(rustScanId.doc(name));
    if (includeTests) {
      baseSets.forEach((_set, i) => {
        ids.add(rustScanId.testRust(name, baseSets.length, i));
        if (own.alsoSerial) ids.add(rustScanId.testRustSerial(name, baseSets.length, i));
      });
    }
  }
  if (clippyBatching) for (const b of clippyBatchPlan(clippyEntries, { solo: shardSolo, separate: new Map(), sidecarBound }).batches) ids.add(b.id);
  return [...ids].sort();
}

export function requiredScanProblems(rows, required, prefixes = REQUIRED_SCAN_PREFIXES) {
  const byId = new Map();
  for (const row of Array.isArray(rows) ? rows : []) if (row && typeof row.id === "string") byId.set(row.id, row);
  const problems = [];
  for (const id of required) {
    const row = byId.get(id);
    if (!row) problems.push(`required scan ${id} is missing`);
    else if (row.status !== "pass") problems.push(`required scan ${id} is ${row.status}`);
  }
  for (const prefix of prefixes) if (![...byId.values()].some((row) => row.id.startsWith(prefix) && row.status === "pass")) problems.push(`no passing ${prefix}* scan`);
  return problems;
}
