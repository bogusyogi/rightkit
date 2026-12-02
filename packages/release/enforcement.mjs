// EN1-EN7: Class A no-fake-data / no-unapproved-unit-test scanner (Step 1C).
// Named EN* to avoid colliding with GATE-CONTRACT §6 E1-E21. Planted failing
// cases live in enforcement.test.mjs. Step 1 ships the scanner and runs it two ways:
// the planted self-check (the scanner itself must detect every rule) and
// scanSnapshotEnforcement over the actual snapshot files, advisory in Step 1 and
// blocking at Step 3 (the `mode` parameter).
import fs from "node:fs";
import path from "node:path";
import { CONTROL_CRATE, OWNER_SESSION_LAUNCHERS, crateDirsNamed, stripOwnerSessionNames } from "./control-service.mjs";

export const EN_RULES = Object.freeze([
  { id: "EN1", name: "no unapproved unit tests outside journey crates" },
  { id: "EN2", name: "exceptions only via the named exception file" },
  { id: "EN3", name: "no mock/fake/seed data" },
  { id: "EN4", name: "zero-hit literals" },
  { id: "EN5", name: "no unapproved switch inventory" },
  { id: "EN6", name: "journey crates: eyes/hands only, no eval/command" },
  { id: "EN7", name: "judge/acceptance files are not app-editable" },
]);
export const ENFORCEMENT_EXCEPTION_FILE = "enforcement-exceptions.json";
// EN2, EN4 and EN7 can never be excepted: the exception file itself, the zero-hit literals and the judge files are
// the boundary the exceptions are measured against.
export const EN_EXCEPTABLE = Object.freeze(["EN1", "EN3", "EN5", "EN6"]);

const FAKE = /\b(seed_|mock_|fake_|Mock|Fake|Stub|dummy[_ ]?data|fixture)/;
const ZERO_HIT = /remote-debugging-port|WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS/;
const SWITCH = /PULSE_QA_|RIGHTKIT_QA_|__RIGHTKIT_QA__|qa-native|test-mode/;
// A journey crate drives the app like a person: no script evaluation, no invoke, no typed QA command order, no
// seeded data. The patterns name those call forms; Rust's `Command::new` (process spawning) and the plain word
// "command" in prose or identifiers are not them.
const JOURNEY_BAD = /(?<![\w])(?:eval|eval_with|invoke)\s*\(|\.command\s*\(|\bseed_\w+|\bseed\s*\(|\bfixtures?\b/;
const JUDGE = /(^|\/)(app-acceptance|acceptance-|judge|GATE-CONTRACT)/;

const norm = (s) => String(s ?? "").replaceAll("\\", "/");

// Parse the exception file. Returns { entries: valid [{ rule, path, reason }], errors: [string] }.
export function parseEnforcementExceptions(text) {
  const entries = [], errors = [];
  let doc;
  try { doc = JSON.parse(String(text ?? "").replace(/^﻿/, "")); } catch (e) { return { entries, errors: [`not valid JSON (${e.message})`] }; }
  if (!doc || typeof doc !== "object" || Array.isArray(doc)) return { entries, errors: ["must be a JSON object { version: 1, exceptions: [...] }"] };
  if (doc.version !== 1) errors.push("version must be 1");
  if (!Array.isArray(doc.exceptions)) return { entries, errors: [...errors, "exceptions must be an array"] };
  doc.exceptions.forEach((x, i) => {
    const at = `exceptions[${i}]`;
    if (!x || typeof x !== "object" || Array.isArray(x)) { errors.push(`${at} must be an object { rule, path, reason }`); return; }
    const bad = [];
    if (!EN_EXCEPTABLE.includes(x.rule)) bad.push(`rule must be one of ${EN_EXCEPTABLE.join(", ")} (${EN_RULES.some((r) => r.id === x.rule) ? `${x.rule} cannot be excepted` : "unknown rule"})`);
    if (typeof x.path !== "string" || !x.path.trim() || /[*?]/.test(x.path)) bad.push("path must be a repository-relative file path or a directory ending in / (no wildcards)");
    if (typeof x.reason !== "string" || !x.reason.trim()) bad.push("reason must be a non-empty string");
    if (bad.length) errors.push(`${at}: ${bad.join("; ")}`);
    else entries.push({ rule: x.rule, path: norm(x.path.trim()), reason: x.reason.trim() });
  });
  return { entries, errors };
}

const excepted = (entries, finding) => entries.some((x) => x.rule === finding.id && (x.path.endsWith("/") ? norm(finding.path).startsWith(x.path) : norm(finding.path) === x.path));

export function scanEnforcement(files = [], { journeyCrates = new Set(), ownerSessionCrates = new Set(), approvedTests = new Set(), exceptionFile = ENFORCEMENT_EXCEPTION_FILE } = {}) {
  const fails = [];
  const isExceptionFile = (p) => norm(p).split("/").pop() === exceptionFile;
  const inJourney = (p) => [...journeyCrates].some((j) => p.includes(j));
  const inOwnerSession = (p) => [...ownerSessionCrates].some((c) => norm(p).startsWith(c));
  for (const f of files) {
    const p = String(f.path ?? ""), t = String(f.text ?? "");
    const isTest = /(\.test\.|\/tests?\/|#\[test\]|#\[cfg\(test\)\])/.test(p + "\n" + t);
    if (isTest && !approvedTests.has(p) && !inJourney(p)) fails.push({ id: "EN1", path: p, detail: "unapproved unit test outside journey crates" });
    if (FAKE.test(t) && !isExceptionFile(p)) fails.push({ id: "EN3", path: p, detail: "mock/fake/seed data" });
    if (ZERO_HIT.test(t)) fails.push({ id: "EN4", path: p, detail: "zero-hit literal" });
    if (SWITCH.test(inOwnerSession(p) ? stripOwnerSessionNames(t) : t)) fails.push({ id: "EN5", path: p, detail: "unapproved QA/test switch" });
    if (inJourney(p) && JOURNEY_BAD.test(t)) fails.push({ id: "EN6", path: p, detail: "journey crate uses eval/invoke/command order/seed/fixture" });
    if (JUDGE.test(p) && f.appOwned) fails.push({ id: "EN7", path: p, detail: "app edits judge file" });
  }
  // EN2: an exception may only be declared in the exception file, and that file must parse and carry valid entries.
  const approved = [];
  for (const f of files) {
    const p = String(f.path ?? ""), t = String(f.text ?? "");
    if (isExceptionFile(p)) {
      const { entries, errors } = parseEnforcementExceptions(t);
      approved.push(...entries);
      for (const e of errors) fails.push({ id: "EN2", path: p, detail: `exception file invalid: ${e}` });
    } else if (/EN-EXCEPTION/.test(t)) fails.push({ id: "EN2", path: p, detail: "exception outside exception file" });
  }
  return fails.filter((x) => x.id === "EN2" || !excepted(approved, x));
}

// ---- actual snapshot scan ----------------------------------------------------------------------------------------
const SOURCE_EXT = /\.(?:rs|ts|tsx|js|jsx|mjs|cjs|json|toml|py|swift|kt|kts|java|sh|ps1|ya?ml)$/i;
const IGNORED_TREE = /(^|\/)(?:node_modules|target|dist|vendor|\.git|\.pnpm-store)\//;
const LOCKFILE = /(^|\/)(?:pnpm-lock\.yaml|package-lock\.json|Cargo\.lock|yarn\.lock)$/;
const MAX_BYTES = 1024 * 1024;

function walk(root) {
  const out = [];
  const visit = (rel) => {
    for (const d of fs.readdirSync(path.join(root, rel), { withFileTypes: true })) {
      const r = rel ? `${rel}/${d.name}` : d.name;
      if (d.isDirectory()) { if (!IGNORED_TREE.test(`${r}/`)) visit(r); } else if (d.isFile()) out.push(r);
    }
  };
  visit("");
  return out;
}

// Journey crates are the crates whose package name is e2e/journey(s): `postright-e2e`, `scraperight-ui-e2e`, `x-journeys`.
export function detectJourneyCrates(files, readFile) {
  const out = new Set();
  for (const f of files.filter((x) => /(^|\/)Cargo\.toml$/.test(x))) {
    const dir = f.includes("/") ? f.slice(0, f.lastIndexOf("/") + 1) : "";
    if (!dir) continue;
    let text;
    try { text = String(readFile(f)); } catch { continue; }
    const name = /\[package\][^\[]*?^\s*name\s*=\s*"([^"]+)"/ms.exec(text)?.[1];
    if (name && /(?:^|-)(?:e2e|journeys?)$/.test(name)) out.add(dir);
  }
  return out;
}

/**
 * Scan the actual files of a snapshot with EN1-EN7 (the planted self-check proves the scanner; this proves the code).
 *   root            directory holding the snapshot files (the snapshot checkout / dataset path).
 *   files           optional repository-relative paths to scan (e.g. from `git ls-tree`); default: walk `root`.
 *   mode            "advisory" (Step 1: findings reported, never fail) or "blocking" (Step 3: any finding, or a
 *                   listed file that cannot be read, fails). Anything else throws.
 *   journeyCrates   Set of path prefixes (e.g. "crates/postright-e2e/"); default: detected from Cargo.toml names.
 *   ownerSessionCrates Set of path prefixes of the crates that own the owner-session variables (rightkit-control reads
 *                   them, rightkit-qa sets them); EN5 ignores those names there and flags them everywhere else. Default:
 *                   detected by Cargo.toml name, and never inside an app-owned path (an app cannot name its own crate
 *                   rightkit-control to be exempt).
 *   approvedTests   Set of repository-relative test paths approved for EN1.
 *   appOwned        boolean or (path) => boolean: true when the snapshot's files are an app's own, so touching a
 *                   judge/acceptance file (EN7) is a finding. Default false.
 *   readFile        (relPath) => string|Buffer; default reads under `root`.
 * Returns { mode, ok, scanned, skipped, unreadable, findings, lines }. `ok` is false only in blocking mode with
 * findings or unreadable files. `lines` are ready-to-print "EN3 path: detail" strings.
 */
export function scanSnapshotEnforcement({
  root, files = null, mode = "advisory", journeyCrates = null, approvedTests = new Set(),
  ownerSessionCrates = null, appOwned = false, exceptionFile = ENFORCEMENT_EXCEPTION_FILE, readFile = null, maxBytes = MAX_BYTES,
} = {}) {
  if (mode !== "advisory" && mode !== "blocking") throw new Error(`scanSnapshotEnforcement: mode must be "advisory" or "blocking" (got ${JSON.stringify(mode)})`);
  if (!readFile && !root) throw new Error("scanSnapshotEnforcement: root is required (or pass readFile and files)");
  const read = readFile ?? ((rel) => fs.readFileSync(path.join(root, ...rel.split("/"))));
  const list = (files ?? walk(root)).map(norm).filter((f) => f && !IGNORED_TREE.test(f) && !LOCKFILE.test(f));
  const isApp = typeof appOwned === "function" ? appOwned : () => appOwned === true;
  const crates = journeyCrates ?? detectJourneyCrates(list, read);
  const ownerCrates = ownerSessionCrates ?? new Set([...crateDirsNamed(list, read, [CONTROL_CRATE, ...OWNER_SESSION_LAUNCHERS])].filter((dir) => !isApp(dir)));
  const scanFiles = [], skipped = [], unreadable = [], extra = [];
  for (const rel of list) {
    if (!SOURCE_EXT.test(rel) && !path.posix.basename(rel).endsWith(exceptionFile)) {
      // Not source: only the judge-file rule is path based.
      if (JUDGE.test(rel) && isApp(rel)) extra.push({ id: "EN7", path: rel, detail: "app edits judge file" });
      skipped.push(rel);
      continue;
    }
    let buf;
    try { buf = read(rel); } catch (e) { unreadable.push(`${rel} (${e.code ?? e.message})`); continue; }
    const bytes = Buffer.isBuffer(buf) ? buf : Buffer.from(String(buf));
    if (bytes.length > maxBytes || bytes.includes(0)) { skipped.push(rel); continue; }
    scanFiles.push({ path: rel, text: bytes.toString("utf8"), appOwned: isApp(rel) });
  }
  const findings = [...scanEnforcement(scanFiles, { journeyCrates: crates, ownerSessionCrates: ownerCrates, approvedTests, exceptionFile }), ...extra];
  const lines = findings.map((f) => `${f.id} ${f.path}: ${f.detail}`);
  const ok = mode === "advisory" || (findings.length === 0 && unreadable.length === 0);
  return { mode, ok, scanned: scanFiles.length, skipped: skipped.length, unreadable, findings, lines };
}
