import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";
import { cargoManifestState } from "./cargo-manifest-text.mjs";

export const FORBIDDEN_PACKAGE_PATH = /(^|\/)(?:\.env(?:\.[^/]*)?|target(?:\/.*)?|node_modules(?:\/.*)?|[^/]+\.(?:p8|p12|pem|key))$/i;
// A PEM private key is its header followed by key data: a line of base64, after a line break or after an escaped "\n" inside a string literal (a key
// pasted into code or JSON). The header alone is a format marker, as in code that checks an uploaded key's shape (rightkit-remote-gateway push_key.rs:
// valid_p8 compares the text with the BEGIN/END markers); it holds no key and is not flagged, so no exemption record is needed for it.
export const PEM_PRIVATE_KEY = /-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----(?:\r?\n|(?:\\r)?\\n)[A-Za-z0-9+/=]{40,}/;
export const SECRET_PATTERNS = [
  PEM_PRIVATE_KEY,
  /\bAKIA[0-9A-Z]{16}\b/,
  /\bgh[pousr]_[A-Za-z0-9_]{20,}\b/,
  /\bnpm_[A-Za-z0-9]{30,}\b/,
];

export function packageFileViolations(files) {
  return files
    .map((file) => file.trim().replaceAll("\\", "/"))
    .filter(Boolean)
    .filter((file) => FORBIDDEN_PACKAGE_PATH.test(file));
}

// ---- the secret scan ---------------------------------------------------------------------------------------------------
export const SECRET_SCAN_RECORDS_FILE = ".rightkit/secret-scan-records.json";
const RECORD_KINDS = Object.freeze(["env-template", "fixture"]);
const RECORD_KEYS = Object.freeze(["path", "sha256", "kind", "note"]);
const RECORD_NOTE_PLACEHOLDER = "<what it holds and why it is safe>";
const ENV_TEMPLATE = /(^|\/)\.env(?:\.[^/]*)?\.(?:example|sample|template)$/i;
const SECRET_PATTERN_LABELS = Object.freeze(["a PEM private key", "an AWS access key id (AKIA)", "a GitHub token (gh*_)", "an npm token (npm_)"]);
const TEMPLATE_SHAPES = Object.freeze([
  [PEM_PRIVATE_KEY, "a PEM private key"],
  [/github_pat_[A-Za-z0-9_]{22,}/, "a GitHub fine-grained token (github_pat_)"],
  [/sk_live_[A-Za-z0-9]{16,}/, "a Stripe live key (sk_live_)"],
  [/xox[abprs]-[A-Za-z0-9-]{10,}/, "a Slack token (xox*-)"],
  [/AIza[0-9A-Za-z_-]{35}/, "a Google API key (AIza)"],
  [/hooks\.slack\.com\/services\/T[A-Z0-9]+\/B[A-Z0-9]+\/[A-Za-z0-9]+/, "a Slack webhook URL"],
]);
const FILE_SHAPES = Object.freeze(SECRET_PATTERNS.map((pattern, index) => [pattern, SECRET_PATTERN_LABELS[index]]));
const TEMPLATE_ALL_SHAPES = Object.freeze([...FILE_SHAPES, ...TEMPLATE_SHAPES]);
const UTF8 = new TextDecoder("utf-8", { fatal: true });

const neverRecordable = (relative) => FORBIDDEN_PACKAGE_PATH.test(relative) && !ENV_TEMPLATE.test(relative);
const sha256Hex = (bytes) => createHash("sha256").update(bytes).digest("hex");
const recordDigest = (bytes) => sha256Hex(Buffer.from(Buffer.from(bytes).toString("latin1").replace(/\r\n/g, "\n"), "latin1"));
const recordLine = (relative, sha256, kind) => JSON.stringify({ path: relative, sha256, kind, note: RECORD_NOTE_PLACEHOLDER });
const repoRelativePath = (p) => p !== "" && p !== "." && !p.includes("\\") && !p.includes("\0") && !p.startsWith("/") && !/^[A-Za-z]:/.test(p) && !p.endsWith("/")
  && path.posix.normalize(p) === p && !p.split("/").includes("..");

/** `{ records: Map<path, { sha256, kind, note }>, problems: string[] }` from the text of the records file (undefined: no file). A record with a problem admits nothing. */
export function parseSecretScanRecords(text) {
  const records = new Map();
  const problems = [];
  const bad = (message) => problems.push(`${SECRET_SCAN_RECORDS_FILE}: ${message}`);
  if (text === undefined) return { records, problems };
  let doc;
  try { doc = JSON.parse(String(text).replace(/^\uFEFF/, "")); } catch (error) { bad(`is not valid JSON (${error.message})`); return { records, problems }; }
  if (doc === null || typeof doc !== "object" || Array.isArray(doc)) { bad('must be an object { "schema": 1, "records": [...] }'); return { records, problems }; }
  for (const key of Object.keys(doc)) if (key !== "schema" && key !== "records") bad(`has an unknown key ${JSON.stringify(key)}`);
  if (doc.schema !== 1) { bad(`schema must be 1 (found ${JSON.stringify(doc.schema)}); no record is read`); return { records, problems }; }
  if (!Array.isArray(doc.records)) { bad('"records" must be an array'); return { records, problems }; }
  const counts = new Map();
  const valid = [];
  doc.records.forEach((record, index) => {
    if (record === null || typeof record !== "object" || Array.isArray(record)) { bad(`record ${index} must be an object`); return; }
    const label = typeof record.path === "string" ? `record ${index} (${JSON.stringify(record.path)})` : `record ${index}`;
    let ok = true;
    const fail = (message) => { bad(`${label}: ${message}`); ok = false; };
    for (const key of Object.keys(record)) if (!RECORD_KEYS.includes(key)) fail(`has an unknown key ${JSON.stringify(key)}`);
    if (typeof record.path !== "string" || !repoRelativePath(record.path)) fail('"path" must be a normalised repository-relative path with forward slashes');
    if (typeof record.sha256 !== "string" || !/^[0-9a-f]{64}$/i.test(record.sha256)) fail('"sha256" must be 64 hex characters, the sha256 of the file bytes with CRLF read as LF');
    if (!RECORD_KINDS.includes(record.kind)) fail(`"kind" must be one of ${RECORD_KINDS.join(", ")}`);
    if (typeof record.note !== "string" || record.note.trim() === "" || record.note.trim() === RECORD_NOTE_PLACEHOLDER) fail('"note" must say what the file holds and why it is safe');
    if (typeof record.path === "string") counts.set(record.path, (counts.get(record.path) ?? 0) + 1);
    if (!ok) return;
    if (neverRecordable(record.path)) fail("names a path that can never be recorded (.env and every .env.* that is not a template, *.pem, *.p8, *.p12, *.key)");
    else if (record.kind === "env-template" && !ENV_TEMPLATE.test(record.path)) fail('kind "env-template" names a path that is not an env template (.env.example, .env.<name>.example, .env.sample, .env.template)');
    else if (record.kind === "fixture" && ENV_TEMPLATE.test(record.path)) fail('kind "fixture" cannot admit an env template; record it as "env-template"');
    else valid.push(record);
  });
  for (const [recorded, count] of counts) if (count > 1) bad(`${JSON.stringify(recorded)} is recorded ${count} times; keep one record per path`);
  for (const record of valid) if (counts.get(record.path) === 1) records.set(record.path, { sha256: record.sha256.toLowerCase(), kind: record.kind, note: record.note });
  return { records, problems };
}

function readSecretScanRecords(repoRoot) {
  const file = path.join(repoRoot, SECRET_SCAN_RECORDS_FILE);
  try {
    if (!fs.lstatSync(file).isFile()) return { problems: [`${SECRET_SCAN_RECORDS_FILE}: is not a regular file`] };
    const relative = path.relative(fs.realpathSync(repoRoot), fs.realpathSync(file));
    if (relative === ".." || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)) return { problems: [`${SECRET_SCAN_RECORDS_FILE}: resolves outside the repository`] };
    return parseSecretScanRecords(fs.readFileSync(file, "utf8"));
  } catch (error) {
    if (error?.code === "ENOENT" || error?.code === "ENOTDIR") return parseSecretScanRecords(undefined);
    return { problems: [`${SECRET_SCAN_RECORDS_FILE}: cannot be read (${error?.code ?? error?.message})`] };
  }
}

function notUtf8(bytes) {
  if (bytes.length >= 2 && ((bytes[0] === 0xff && bytes[1] === 0xfe) || (bytes[0] === 0xfe && bytes[1] === 0xff))) return "starts with a UTF-16 byte-order mark";
  if (bytes.includes(0)) return "contains NUL bytes";
  try { UTF8.decode(bytes); } catch { return "is not valid UTF-8"; }
  return null;
}

function contentHits(text, shapes) {
  const hits = new Map();
  for (const [shape, label] of shapes) {
    const pattern = new RegExp(shape.source, `${shape.flags.replace("g", "")}g`);
    const lines = hits.get(label) ?? [];
    let line = 1;
    let newline = text.indexOf("\n");
    for (let match = pattern.exec(text); match !== null && lines.length < 5; match = pattern.exec(text)) {
      while (newline !== -1 && newline < match.index) { line += 1; newline = text.indexOf("\n", newline + 1); }
      if (!lines.includes(line)) lines.push(line);
      pattern.lastIndex = newline === -1 ? text.length : newline + 1;
    }
    if (lines.length) hits.set(label, lines);
  }
  const found = [...hits].map(([label, lines]) => ({ label, lines: [...lines].sort((a, b) => a - b).slice(0, 5) }));
  return found.sort((a, b) => a.lines[0] - b.lines[0] || (a.label < b.label ? -1 : 1));
}

const hitsText = (hits) => hits.map((hit) => `${hit.label} (line${hit.lines.length > 1 ? "s" : ""} ${hit.lines.join(", ")})`).join("; ");
const firstLine = (hits) => Math.min(...hits.flatMap((hit) => hit.lines));

function publishableOwner(file, repoRoot) {
  const root = path.resolve(repoRoot);
  const shown = (dir) => path.relative(root, dir).replaceAll("\\", "/") || ".";
  let cargoDecided = false;
  let npmDecided = false;
  for (let dir = path.dirname(path.resolve(file)); ; dir = path.dirname(dir)) {
    const outside = path.relative(root, dir);
    if (outside === ".." || outside.startsWith(`..${path.sep}`) || path.isAbsolute(outside)) return null;
    if (!cargoDecided && fs.existsSync(path.join(dir, "Cargo.toml"))) {
      cargoDecided = true;
      let state = null;
      try { state = cargoManifestState(fs.readFileSync(path.join(dir, "Cargo.toml"), "utf8")); } catch { /* unreadable: publishable */ }
      if (state === null || (state.hasPackage && !state.unpublished)) return `the publishable crate at ${shown(dir)} (its Cargo.toml [package] does not say publish = false)`;
    }
    if (!npmDecided && fs.existsSync(path.join(dir, "package.json"))) {
      npmDecided = true;
      let manifest = null;
      try { manifest = JSON.parse(fs.readFileSync(path.join(dir, "package.json"), "utf8").replace(/^\uFEFF/, "")); } catch { /* unreadable: publishable */ }
      if (manifest?.private !== true) return `the publishable package at ${shown(dir)} (its package.json is not "private": true)`;
    }
    if ((cargoDecided && npmDecided) || dir === root || path.dirname(dir) === dir) return null;
  }
}

function envTemplateViolations(relative, file, bytes, records, repoRoot) {
  const owner = publishableOwner(file, repoRoot);
  const encoding = notUtf8(bytes);
  const hits = encoding === null ? contentHits(bytes.toString("utf8"), TEMPLATE_ALL_SHAPES) : [];
  const refused = [];
  if (owner) refused.push(`${relative}: env template inside ${owner}; a publishable unit never carries one (refused by name, as at publish time and in the archive scan). Move it out of the unit, or mark the unit unpublished`);
  if (encoding) refused.push(`${relative}: env template ${encoding}, so it cannot be read as UTF-8 text; refused even when recorded. Save it as UTF-8`);
  if (hits.length) refused.push(`${relative}:${firstLine(hits)}: env template matches ${hitsText(hits)}; refused even when recorded. Replace the value with a placeholder`);
  if (refused.length) return refused;
  const sha256 = recordDigest(bytes);
  const record = records.get(relative);
  if (record?.kind === "env-template" && record.sha256 === sha256) return [];
  const line = recordLine(relative, sha256, "env-template");
  if (record?.kind === "env-template") return [`${relative}: env template changed since it was recorded (recorded sha256 ${record.sha256}, now ${sha256}); after reviewing the change, replace its record in ${SECRET_SCAN_RECORDS_FILE} with: ${line}`];
  return [`${relative}: env template (sha256 ${sha256}) is not recorded in ${SECRET_SCAN_RECORDS_FILE}; after reviewing that it holds only names and placeholders, add this record: ${line}`];
}

function fileViolations(relative, bytes, records) {
  const hits = contentHits(bytes.toString("utf8"), FILE_SHAPES);
  if (!hits.length) return [];
  const sha256 = recordDigest(bytes);
  const record = records.get(relative);
  if (record?.kind === "fixture" && record.sha256 === sha256) return [];
  const line = recordLine(relative, sha256, "fixture");
  const where = `${relative}:${firstLine(hits)}: content matches ${hitsText(hits)}`;
  if (record?.kind === "fixture") return [`${where}; its fixture record is out of date (recorded sha256 ${record.sha256}, now ${sha256}). After reviewing the change, replace its record in ${SECRET_SCAN_RECORDS_FILE} with: ${line}`];
  return [`${where}; sha256 ${sha256}. If this is a redaction or screening test vector and not a credential, review it and add this record to ${SECRET_SCAN_RECORDS_FILE}: ${line}`];
}

// `skip(absolutePath)`: a caller's exclusion (the gate's git-ignored paths of a live tree); a skipped directory is not descended.
function walkFiles(root, skip = null) {
  const files = [];
  const pending = [root];
  while (pending.length) {
    const current = pending.pop();
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      if (entry.isDirectory() && [".git", "target", "node_modules"].includes(entry.name)) continue;
      const absolute = path.join(current, entry.name);
      if (skip && skip(absolute)) continue;
      if (entry.isDirectory()) pending.push(absolute);
      else if (entry.isFile()) files.push(absolute);
    }
  }
  return files;
}

/**
 * Files under `crateDir` that must not be committed or packaged. Strict by default: bare relative paths. With `envTemplates: true`
 * (the repository gate) the reviewed records of `<repoRoot>/.rightkit/secret-scan-records.json` apply and each violation is a
 * `<repo-relative path>[:<line>]: <reason>` line; `repoRoot` (default `crateDir`) is the root those paths and the records are relative to.
 */
export function scanCrateForSecrets(crateDir, { envTemplates = false, repoRoot = crateDir, skip = null } = {}) {
  if (envTemplates) return scanRepositoryForSecrets(crateDir, repoRoot, skip);
  const violations = [];
  for (const file of walkFiles(crateDir, skip)) {
    const relative = path.relative(crateDir, file).replaceAll("\\", "/");
    if (FORBIDDEN_PACKAGE_PATH.test(relative)) {
      violations.push(relative);
      continue;
    }
    const text = fs.readFileSync(file).toString("utf8");
    if (SECRET_PATTERNS.some((pattern) => pattern.test(text))) violations.push(relative);
  }
  return [...new Set(violations)].sort();
}

function scanRepositoryForSecrets(dir, repoRoot, skip = null) {
  const { records = new Map(), problems = [] } = readSecretScanRecords(repoRoot);
  const violations = [...problems];
  for (const file of walkFiles(dir, skip)) {
    const inDir = path.relative(dir, file).replaceAll("\\", "/");
    const relative = path.relative(repoRoot, file).replaceAll("\\", "/");
    if (neverRecordable(inDir)) {
      violations.push(`${relative}: refused by name (an .env file, a key or certificate file, or build output); it is never committed and cannot be recorded`);
      continue;
    }
    let bytes;
    try { bytes = fs.readFileSync(file); } catch (e) { if (e.code === "ENOENT") continue; throw e; }
    violations.push(...(ENV_TEMPLATE.test(inDir) ? envTemplateViolations(relative, file, bytes, records, repoRoot) : fileViolations(relative, bytes, records)));
  }
  return [...new Set(violations)].sort();
}
