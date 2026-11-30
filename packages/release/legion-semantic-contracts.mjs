import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";

const GIT_LOCATION = /^GIT_(?:DIR|WORK_TREE|INDEX_FILE|COMMON_DIR|PREFIX|OBJECT_DIRECTORY|ALTERNATE_OBJECT_DIRECTORIES|NAMESPACE)$/i;
const gitEnv = () => Object.fromEntries(Object.entries(process.env).filter(([key]) => !GIT_LOCATION.test(key)));
function git(repo, args, { input } = {}) {
  const r = spawnSync("git", ["-c", "core.quotepath=off", ...args], { cwd: repo, env: gitEnv(), encoding: "utf8", input, maxBuffer: 256 * 1024 * 1024 });
  return { ok: !r.error && r.status === 0, out: String(r.stdout ?? ""), err: r.error?.message ?? String(r.stderr ?? "").trim() };
}

const readBytes = (root, rel) => { try { return fs.readFileSync(path.join(root, rel)); } catch { return null; } };
const isFile = (root, rel) => { try { return fs.statSync(path.join(root, rel)).isFile(); } catch { return false; } };
export function decodeText(bytes) {
  if (bytes === null || bytes.includes(0)) return null;
  try { return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes); } catch { return null; }
}
const readText = (root, rel) => decodeText(readBytes(root, rel));

export const ANCHORS = Object.freeze({
  "legion-schema-projection": ["engine/bins/legion-dev/src/generators/schemas.rs", "scripts/generate-schemas.mjs"],
  "legion-legacy-tokens": ["engine/bins/legion-dev/src/checks/canonical_names.rs", "src/config/naming-legacy-allowlist.json"],
  "legion-retirement-ledger": ["engine/bins/legion-dev/src/checks/retirements.rs", "docs/provenance/retirements.md"],
  "legion-authority-body": ["engine/bins/legion-dev/src/checks/authority_parity.rs", "src/roster/alchemist.md"],
});
const applies = (id, files) => ANCHORS[id].some((anchor) => files.has(anchor));

export const SCHEMA_PROJECTIONS = Object.freeze([
  Object.freeze({
    producer: "engine/bins/legion-dev/src/generators/schemas.rs",
    targets: ["src/schemas/provider-result-v1.schema.json", "src/schemas/security-verdict-v1.schema.json", "src/schemas/platform/web-actor-fixture-v1.schema.json"],
    enumSource: "engine/crates/legion-contracts/src/enums.rs",
    enums: [
      { target: "src/schemas/provider-result-v1.schema.json", pointer: "/properties/status/enum", constant: "PROVIDER_STATUS" },
      { target: "src/schemas/security-verdict-v1.schema.json", pointer: "/properties/evidenceStrength/enum", constant: "EVIDENCE_STRENGTH" },
      { target: "src/schemas/security-verdict-v1.schema.json", pointer: "/properties/verdict/enum", constant: "SECURITY_VERDICTS" },
    ],
  }),
  Object.freeze({
    producer: "scripts/generate-schemas.mjs",
    targets: ["schemas/provider-result-v1.schema.json", "schemas/security-verdict-v1.schema.json", "schemas/platform/web-actor-fixture-v1.schema.json"],
    enumSource: null,
    enums: [],
  }),
]);

export function rustStrList(source, name) {
  const head = new RegExp(`(?:^|\\n)[ \\t]*pub(?:\\([^)\\n]*\\))?[ \\t]+const[ \\t]+${name}[ \\t]*:[ \\t]*&(?:'static[ \\t]+)?\\[[ \\t]*&(?:'static[ \\t]+)?str[ \\t]*\\][ \\t]*=[ \\t\\n]*&\\[`, "g");
  const starts = [...source.matchAll(head)].map((m) => m.index + m[0].length);
  if (starts.length !== 1) return { problem: starts.length ? `declares ${name} ${starts.length} times` : `declares no \`pub const ${name}: &[&str] = &[...]\`` };
  const token = /\s+|\/\/[^\n]*|"((?:[^"\\\n]|\\["\\nt])*)"|,|\]/y;
  token.lastIndex = starts[0];
  const values = [];
  for (;;) {
    const at = token.lastIndex;
    const m = token.exec(source);
    if (!m || m.index !== at) return { problem: `${name} is not a plain list of string literals (at offset ${at})` };
    if (m[0] === "]") return { values };
    if (m[1] !== undefined) values.push(m[1].replace(/\\(["\\nt])/g, (_, c) => ({ n: "\n", t: "\t" })[c] ?? c));
  }
}

const pointerGet = (value, pointer) => pointer.split("/").slice(1).map((part) => part.replace(/~1/g, "/").replace(/~0/g, "~"))
  .reduce((node, key) => (node !== null && typeof node === "object" && Object.hasOwn(node, key) ? node[key] : undefined), value);

function attributesOf(repo, commit, rels) {
  const objects = git(repo, ["rev-parse", "--path-format=absolute", "--git-path", "objects"]);
  if (!objects.ok) throw new Error(`cannot locate the object store: ${objects.err}`);
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "rk-attr-"));
  try {
    const env = { ...gitEnv(), HOME: scratch, XDG_CONFIG_HOME: scratch, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: path.join(scratch, "no-global-config"), GIT_ATTR_NOSYSTEM: "1", GIT_ALTERNATE_OBJECT_DIRECTORIES: objects.out.trim() };
    const run = (args, input) => {
      const r = spawnSync("git", args, { cwd: scratch, env, encoding: "utf8", input, maxBuffer: 64 * 1024 * 1024 });
      if (r.error || r.status !== 0) throw new Error(`git ${args[0]} failed: ${r.error?.message ?? String(r.stderr).trim()}`);
      return String(r.stdout);
    };
    run(["init", "-q"]);
    const fields = run(["check-attr", "--source", commit, "-z", "--stdin", "text", "eol"], rels.join("\0")).split("\0");
    const seen = new Map();
    for (let i = 0; i + 2 < fields.length; i += 3) seen.set(fields[i], { ...seen.get(fields[i]), [fields[i + 1]]: fields[i + 2] });
    return seen;
  } finally { fs.rmSync(scratch, { recursive: true, force: true }); }
}

export function legionSchemaProjection({ root, commit, files, repo = process.cwd() }) {
  const tracked = new Set(files ?? []);
  if (!applies("legion-schema-projection", tracked)) return [];
  const out = [];
  for (const projection of SCHEMA_PROJECTIONS) {
    if (!tracked.has(projection.producer)) continue;
    const present = projection.targets.filter((t) => tracked.has(t));
    for (const target of projection.targets.filter((t) => !tracked.has(t))) {
      out.push({ file: target, subject: "missing", problem: `${target} is missing: ${projection.producer} generates it and its --check reads it`, fix: `regenerate it with Legion's schema generator and commit it` });
    }
    if (present.length && !commit) throw new Error("no checked commit or tree to read .gitattributes from");
    const attrs = present.length ? attributesOf(repo, commit, present) : new Map();
    for (const target of present) {
      const { text = "unspecified", eol = "unspecified" } = attrs.get(target) ?? {};
      if (text === "unset" || eol === "lf") continue;
      out.push({
        file: target, subject: "eol",
        problem: `${target} is byte-compared by ${projection.producer} --check but not pinned against line-ending conversion (text: ${text}, eol: ${eol}): a Windows checkout with core.autocrlf writes it as CRLF and the check reports "SCHEMA DRIFT: ${target} is not up to date with the code-owned enums" though nothing drifted`,
        fix: `pin it in .gitattributes: \`* -text\` (Legion's choice) or \`${target} -text\` / \`eol=lf\``,
      });
    }
    if (!projection.enumSource || !projection.enums.length) continue;
    const source = tracked.has(projection.enumSource) ? readText(root, projection.enumSource) : null;
    if (source === null) {
      out.push({ file: projection.enumSource, subject: "missing", problem: `${projection.enumSource} is missing or not UTF-8 text: the code-owned enums ${projection.enums.map((e) => e.constant).join(", ")} of ${projection.producer} cannot be read`, fix: "restore it, or retire the projection in Legion and in RightKit's contract together" });
      continue;
    }
    for (const { target, pointer, constant } of projection.enums) {
      if (!present.includes(target)) continue;
      const list = rustStrList(source, constant);
      if (list.problem) { out.push({ file: projection.enumSource, subject: `enum:${constant}`, problem: `${projection.enumSource}: ${list.problem}; the projection into ${target}${pointer} cannot be checked`, fix: `keep ${constant} a literal \`&[&str]\` list` }); continue; }
      let schema;
      try { schema = JSON.parse(readText(root, target) ?? ""); } catch (error) { out.push({ file: target, subject: "json", problem: `${target} is not JSON (${error.message})`, fix: "regenerate it" }); continue; }
      const actual = pointerGet(schema, pointer);
      if (JSON.stringify(actual) === JSON.stringify(list.values)) continue;
      out.push({
        file: target, subject: `enum:${pointer}`,
        problem: `${target}${pointer} is ${JSON.stringify(actual)} but ${projection.enumSource} ${constant} is ${JSON.stringify(list.values)}: the schema is not the projection of its code-owned enum`,
        fix: `regenerate the schemas with Legion's generator (generate-schemas) and commit them with the enum change`,
      });
    }
  }
  return out;
}

export const LEGACY_TOKENS = Object.freeze(["seer", "nemesis", "forge", "sentinel", "sorcerer"]);
export const LEGACY_SKIP_PREFIXES = Object.freeze([
  ".git/", ".agent/", ".audit/", ".cache/", "docs/foundation/", "node_modules/",
  "qualification/provider-accuracy/logs/", "qualification/provider-accuracy/evidence/", "qualification/provider-accuracy/records/*/evidence/",
]);
export const LEGACY_ALLOWLIST = "src/config/naming-legacy-allowlist.json";
const ACTIVE_SOURCE = /\.(?:cjs|js|json|jsx|md|mjs|py|sh|toml|ts|tsx|ya?ml)$/i;

export function legacySkipped(rel) {
  const p = `${rel}/`;
  return LEGACY_SKIP_PREFIXES.some((prefix) => {
    const star = prefix.indexOf("*/");
    if (star < 0) return p.startsWith(prefix);
    const parent = prefix.slice(0, star), child = prefix.slice(star + 2);
    if (!p.startsWith(parent)) return false;
    const rest = p.slice(parent.length), slash = rest.indexOf("/");
    return slash > 0 && rest.slice(slash + 1).startsWith(child);
  });
}

const isAlnum = (b) => (b >= 48 && b <= 57) || (b >= 65 && b <= 90) || (b >= 97 && b <= 122);
export function tokenLinesAll(text, tokens = LEGACY_TOKENS) {
  const found = Object.fromEntries(tokens.map((t) => [t, []]));
  const folded = text.toLowerCase();
  const wanted = tokens.filter((t) => folded.includes(t.toLowerCase()));
  if (!wanted.length) return found;
  const bytes = Buffer.from(text, "utf8");
  const lower = new Uint8Array(bytes.length);
  for (let i = 0; i < bytes.length; i++) { const b = bytes[i]; lower[i] = b >= 65 && b <= 90 ? b + 32 : b; }
  const low = Buffer.from(lower.buffer, lower.byteOffset, lower.length);
  for (const token of wanted) {
    const needle = Buffer.from(token.toLowerCase(), "utf8");
    let line = 1, counted = 0;
    for (let at = low.indexOf(needle, 0); at >= 0; at = low.indexOf(needle, at + 1)) {
      const end = at + needle.length;
      if ((at === 0 || !isAlnum(bytes[at - 1])) && (end >= bytes.length || !isAlnum(bytes[end]))) {
        for (; counted < at; counted++) if (bytes[counted] === 10) line++;
        found[token].push(line);
      }
    }
  }
  return found;
}
export const tokenLines = (text, token) => tokenLinesAll(text, [token])[token];

const ruleTargets = (rule, rel) => (typeof rule.path === "string" && rule.path === rel) || (typeof rule.pathPrefix === "string" && rel.startsWith(rule.pathPrefix));
const matchingRule = (rules, rel, token) => rules.find((rule) => rule && typeof rule === "object" && ruleTargets(rule, rel) && Array.isArray(rule.tokens) && rule.tokens.includes(token));
const legacyFinding = (rel, line, token, reason, key) => ({
  file: rel, subject: `${token ?? "-"}:${key}`,
  problem: `${rel}${line ? `:${line}` : ""}: ${reason}${token ? ` (${token})` : ""}`,
  fix: `classify it in ${LEGACY_ALLOWLIST} (path, tokens, exact occurrences, class, reason) or rename the occurrence`,
});

export function legionLegacyTokens({ root, files }) {
  const tracked = new Set(files ?? []);
  if (!applies("legion-legacy-tokens", tracked)) return [];
  let allowlist;
  try { allowlist = JSON.parse(readText(root, LEGACY_ALLOWLIST) ?? ""); }
  catch (error) { return [{ file: LEGACY_ALLOWLIST, subject: "ledger", problem: `${LEGACY_ALLOWLIST} is missing or not JSON (${error.message}): the legacy-token ledger cannot be read`, fix: "restore the ledger; Legion's canonical-names check fails without it too" }]; }
  const rules = Array.isArray(allowlist?.rules) ? allowlist.rules : [];
  const scanned = [...tracked].filter((rel) => !legacySkipped(rel) && isFile(root, rel)).sort();
  const seen = new Map(scanned.map((rel) => {
    const text = readText(root, rel);
    return [rel, { name: tokenLinesAll(rel), text: text === null ? null : tokenLinesAll(text) }];
  }));
  const ledger = [];
  rules.forEach((rule, index) => {
    const at = `${LEGACY_ALLOWLIST}#rules[${index}]`;
    const target = typeof rule?.path === "string" ? rule.path : typeof rule?.pathPrefix === "string" ? rule.pathPrefix : null;
    const shaped = target !== null && Array.isArray(rule.tokens) && rule.tokens.length && typeof rule.class === "string" && typeof rule.reason === "string";
    if (!shaped) { ledger.push({ ...legacyFinding(at, null, null, "legacy allowlist rule lacks target, tokens, class, or reason", "shape"), file: LEGACY_ALLOWLIST, subject: `rules[${index}]:shape` }); return; }
    const candidates = scanned.filter((rel) => ruleTargets(rule, rel));
    if (!candidates.length) { ledger.push({ ...legacyFinding(target, null, null, "legacy allowlist target does not exist or matches no files", "no-target"), file: LEGACY_ALLOWLIST, subject: `${target}:no-target` }); return; }
    for (const token of rule.tokens) {
      if (typeof token !== "string") continue;
      if (!LEGACY_TOKENS.includes(token)) { ledger.push({ ...legacyFinding(at, null, token, "legacy allowlist names unknown token", "unknown-token"), file: LEGACY_ALLOWLIST, subject: `rules[${index}]:${token}:unknown-token` }); continue; }
      const observed = candidates.reduce((sum, rel) => sum + seen.get(rel).name[token].length + (seen.get(rel).text?.[token].length ?? 0), 0);
      if (!observed) ledger.push({ ...legacyFinding(target, null, token, "legacy allowlist token exemption is unused", "unused"), file: LEGACY_ALLOWLIST, subject: `${target}:${token}:unused` });
    }
  });
  const out = [];
  for (const rel of scanned) {
    const { name, text } = seen.get(rel);
    for (const token of LEGACY_TOKENS) if (name[token].length && !matchingRule(rules, rel, token)) out.push(legacyFinding(rel, null, token, "unclassified legacy filename", "filename"));
    if (text === null) { if (ACTIVE_SOURCE.test(rel)) out.push(legacyFinding(rel, null, null, "active source cannot be decoded for naming scan", "decode")); continue; }
    for (const token of LEGACY_TOKENS) {
      const lines = text[token];
      const rule = matchingRule(rules, rel, token);
      if (!lines.length && !rule) continue;
      const exact = rule?.occurrences && Number.isInteger(rule.occurrences[token]) ? rule.occurrences[token] : null;
      if (lines.length && !rule) out.push(legacyFinding(rel, lines[0], token, "unclassified legacy token", "unclassified"));
      else if (lines.length && typeof rule.path === "string" && rule.class !== "R5" && exact === null) out.push(legacyFinding(rel, lines[0], token, "active exact-path allowlist lacks occurrence count", "no-count"));
      else if (exact !== null && lines.length !== exact) out.push(legacyFinding(rel, lines[0] ?? null, token, `legacy token occurrence count differs: expected ${exact}, found ${lines.length}`, "count"));
    }
  }
  return [...ledger, ...out];
}

export const RETIREMENT_BASELINE = "c1d80c9d190e0f45dfd630d4d65e8bed748381ce";
export const RETIREMENT_LEDGER = "docs/provenance/retirements.md";
const RETIREMENT_EXEMPT = Object.freeze(["skills/manifests/"]);

export function onLedgerSurface(rel) {
  if (RETIREMENT_EXEMPT.some((p) => rel.startsWith(p))) return false;
  return /^(?:skills\/|scripts\/|hooks\/|doctrine\/|docs\/agent-rules)/.test(rel) || /^engine\/bins\/[^/]+\/src\/commands\//.test(rel);
}

export function ledgerEntries(text) {
  const entries = [];
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (!line.startsWith("|")) continue;
    const cell = line.split("|")[1];
    if (cell === undefined) continue;
    for (const m of cell.matchAll(/`([^`]+)`/g)) {
      const entry = m[1].trim().replace(/^(?:\.\/)+/, "");
      if (entry) entries.push(entry);
    }
  }
  return entries;
}

const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\/-]/g, "\\$&");
export function ledgerGlob(pattern, rel) {
  let re = "^";
  for (let i = 0; i < pattern.length;) {
    if (pattern[i] === "*") { if (pattern[i + 1] === "*") { re += ".*"; i += 2; } else { re += "[^/]*"; i += 1; } }
    else re += escapeRe(pattern[i++]);
  }
  return new RegExp(`${re}(?:/.*)?$`, "s").test(rel);
}
export const ledgerCovers = (rel, entries) => entries.some((entry) => {
  if (entry.includes("*")) return ledgerGlob(entry, rel);
  const e = entry.replace(/\/+$/, "");
  return rel === e || rel.startsWith(`${e}/`);
});

export const retirementLedgerFor = (baseline) => ({ root, commit, files, repo }) => legionRetirementLedger({ root, commit, files, repo, baseline });

export function legionRetirementLedger({ root, commit, files, repo = process.cwd(), baseline = RETIREMENT_BASELINE }) {
  const tracked = new Set(files ?? []);
  if (!applies("legion-retirement-ledger", tracked)) return [];
  const shown = String(baseline).slice(0, 8);
  const unverified = (why) => [{ file: RETIREMENT_LEDGER, subject: "history", problem: `cannot enumerate files deleted since ${shown}: ${why}; a ledger that is not checked is not clean`, fix: `check with full history (actions/checkout fetch-depth: 0, or git fetch --unshallow)` }];
  const shallow = git(repo, ["rev-parse", "--is-shallow-repository"]);
  if (!shallow.ok) return unverified(`not a git repository (${shallow.err})`);
  if (shallow.out.trim() !== "false") return unverified("the clone is shallow");
  if (!/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/.test(String(baseline))) return unverified(`the baseline ${baseline} is not a full object id`);
  if (git(repo, ["cat-file", "-t", baseline]).out.trim() !== "commit") return unverified(`${baseline} is not a commit here`);
  const base = { out: baseline };
  const isCommit = commit && git(repo, ["cat-file", "-t", commit]).out.trim() === "commit";
  const end = isCommit ? commit : "HEAD";
  if (!git(repo, ["merge-base", "--is-ancestor", base.out.trim(), end]).ok) return unverified(`${baseline} is not an ancestor of ${end === "HEAD" ? "HEAD" : end.slice(0, 12)}`);
  const log = git(repo, ["log", "-M", "--diff-filter=D", "--name-only", "--format=", `${base.out.trim()}..${end}`]);
  if (!log.ok) throw new Error(`git log failed: ${log.err}`);
  let names = log.out;
  if (!isCommit && commit) {
    const diff = git(repo, ["diff", "-M", "--diff-filter=D", "--name-only", "HEAD", commit]);
    if (!diff.ok) throw new Error(`git diff failed: ${diff.err}`);
    names += `\n${diff.out}`;
  }
  const dirs = new Set();
  for (const rel of tracked) for (let i = rel.indexOf("/"); i > 0; i = rel.indexOf("/", i + 1)) dirs.add(rel.slice(0, i));
  const exists = (rel) => tracked.has(rel) || dirs.has(rel);
  const deleted = [...new Set(names.split("\n").map((l) => l.trim()).filter((l) => l && onLedgerSurface(l) && !exists(l)))].sort();
  if (!deleted.length) return [];
  const ledger = tracked.has(RETIREMENT_LEDGER) ? readText(root, RETIREMENT_LEDGER) : null;
  if (ledger === null) return [{ file: RETIREMENT_LEDGER, subject: "ledger", problem: `${RETIREMENT_LEDGER} is missing or not UTF-8 text, and ${deleted.length} path(s) were deleted since ${shown}`, fix: "restore the ledger" }];
  const entries = ledgerEntries(ledger);
  return deleted.filter((rel) => !ledgerCovers(rel, entries)).map((rel) => ({
    file: rel, subject: "row",
    problem: `${rel}: deleted since ${shown} with no row in ${RETIREMENT_LEDGER}`,
    fix: `add a row whose first column names the path, a parent directory or a glob that matches it, with its successor or why it was dropped`,
  }));
}

export const AUTHORITY_CARDS = Object.freeze([["sage", "sage"], ["alchemist", "alchemist"], ["oracle", "oracle"], ["sentry", "sentry"], ["alchemist-specialist", "alchemist"]]);
const AUTHORITY_VARIANTS = Object.freeze({ "alchemist-specialist": "alchemist" });

export const bodyAfterFrontmatter = (text) => text.replace(/^---\r?\n[\s\S]*?\r?\n---\r?\n/, "").replace(/\r\n/g, "\n").trim();

export function legionAuthorityBody({ root, files }) {
  const tracked = new Set(files ?? []);
  if (!applies("legion-authority-body", tracked)) return [];
  const out = [];
  const need = (rel) => {
    const text = tracked.has(rel) ? readText(root, rel) : null;
    if (text === null) out.push({ file: rel, subject: "missing", problem: `${rel} is missing or not UTF-8 text; the authority cards cannot be checked against it`, fix: "restore it, or retire the role in Legion and in RightKit's contract together" });
    return text;
  };
  for (const [card, doctrineId] of AUTHORITY_CARDS) {
    const doctrine = need(`doctrine/${doctrineId}.md`);
    const raw = need(`agents/${card}.md`);
    if (doctrine === null || raw === null) continue;
    const body = bodyAfterFrontmatter(doctrine);
    const text = raw.replace(/\r\n/g, "\n");
    if (!text.includes(body)) out.push({ file: `agents/${card}.md`, subject: `method:${doctrineId}`, problem: `${card}: agents/${card}.md does not contain the doctrine/${doctrineId}.md body verbatim under ## Method`, fix: `copy the doctrine/${doctrineId}.md body (after its frontmatter) into agents/${card}.md under ## Method` });
    const base = AUTHORITY_VARIANTS[card];
    if (base) {
      for (const rosterId of [base, card]) {
        const roster = need(`src/roster/${rosterId}.md`);
        if (roster !== null && !text.includes(bodyAfterFrontmatter(roster))) out.push({ file: `agents/${card}.md`, subject: `roster:${rosterId}`, problem: `${card}: agents/${card}.md does not contain the src/roster/${rosterId}.md body verbatim under ## Roster`, fix: `copy the src/roster/${rosterId}.md body into agents/${card}.md under ## Roster` });
      }
    }
    const outside = text.replace(body, () => "");
    for (const forbidden of ["doctrine/", "src/roster/"]) if (outside.includes(forbidden)) out.push({ file: `agents/${card}.md`, subject: `outside:${forbidden}`, problem: `${card}: agents/${card}.md refers to \`${forbidden}\` outside its embedded method; the installed card cannot read that path`, fix: "name the rule itself, not the repository path" });
  }
  const seatDoctrine = need("doctrine/council-seat.md");
  const seatCard = need("agents/council-seat.md");
  if (seatDoctrine !== null && seatCard !== null && bodyAfterFrontmatter(seatDoctrine) !== bodyAfterFrontmatter(seatCard)) {
    out.push({ file: "agents/council-seat.md", subject: "body", problem: "council-seat: agents/council-seat.md body differs from doctrine/council-seat.md body; the card must carry the doctrine body verbatim", fix: "copy the doctrine/council-seat.md body into the card" });
  }
  return out;
}

export const LEGION_SEMANTIC_RULES = Object.freeze([
  { id: "legion-schema-projection", gap: "LG-02", run: legionSchemaProjection },
  { id: "legion-legacy-tokens", gap: "LG-03", run: legionLegacyTokens },
  { id: "legion-retirement-ledger", gap: "LG-04", run: retirementLedgerFor(RETIREMENT_BASELINE) },
  { id: "legion-authority-body", gap: "LG-05", run: legionAuthorityBody },
]);
