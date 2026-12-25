// EN2-EN7: Class A no-fake-data scanner (Step 1C). EN1, the ban on unit tests, was retired when the owner lifted it
// (orthic OD-44): each test sits at the lowest layer that can reproduce the bug.
// Named EN* to avoid colliding with GATE-CONTRACT §6 E1-E21. Planted failing
// cases live in enforcement.test.mjs. Step 1 ships the scanner and runs it two ways:
// the planted self-check (the scanner itself must detect every rule) and
// scanSnapshotEnforcement over the actual snapshot files, advisory in Step 1 and
// blocking at Step 3 (the `mode` parameter).
import fs from "node:fs";
import path from "node:path";

export const EN_RULES = Object.freeze([
  { id: "EN2", name: "exceptions only via the named exception file", fix: "remove the EN-EXCEPTION marker or the app's own exception entries; an exception is approved in RightKit" },
  { id: "EN3", name: "no mocks, fakes or stubs anywhere; no made-up data in app code or journeys", fix: "use the real module and real data; plain made-up data belongs only in unit and integration tests, and a mocked own module nowhere" },
  { id: "EN4", name: "zero-hit literals", fix: "remove the debugging-port literal" },
  { id: "EN5", name: "no unapproved switch inventory", fix: "remove the QA or test switch from shipped code" },
  { id: "EN6", name: "journey crates: eyes/hands only, no eval/command", fix: "drive the app as a person does: no eval, invoke, command order, seed or fixture" },
  { id: "EN7", name: "judge/acceptance files are not app-editable", fix: "restore the judge or acceptance file; it is changed in RightKit" },
]);
export const ENFORCEMENT_EXCEPTION_FILE = "enforcement-exceptions.json";
// EN2, EN4 and EN7 can never be excepted: the exception file itself, the zero-hit literals and the judge files are
// the boundary the exceptions are measured against.
export const EN_EXCEPTABLE = Object.freeze(["EN3", "EN5", "EN6"]);

// `seed_` only counts when it names seeded data (seed_users, seed_data, seed_rows ...); seed_ids, seed_32 and
// seed_attempts are traversal starts, key material and in-memory loads of real data, not fake data.
const FAKE = /(?:\bseed_(?:data|rows?|db|database|records?|users?|accounts?|history|items?|entries)\b|\b(?:mock_|fake_|Mock(?!ups?(?![a-z]))|Fake|Stub|dummy[_ ]?data|fixture))/;
// Tauri's headless test runtime is the toolkit's own: the code under test is real and nothing of ours is replaced, so these
// names are allowed in test code and nowhere else.
const TOOLKIT_TEST_RUNTIME = /\b(?:tauri::test::)?(?:mock_builder|mock_context|MockRuntime)\b/g;
const TEST_PATH = /\.test\.|(^|\/)(?:tests?|__tests__)\//;
const PLAIN_DATA = /\bseed_(?:data|rows?|db|database|records?|users?|accounts?|history|items?|entries)\b|dummy[_ ]?data|fixtures?/gi;
// A test that replaces one of the app's own modules (a relative or source-alias specifier) tests the replacement.
const OWN_MODULE_MOCK = /\b(?:vi|jest)\.(?:doMock|mock)\s*\(\s*["'`](?:\.|@\/|~\/|\$lib\/)/;
const ZERO_HIT = /remote-debugging-port|WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS/;
const SWITCH = /PULSE_QA_|RIGHTKIT_QA_|__RIGHTKIT_QA__|qa-native|test-mode/;
// ADR-0005 class S8 (owner-session options): RIGHTKIT_QA_HIDDEN and RIGHTKIT_QA_MUTE are the sanctioned launch
// options, not an unapproved switch. Who may read them is the release-switch scan's job (S8 source layer).
const S8_EXEMPT = /RIGHTKIT_QA_(?:HIDDEN|MUTE)\b/g;
// A journey crate drives the app like a person: no script evaluation, no invoke, no typed QA command order, no
// seeded data. The patterns name those call forms; Rust's `Command::new` (process spawning) and the plain word
// "command" in prose or identifiers are not them.
const JOURNEY_BAD = /(?<![\w])(?:eval|eval_with|invoke)\s*\(|\.command\s*\(|\bseed_\w+|\bseed\s*\(|\bfixtures?\b/;
const JUDGE = /(^|\/)(app-acceptance|acceptance-|judge(?!-receipts?\b)|GATE-CONTRACT)/; // judge-receipts.jsonl records an LLM grading a model run; it is not a gate judge file

// A negation names what is absent ("no fixture, mock or redirected folder", "minus its fixtures"); it is not fake data.
const NEGATED = /\b(?:no|without|minus|never|not|zero)\s+(?:(?:its|any|a|an|the|real|[\w-]+,)\s+)*(?:fixtures?|mocks?|fakes?|stubs?|seed(?:s|ed)?|dummy[_ ]?data|mock_\w+|fake_\w+)\b/gi;
// The gate's own secret-scan record schema requires the literal `"kind": "fixture"` (RECORD_KINDS).
const SECRET_RECORD_KIND = /"kind"\s*:\s*"fixture"/g;
// The fake-data linter must spell the words it bans: only its BANNED_* declarations and its banned-name regex literals.
const LINT_DEFINITION_FILE = /(^|\/)scripts\/lint\/no-fake-data\.mjs$/;
const LINT_BAN_LINE = /\bBANNED_[A-Z_]+\b|\/\^?\(\??(?:fixtures?|mocks?|fakes?|stubs?)[|?)]/;
const DOCS_DATA = /(^|\/)docs\/.+\.(?:json|ya?ml|toml)$/i; // documentation records ship no data and read no switch
const HISTORY_PROSE = /\b(?:dropped from|removed|deleted|gone|retired|no longer)\b/i; // a sentence recording that something was removed
const SWITCH_GUARD_FILE = /(^|\/)check-release-refuses-[\w-]+\.m?js$/; // the guard that proves a release carries no switch must name them
const SWITCH_GUARD_LINE = /^\s*\/[^/].*\/[a-z]*,?\s*$|^\s*["'][\w.-]+["'],?\s*$|Forbidden\w*\s*=|\bfail\(/;
const SLASH_COMMENT_EXT = /\.(?:rs|ts|tsx|js|jsx|mjs|cjs|swift|kt|kts|java)$/i;
const HASH_COMMENT_EXT = /\.(?:toml|py|sh|ps1|ya?ml)$/i;

// Remove comments (and JSON `_comment` fields) so the code rules judge code, not prose that records a deletion.
export function stripComments(p, text) {
  let t = String(text ?? "");
  if (/\.json$/i.test(p)) {
    try {
      const drop = (v) => typeof v === "string" ? (/\s/.test(v) && HISTORY_PROSE.test(v) ? "" : v) : Array.isArray(v) ? v.map(drop) : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).filter(([k]) => k !== "_comment").map(([k, x]) => [k, drop(x)])) : v;
      return JSON.stringify(drop(JSON.parse(t.replace(/^﻿/, ""))), null, 1);
    } catch { return t; }
  }
  const slash = SLASH_COMMENT_EXT.test(p), hash = HASH_COMMENT_EXT.test(p);
  if (!slash && !hash) return t;
  const rust = /\.rs$/i.test(p);
  if (/\.py$/i.test(p)) t = t.replace(/^[ \t]*[rRuU]?("""|''')[\s\S]*?\1/gm, ""); // line-start docstrings are prose
  let out = "", i = 0, quote = null;
  while (i < t.length) {
    const c = t[i], n = t[i + 1];
    if (quote) {
      out += c;
      if (c === "\\") { out += n ?? ""; i += 2; continue; }
      if (c === quote) quote = null;
      i++; continue;
    }
    if (c === '"' || (!rust && (c === "'" || (slash && c === "`")))) { quote = c; out += c; i++; continue; }
    if (slash && c === "/" && n === "/") { while (i < t.length && t[i] !== "\n") i++; continue; }
    if (slash && c === "/" && n === "*") { const e = t.indexOf("*/", i + 2); out += " "; i = e < 0 ? t.length : e + 2; continue; }
    if (hash && c === "#") { while (i < t.length && t[i] !== "\n") i++; continue; }
    out += c; i++;
  }
  return out;
}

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

// The skill documents Prana ships to its users: prose and data about tests and acceptance, in files the app's own tests never read. The names
// in them are not fake data, switches or judge files (prana, 23 December 2026). Code among them (py, jsx) is judged as anywhere else.
const SHIPPED_DOCUMENT = /^membrane\/skill-library\/.*\.(?:md|json|ya?ml|txt)$/;
const documentary = (finding) => !["EN2", "EN4"].includes(finding.id) && SHIPPED_DOCUMENT.test(norm(finding.path));
const excepted = (entries, finding) => entries.some((x) => x.rule === finding.id && (x.path.endsWith("/") ? norm(finding.path).startsWith(x.path) : norm(finding.path) === x.path));

export function scanEnforcement(files = [], { journeyCrates = new Set(), exceptionFile = ENFORCEMENT_EXCEPTION_FILE } = {}) {
  const fails = [];
  const isExceptionFile = (p) => norm(p).split("/").pop() === exceptionFile;
  const inJourney = (p) => [...journeyCrates].some((j) => p.includes(j));
  for (const f of files) {
    const p = String(f.path ?? ""), t = String(f.text ?? "");
    const code = stripComments(p, t);
    let fakeText = code.replace(NEGATED, " ");
    if (/(^|\/)secret-scan-records\.json$/.test(norm(p))) fakeText = fakeText.replace(SECRET_RECORD_KIND, " ");
    if (LINT_DEFINITION_FILE.test(norm(p))) fakeText = fakeText.split("\n").filter((l) => !LINT_BAN_LINE.test(l)).join("\n");
    // A TOML label/title/description is prose shown to a reader (a journey step's caption), not data the app loads.
    if (/\.toml$/i.test(p)) fakeText = fakeText.split("\n").map((l) => /^\s*(?:label|title|description|summary)\s*=/.test(l) ? l.replace(/\bfixtures?\b/gi, " ") : l).join("\n");
    if (DOCS_DATA.test(norm(p))) fakeText = ""; // documentation inventories name files and capabilities; they ship no data
    // Unit and integration tests may hold made-up plain data; a journey crate and shipped code may not. In Rust the
    // inline test module, from its `#[cfg(test)]` on, is test code.
    if (!inJourney(p)) {
      const inTest = (part) => {
        const own = /\btauri::test\b/.test(part) ? part.replace(TOOLKIT_TEST_RUNTIME, " ") : part;
        return own.replace(PLAIN_DATA, " ");
      };
      if (TEST_PATH.test(norm(p))) fakeText = inTest(fakeText);
      else if (/\.rs$/i.test(p)) {
        const at = fakeText.indexOf("#[cfg(test)]");
        if (at >= 0) fakeText = fakeText.slice(0, at) + inTest(fakeText.slice(at));
      }
    }
    if ((FAKE.test(fakeText) || OWN_MODULE_MOCK.test(fakeText)) && !isExceptionFile(p)) fails.push({ id: "EN3", path: p, detail: "mock, fake or stub, or made-up data outside a unit or integration test" });
    if (ZERO_HIT.test(t)) fails.push({ id: "EN4", path: p, detail: "zero-hit literal" });
    let switchText = code.replace(S8_EXEMPT, "");
    if (inJourney(p)) switchText = switchText.replace(/RIGHTKIT_QA_\w+/g, ""); // the journey runner reads rightkit-qa's own environment
    if (SWITCH_GUARD_FILE.test(norm(p))) switchText = switchText.split("\n").filter((l) => !SWITCH_GUARD_LINE.test(l)).join("\n");
    if (DOCS_DATA.test(norm(p))) switchText = "";
    if (SWITCH.test(switchText)) fails.push({ id: "EN5", path: p, detail: "unapproved QA/test switch" });
    if (inJourney(p) && JOURNEY_BAD.test(t.replace(NEGATED, " "))) fails.push({ id: "EN6", path: p, detail: "journey crate uses eval/invoke/command order/seed/fixture" });
    if (JUDGE.test(p) && f.appOwned) fails.push({ id: "EN7", path: p, detail: "app edits judge file" });
  }
  // EN2: an exception may only be declared in the exception file, and that file must parse and carry valid entries.
  const approved = [];
  for (const f of files) {
    const p = String(f.path ?? ""), t = String(f.text ?? "");
    if (isExceptionFile(p)) {
      const { entries, errors } = parseEnforcementExceptions(t);
      // An app cannot approve its own exceptions: in an app-owned snapshot they are reported and never applied.
      if (f.appOwned) { if (entries.length) fails.push({ id: "EN2", path: p, detail: `app-authored exceptions are not applied (${entries.length}); an exception is approved in RightKit, not in the app` }); }
      else approved.push(...entries);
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
  // A journey adapter crate need not be named -e2e: the app's journeys.toml declares it as an [[adapter]] whose
  // build names its manifest (`"--manifest-path", "hub/qa-e2e/Cargo.toml"`), and ci/gate.config.json qa.journeys may name another manifest.
  const manifests = new Set(files.filter((x) => /(^|\/)journeys\.toml$/.test(x)));
  try { const m = JSON.parse(String(readFile("ci/gate.config.json"))).qa?.journeys?.manifest; if (typeof m === "string" && files.includes(norm(m))) manifests.add(norm(m)); } catch { /* no config */ }
  for (const mf of manifests) {
    let text;
    try { text = String(readFile(mf)); } catch { continue; }
    for (const block of text.split(/^\s*\[\[adapter\]\]/m).slice(1)) {
      const body = block.split(/^\s*\[\[/m)[0];
      for (const m of body.matchAll(/"--manifest-path"\s*,\s*"([^"]+)\/Cargo\.toml"/g)) { const d = norm(m[1]).replace(/^\.\//, ""); if (d && d !== ".") out.add(`${d}/`); }
    }
  }
  return out;
}

/**
 * Scan the actual files of a snapshot with EN2-EN7 (the planted self-check proves the scanner; this proves the code).
 *   root            directory holding the snapshot files (the snapshot checkout / dataset path).
 *   files           optional repository-relative paths to scan (e.g. from `git ls-tree`); default: walk `root`.
 *   mode            "advisory" (Step 1: findings reported, never fail) or "blocking" (Step 3: any finding, or a
 *                   listed file that cannot be read, fails). Anything else throws.
 *   journeyCrates   Set of path prefixes (e.g. "crates/postright-e2e/"); default: detected from Cargo.toml names.
 *   appOwned        boolean or (path) => boolean: true when the snapshot's files are an app's own, so touching a
 *                   judge/acceptance file (EN7) is a finding. Default false.
 *   readFile        (relPath) => string|Buffer; default reads under `root`.
 * Returns { mode, ok, scanned, skipped, unreadable, findings, lines }. `ok` is false only in blocking mode with
 * findings or unreadable files. `lines` are ready-to-print "EN3 path: detail" strings.
 */
export function scanSnapshotEnforcement({
  root, files = null, mode = "advisory", journeyCrates = null,
  appOwned = false, exceptionFile = ENFORCEMENT_EXCEPTION_FILE, readFile = null, maxBytes = MAX_BYTES,
} = {}) {
  if (mode !== "advisory" && mode !== "blocking") throw new Error(`scanSnapshotEnforcement: mode must be "advisory" or "blocking" (got ${JSON.stringify(mode)})`);
  if (!readFile && !root) throw new Error("scanSnapshotEnforcement: root is required (or pass readFile and files)");
  const read = readFile ?? ((rel) => fs.readFileSync(path.join(root, ...rel.split("/"))));
  const list = (files ?? walk(root)).map(norm).filter((f) => f && !IGNORED_TREE.test(f) && !LOCKFILE.test(f));
  const isApp = typeof appOwned === "function" ? appOwned : () => appOwned === true;
  const crates = journeyCrates ?? detectJourneyCrates(list, read);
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
    if (bytes.includes(0)) { skipped.push(rel); continue; }
    if (bytes.length > maxBytes) {
      // Advisory runs skip a large file. A blocking run never does: large data files get the literal rule, large code is scanned whole.
      if (mode !== "blocking") { skipped.push(rel); continue; }
      if (/\.(?:json|ya?ml|toml)$/i.test(rel) && !path.posix.basename(rel).endsWith(exceptionFile)) {
        if (ZERO_HIT.test(bytes.toString("utf8"))) extra.push({ id: "EN4", path: rel, detail: "zero-hit literal" });
        skipped.push(rel);
        continue;
      }
    }
    scanFiles.push({ path: rel, text: bytes.toString("utf8"), appOwned: isApp(rel) });
  }
  const findings = [...scanEnforcement(scanFiles, { journeyCrates: crates, exceptionFile }), ...extra].filter((f) => !documentary(f));
  const lines = findings.map((f) => `${f.id} ${f.path}: ${f.detail}`);
  const ok = mode === "advisory" || (findings.length === 0 && unreadable.length === 0);
  return { mode, ok, scanned: scanFiles.length, skipped: skipped.length, unreadable, findings, lines };
}
