import { existsSync, readFileSync } from "node:fs";
import path from "node:path";

const REGISTRY = JSON.parse(readFileSync(new URL("./release-switch-registry.json", import.meta.url), "utf8"));

export const CONTROL_CRATE = REGISTRY.ownerSession.crate;
export const OWNER_SESSION_CLASS = REGISTRY.ownerSession.class;
export const OWNER_SESSION_NAMES = Object.freeze([...REGISTRY.ownerSession.names]);
export const OWNER_SESSION_LAUNCHERS = Object.freeze([...REGISTRY.ownerSession.launchers]);
export const CONTROL_PIN_FILE = "control-service-pin.json";

const HEX64 = /^[0-9a-f]{64}$/;
const SEMVER = /^\d+\.\d+\.\d+$/;
const NAME_SOURCE = OWNER_SESSION_NAMES.join("|");
const nameRegExp = () => new RegExp(`(?<![A-Za-z0-9_])(?:${NAME_SOURCE})(?![A-Za-z0-9_])`, "g");

export function compareVersions(a, b) {
  const x = String(a).split(".").map(Number);
  const y = String(b).split(".").map(Number);
  for (let i = 0; i < 3; i += 1) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) < (y[i] ?? 0) ? -1 : 1;
  return 0;
}

export function validateControlPin(pin) {
  const problems = [];
  if (!pin || typeof pin !== "object" || Array.isArray(pin)) return ["the pin is not a JSON object"];
  if (pin.schema !== 1) problems.push("schema must be 1");
  if (pin.crate !== CONTROL_CRATE) problems.push(`crate must be ${CONTROL_CRATE}`);
  if (!Array.isArray(pin.sources) || pin.sources.length === 0 || pin.sources.some((s) => typeof s !== "string" || !s.startsWith("registry+"))) problems.push("sources must be a non-empty list of registry+ sources");
  if (typeof pin.minVersion !== "string" || !SEMVER.test(pin.minVersion)) problems.push("minVersion must be x.y.z");
  if (!pin.versions || typeof pin.versions !== "object" || Array.isArray(pin.versions)) problems.push("versions must be an object");
  else {
    for (const [version, entry] of Object.entries(pin.versions)) {
      if (!SEMVER.test(version)) problems.push(`versions.${version}: not x.y.z`);
      else if (compareVersions(version, pin.minVersion ?? "0.0.0") < 0) problems.push(`versions.${version}: below minVersion ${pin.minVersion}`);
      if (!entry || !HEX64.test(entry.checksum ?? "")) problems.push(`versions.${version}.checksum must be the lowercase sha256 of the published crate`);
      if (!Number.isInteger(entry?.protocol) || entry.protocol < 1) problems.push(`versions.${version}.protocol must be a positive integer`);
    }
  }
  if (!pin.runners || typeof pin.runners !== "object" || Array.isArray(pin.runners)) problems.push("runners must be an object");
  else {
    for (const [version, entry] of Object.entries(pin.runners)) {
      if (!SEMVER.test(version)) problems.push(`runners.${version}: not x.y.z`);
      if (!Number.isInteger(entry?.protocol) || entry.protocol < 1) problems.push(`runners.${version}.protocol must be a positive integer`);
    }
  }
  return problems;
}

export function loadControlPin(file = new URL(`./${CONTROL_PIN_FILE}`, import.meta.url)) {
  const pin = JSON.parse(readFileSync(file, "utf8"));
  const problems = validateControlPin(pin);
  if (problems.length) throw new Error(`${CONTROL_PIN_FILE} is invalid:\n- ${problems.join("\n- ")}`);
  return pin;
}

export function parseLockEntries(text) {
  const out = [];
  for (const block of String(text ?? "").split(/^\[\[package\]\]\s*$/m).slice(1)) {
    const field = (key) => new RegExp(`^${key} = "([^"]*)"`, "m").exec(block)?.[1] ?? null;
    const name = field("name");
    if (name) out.push({ name, version: field("version"), source: field("source"), checksum: field("checksum") });
  }
  return out;
}

export const controlEntries = (lockText) => parseLockEntries(lockText).filter((entry) => entry.name === CONTROL_CRATE);

export function controlEntryProblems(entry, pin) {
  const why = [];
  if (!entry.source) why.push("it builds from a path or git source, not the published crate");
  else if (!pin.sources.includes(entry.source)) why.push(`its source is ${entry.source}`);
  const known = pin.versions[entry.version];
  if (!known) why.push(`version ${entry.version} is not a pinned release (pinned: ${Object.keys(pin.versions).join(", ") || "none yet"})`);
  else if (entry.checksum !== known.checksum) why.push(`its checksum ${entry.checksum ?? "(none)"} is not the published ${known.checksum}`);
  return why;
}

export function controlServiceLockFindings({ lockText, pin = loadControlPin() }) {
  const findings = [];
  for (const entry of controlEntries(lockText)) {
    const why = controlEntryProblems(entry, pin);
    if (why.length === 0) continue;
    findings.push({
      layer: "lock", rule: "control-service-unpinned", file: "Cargo.lock",
      reason: `control-service-unpinned: package \`${CONTROL_CRATE}\` ${entry.version} in Cargo.lock is not the published control service: ${why.join("; ")}. Only a pinned release of the published crate may ship (${CONTROL_PIN_FILE}); the old rightkit-qa embedded control server and every ${CONTROL_CRATE} before ${pin.minVersion} stay refused`,
    });
  }
  return findings;
}

export function pinnedControlEntry(lockText, pin = loadControlPin()) {
  return controlEntries(lockText).find((entry) => controlEntryProblems(entry, pin).length === 0) ?? null;
}

export function findCargoLock(root, manifestRel = "Cargo.toml") {
  let dir = path.dirname(path.resolve(root, manifestRel));
  for (;;) {
    const candidate = path.join(dir, "Cargo.lock");
    if (existsSync(candidate)) return candidate;
    const parent = path.dirname(dir);
    if (parent === dir) return null;
    dir = parent;
  }
}

export function readCargoLockText(root, manifestRel) {
  const file = findCargoLock(root, manifestRel);
  if (!file) return null;
  try { return readFileSync(file, "utf8"); } catch { return null; }
}

export function ownerSessionHits(text) {
  const re = nameRegExp();
  const out = [];
  for (let m = re.exec(text); m; m = re.exec(text)) out.push({ name: m[0], index: m.index });
  return out;
}

export const stripOwnerSessionNames = (text) => String(text).replace(nameRegExp(), "");

const PACKAGE_NAME = /\[package\][^[]*?^\s*name\s*=\s*"([^"]+)"/ms;

export function crateDirsNamed(files, readFile, names) {
  const wanted = new Set(names);
  const out = new Set();
  for (const file of files.filter((f) => /(^|\/)Cargo\.toml$/.test(f))) {
    const dir = file.includes("/") ? file.slice(0, file.lastIndexOf("/") + 1) : "";
    if (!dir) continue;
    let text;
    try { text = String(readFile(file)); } catch { continue; }
    const name = PACKAGE_NAME.exec(text)?.[1];
    if (name && wanted.has(name)) out.add(dir);
  }
  return out;
}

export function owningCrateName(file, { stopAt, cache = new Map(), read = (f) => readFileSync(f, "utf8") } = {}) {
  let dir = path.dirname(file);
  const stop = stopAt ? path.resolve(stopAt) : null;
  for (;;) {
    if (cache.has(dir)) return cache.get(dir);
    const manifest = path.join(dir, "Cargo.toml");
    let name = null;
    if (existsSync(manifest)) {
      try { name = PACKAGE_NAME.exec(read(manifest))?.[1] ?? null; } catch { name = null; }
    }
    if (name) { cache.set(dir, name); return name; }
    const parent = path.dirname(dir);
    if (parent === dir || (stop && path.resolve(dir) === stop)) { cache.set(dir, null); return null; }
    dir = parent;
  }
}
