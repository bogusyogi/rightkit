import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { loadTomlParse } from "./toml-parser.mjs";
import { findCargoManifests, isExcludedScanDirectory } from "./cargo-contract.mjs";
import { defaultReleaseConfigFile, isJsonReleaseConfig } from "./release-config.mjs";

const parse = (text) => loadTomlParse()(text);
export const CARGO_PROFILE_TEMPLATE = fileURLToPath(new URL("./templates/cargo-profiles.toml", import.meta.url));
export const RETIRED_PROFILE = "release-iterate";
const ENV_ALLOW_MARKER = "rightkit-allow: debug-assertions-env";
const ENV_WINDOW_LINES = 12;
const SOURCE_SKIP = new Set(["tests", "examples", "benches", "reference"]);
const ENV_READ = /env::var|var_os|env::set_var|env::remove_var|\benv!\s*\(|option_env!|_env\(|env_var|env_nonempty/;

// One release profile for the suite (Adrian's rulings K10 and K17, OWNER-DECISIONS.md in orthic): no LTO, 16
// codegen units and stripped symbols. Every workspace carries the template's keys (`strip = "symbols"`, K7 and
// K17; `panic = "unwind"`, the template's own key, which no ruling names). Every other key is refused unless it
// is listed here at Cargo's default, so an unlisted key such as `split-debuginfo` is refused at any value, and
// `debug` passes only as false or 0: a release build carries no line tables. A key changes for every app at
// once, through a numbered item (orthic#36 proposal 125), never in one app.
// "No LTO" is K17's wording for Cargo's default, `lto = false`: no LTO across crates, while rustc still runs
// thin-local LTO inside each crate. `lto = "off"`, which turns that off too, is a different setting. No ruling
// names it, so it is refused like any other value that is not the default.
const CARGO_RELEASE_DEFAULTS = Object.freeze({
  "opt-level": 3,
  lto: false,
  "codegen-units": 16,
  debug: false,
  incremental: false,
  "overflow-checks": false,
  "debug-assertions": false,
});

export function loadCargoProfileTemplate(file = CARGO_PROFILE_TEMPLATE) {
  const profile = parse(readFileSync(file, "utf8")).profile ?? {};
  const release = isTable(profile.release) ? { ...profile.release } : {};
  return { releasePanic: release.panic, releaseStrip: release.strip, release };
}

const isTable = (value) => value && typeof value === "object" && !Array.isArray(value);
const show = (value) => JSON.stringify(value);

function compareTable(actual, expected, tableName, finding) {
  if (!isTable(actual)) { finding("profile-missing", `${tableName} is missing`); return; }
  for (const [key, value] of Object.entries(expected)) {
    if (!(key in actual)) finding("profile-key", `${tableName} is missing ${key} = ${show(value)}`);
    else if (actual[key] !== value) finding("profile-key", `${tableName} has ${key} = ${show(actual[key])}; the template requires ${show(value)}`);
  }
  for (const key of Object.keys(actual)) if (!(key in expected)) finding("profile-extra", `${tableName} has ${key}, which is not in the template`);
}

export function checkManifestProfiles(manifest, template, file) {
  const findings = [];
  const finding = (rule, message) => findings.push({ rule, file, message });
  const profiles = isTable(manifest.profile) ? manifest.profile : {};
  for (const name of Object.keys(profiles)) {
    if (name !== "release" && name !== RETIRED_PROFILE) finding("profile-extra", `[profile.${name}] is not allowed: every gate build uses [profile.release] for the host target (one output directory, GATE-CONTRACT GC-A07); delete the table`);
  }
  const required = template.release ?? { panic: template.releasePanic };
  for (const [key, value] of Object.entries(required)) {
    if (profiles.release?.[key] !== value) finding(key, `[profile.release] ${key} must be ${show(value)} (found ${show(profiles.release?.[key])})`);
  }
  if (isTable(profiles.release)) {
    for (const [key, value] of Object.entries(profiles.release)) {
      if (key in required) continue;
      if (key in CARGO_RELEASE_DEFAULTS && (value === CARGO_RELEASE_DEFAULTS[key] || (key === "debug" && value === 0))) continue;
      finding("profile-release-override", `[profile.release] sets ${key} = ${show(value)}; the suite has one release profile (K10, K17), and a key outside it also splits cross-app crate seeding; remove it`);
    }
  }
  if (RETIRED_PROFILE in profiles) finding("retired-profile", `[profile.${RETIRED_PROFILE}] is retired; delete it and its package overrides`);
  for (const [name, table] of Object.entries(profiles)) {
    if (isTable(table) && table.inherits === RETIRED_PROFILE) finding("retired-profile", `[profile.${name}] inherits the retired ${RETIRED_PROFILE} profile`);
  }
  return findings;
}

const NON_SHIPPING_PREFIXES = ["qa", "benchmarks"];
const CARGO_PROFILE_EXEMPT_KEY = "cargoProfileExempt";
const STRING_LITERAL = /"([^"\\\n]*)"|'([^'\\\n]*)'/g;

export function readCargoProfileExempt(root) {
  const configFile = defaultReleaseConfigFile(root);
  const file = path.join(root, configFile);
  const findings = [];
  if (!existsSync(file)) return { paths: [], findings };
  let entries;
  if (isJsonReleaseConfig(configFile)) {
    let declared;
    try { declared = JSON.parse(readFileSync(file, "utf8").replace(/^\uFEFF/, ""))?.[CARGO_PROFILE_EXEMPT_KEY]; }
    catch (error) { return { paths: [], findings: [{ rule: "invalid-exempt", file: configFile, message: `is not valid JSON, so ${CARGO_PROFILE_EXEMPT_KEY} cannot be read: ${error.message}` }] }; }
    if (declared === undefined) return { paths: [], findings };
    if (!Array.isArray(declared) || declared.some((entry) => typeof entry !== "string")) findings.push({ rule: "invalid-exempt", file: configFile, message: `${CARGO_PROFILE_EXEMPT_KEY} must be an array of strings` });
    entries = Array.isArray(declared) ? declared.filter((entry) => typeof entry === "string") : [];
  } else {
    const match = new RegExp(`\\b${CARGO_PROFILE_EXEMPT_KEY}\\s*:\\s*\\[([^\\]]*)\\]`).exec(readFileSync(file, "utf8"));
    if (!match) return { paths: [], findings };
    const body = match[1];
    if (body.replace(STRING_LITERAL, "").replace(/[,\s]/g, "") !== "") {
      findings.push({ rule: "invalid-exempt", file: configFile, message: `${CARGO_PROFILE_EXEMPT_KEY} must be an array of string literals` });
    }
    entries = [...body.matchAll(STRING_LITERAL)].map(([, double, single]) => double ?? single);
  }
  const paths = [];
  for (const entry of entries) {
    const normalized = path.posix.normalize(entry.replace(/\\/g, "/")).replace(/\/+$/, "");
    if (normalized === "." || normalized === "" || path.posix.isAbsolute(normalized) || normalized.split("/").includes("..")) {
      findings.push({ rule: "invalid-exempt", file: configFile, message: `${CARGO_PROFILE_EXEMPT_KEY} entry ${JSON.stringify(entry)} must be a relative directory inside the app` });
    } else paths.push(normalized);
  }
  return { paths, findings };
}

const dirOf = (file) => path.posix.dirname(file);
const isWithinDir = (dir, ancestor) => ancestor === "." || dir === ancestor || dir.startsWith(`${ancestor}/`);

export function findProfileRoots(root, manifests = findCargoManifests(root), declared = readCargoProfileExempt(root)) {
  const parsed = [];
  const findings = [...declared.findings];
  for (const manifest of manifests) {
    const file = path.relative(root, manifest).split(path.sep).join("/");
    try { parsed.push({ manifest, file, toml: parse(readFileSync(manifest, "utf8")) }); }
    catch (error) { findings.push({ rule: "invalid-toml", file, message: `is not valid TOML: ${error.message}` }); }
  }
  const exemptPrefixes = [...NON_SHIPPING_PREFIXES, ...declared.paths];
  const isWorkspace = ({ toml }) => isTable(toml.workspace);
  const roots = parsed.filter((entry) => {
    if (exemptPrefixes.some((prefix) => entry.file.startsWith(`${prefix}/`))) return false;
    if (isWorkspace(entry)) return true;
    return !parsed.some((other) => other !== entry && isWorkspace(other) && isWithinDir(dirOf(entry.file), dirOf(other.file)));
  });
  const members = parsed.filter((entry) => !roots.includes(entry) && !exemptPrefixes.some((prefix) => entry.file.startsWith(`${prefix}/`)));
  return { roots, members, findings };
}

function* rustFiles(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (isExcludedScanDirectory(entry.name, path.basename(dir)) || SOURCE_SKIP.has(entry.name)) continue;
      yield* rustFiles(full);
    } else if (entry.isFile() && entry.name.endsWith(".rs")) yield full;
  }
}

export function scanDebugAssertionSources(root) {
  const findings = [];
  for (const file of rustFiles(root)) {
    const text = readFileSync(file, "utf8");
    if (!text.includes("debug_assertions")) continue;
    const label = path.relative(root, file).split(path.sep).join("/");
    const lineAt = (index) => text.slice(0, index).split("\n").length;
    const lines = text.split("\n");
    lines.forEach((line, index) => {
      const trimmed = line.trim();
      if (trimmed.startsWith("//") || !line.includes("debug_assertions") || line.includes("windows_subsystem")) return;
      if (!/#!?\[cfg|cfg!\s*\(/.test(line)) return;
      if (line.includes(ENV_ALLOW_MARKER) || (lines[index - 1] ?? "").includes(ENV_ALLOW_MARKER)) return;
      if (ENV_READ.test(lines.slice(index, index + ENV_WINDOW_LINES + 1).join("\n"))) {
        findings.push({ rule: "debug-assertions-env", file: label, line: index + 1, message: "environment-variable override gated by cfg(debug_assertions): present in cargo test, absent from both installers (dev and release use [profile.release]); inject it (a config value or a test root the caller passes), never read it from the environment" });
      }
    });
  }
  return findings;
}

export function scanCargoProfileContract(root, { template = loadCargoProfileTemplate(), sources = true } = {}) {
  const scanRoot = path.resolve(root);
  const { roots, members, findings } = findProfileRoots(scanRoot);
  for (const { toml, file } of roots) findings.push(...checkManifestProfiles(toml, template, file));
  for (const { toml, file } of members) findings.push(...checkManifestProfiles(toml, template, file).filter((f) => f.rule === "profile-extra" || f.rule === "retired-profile"));
  if (sources && existsSync(scanRoot)) findings.push(...scanDebugAssertionSources(scanRoot));
  return findings;
}

export function formatCargoProfileFindings(findings, label) {
  return findings.map(({ rule, file, line, message }) => `${label} ${file}${line ? `:${line}` : ""} [${rule}] ${message}`);
}

export function assertCargoProfileContract(root, label = path.basename(path.resolve(root)), options) {
  const findings = scanCargoProfileContract(root, options);
  if (findings.length) {
    throw new Error(`${label} breaks the RightKit Cargo profile contract (templates/cargo-profiles.toml):\n${formatCargoProfileFindings(findings, label).join("\n")}`);
  }
  return 0;
}
