#!/usr/bin/env node
// Secret scan: `repositorySecrets` reads every tracked file (preflight rule secret-scan); run as a command it reads the crates and npm packages a push touches (job `hygiene` of .github/workflows/ci.yml).
// 
// key and token patterns in any text file, and files that must never ship (.env, *.pem, *.p8, *.p12, *.key,
// target/, node_modules/). Usage:
//   node scripts/ci/secret-scan.mjs --crates "<crate names>" --dirs "<package dirs>"
// A reviewed file is admitted by a "fixture" record of its path and content sha256 in .rightkit/secret-scan-records.json,
// so the record ends when the file changes; a file refused by name is never admitted.
// Exits 1 when any directory has a violation or the records file is invalid, 2 on a bad argument. It reads files only.
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

function cargoManifestState(text) {
  let table = "";
  let hasPackage = false;
  let unpublished = false;
  for (const line of String(text).split(/\r?\n/)) {
    const header = /^\s*\[\[?([^\]]+)\]\]?\s*(?:#.*)?$/.exec(line);
    if (header) {
      table = header[1].trim();
      if (table === "package") hasPackage = true;
      continue;
    }
    if (table === "package" && /^\s*publish\s*=\s*(?:false\b|\[\s*\])/.test(line)) unpublished = true;
  }
  return { hasPackage, unpublished };
}

export const FORBIDDEN_PACKAGE_PATH = /(^|\/)(?:\.env(?:\.[^/]*)?|target(?:\/.*)?|node_modules(?:\/.*)?|[^/]+\.(?:p8|p12|pem|key))$/i;
// Between the header and the body: blank lines and armor headers (PGP "Version:", PEM "Proc-Type:" / "DEK-Info:").
export const PEM_PRIVATE_KEY = /-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----(?:\r?\n|(?:\\r)?\\n)(?:(?:[A-Za-z][A-Za-z0-9-]*:(?:(?!\\[rn])[^\r\n])*)?(?:\r?\n|(?:\\r)?\\n)){0,16}[A-Za-z0-9+/=]{40,}/;
export const SECRET_PATTERNS = [
  PEM_PRIVATE_KEY,
  /\bAKIA[0-9A-Z]{16}\b/,
  /\bgh[pousr]_[A-Za-z0-9_]{20,}\b/,
  /\bnpm_[A-Za-z0-9]{30,}\b/,
];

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

export function readSecretScanRecords(repoRoot) {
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
      try { state = cargoManifestState(fs.readFileSync(path.join(dir, "Cargo.toml"), "utf8")); } catch {  }
      if (state === null || (state.hasPackage && !state.unpublished)) return `the publishable crate at ${shown(dir)} (its Cargo.toml [package] does not say publish = false)`;
    }
    if (!npmDecided && fs.existsSync(path.join(dir, "package.json"))) {
      npmDecided = true;
      let manifest = null;
      try { manifest = JSON.parse(fs.readFileSync(path.join(dir, "package.json"), "utf8").replace(/^\uFEFF/, "")); } catch {  }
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

// A reviewed fixture record admits one file at one content digest; any change to the file ends it.
export function matchesFixtureRecord(records, relative, bytes) {
  const record = records.get(relative);
  return record?.kind === "fixture" && record.sha256 === recordDigest(bytes);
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

/** Every secret in the given files of a repository, each with its place and how to answer it. `files` are tracked paths. */
export function repositorySecrets(root, files) {
  const { records = new Map(), problems = [] } = readSecretScanRecords(root);
  const violations = [...problems];
  for (const relative of files) {
    if (/(?:^|\/)(?:target|node_modules)\//.test(relative)) continue;
    if (neverRecordable(relative)) {
      violations.push(`${relative}: refused by name (an .env file, or a key or certificate file); it is never committed and cannot be recorded`);
      continue;
    }
    const file = path.join(root, relative);
    let bytes;
    try { bytes = fs.readFileSync(file); } catch (error) { if (["ENOENT", "EISDIR"].includes(error.code)) continue; throw error; }
    violations.push(...(ENV_TEMPLATE.test(relative) ? envTemplateViolations(relative, file, bytes, records, root) : fileViolations(relative, bytes, records)));
  }
  return violations.sort();
}

/** The files of one crate or package folder that hold a secret or may never ship. */
export function scanCrateForSecrets(crateDir) {
  const violations = [];
  const pending = [crateDir];
  while (pending.length) {
    const current = pending.pop();
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      if (entry.isDirectory() && [".git", "target", "node_modules"].includes(entry.name)) continue;
      const file = path.join(current, entry.name);
      if (entry.isDirectory()) { pending.push(file); continue; }
      if (!entry.isFile()) continue;
      const relative = path.relative(crateDir, file).replaceAll("\\", "/");
      if (FORBIDDEN_PACKAGE_PATH.test(relative) || SECRET_PATTERNS.some((pattern) => pattern.test(fs.readFileSync(file, "utf8")))) violations.push(relative);
    }
  }
  return violations.sort();
}

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const argOf = (flag) => { const i = process.argv.indexOf(flag); return i > 0 ? process.argv[i + 1] : ""; };
const list = (flag) => argOf(flag).split(/\s+/).filter(Boolean);

/** Directories to scan, as repo-relative paths; a name or directory that could leave the repository is refused. */
export function scanTargets(crates, dirs) {
  const targets = [];
  for (const name of crates) {
    if (!/^[a-z0-9][a-z0-9_-]*$/.test(name)) throw new Error(`refusing crate name ${JSON.stringify(name)}`);
    targets.push(`crates/${name}`);
  }
  for (const dir of dirs) {
    if (!/^packages\/[a-z0-9][a-z0-9._-]*$/.test(dir)) throw new Error(`refusing package directory ${JSON.stringify(dir)}`);
    targets.push(dir);
  }
  return [...new Set(targets)];
}

/** The violations of one scanned directory that no fixture record admits. */
export async function unrecordedViolations(root, target, violations, records) {
  return violations.filter((file) => FORBIDDEN_PACKAGE_PATH.test(file) || !matchesFixtureRecord(records, `${target}/${file}`, fs.readFileSync(path.join(root, target, file))));
}

async function main() {
  let targets;
  try { targets = scanTargets(list("--crates"), list("--dirs")); } catch (error) { console.error(`secret-scan: ${error.message}`); process.exit(2); }
  const { records = new Map(), problems = [] } = readSecretScanRecords(ROOT);
  const failures = [...problems];
  for (const problem of problems) console.log(`FAIL ${problem}`);
  let scanned = 0;
  for (const target of targets) {
    const dir = path.join(ROOT, target);
    if (!fs.existsSync(dir)) { failures.push(`${target}: directory not found`); console.log(`FAIL ${target}: directory not found`); continue; }
    scanned += 1;
    const violations = await unrecordedViolations(ROOT, target, scanCrateForSecrets(dir), records);
    console.log(`${violations.length ? "FAIL" : "ok  "} ${target}${violations.length ? `: ${violations.join(", ")}` : ""}`);
    if (violations.length) failures.push(`${target}: ${violations.join(", ")}`);
  }
  console.log(`secret-scan: ${scanned} director${scanned === 1 ? "y" : "ies"} scanned, ${failures.length} with violations`);
  process.exit(failures.length ? 1 : 0);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await main();
