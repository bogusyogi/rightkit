// Which source file may reach which other one (.rightkit/consumer-policy.json, layerBoundaries): shared behavior never imports a screen or a style.
import path from "node:path";
import { readBytes as keptBytes } from "./run-files.mjs";

const readText = (root, rel) => keptBytes(root, rel)?.toString("utf8") ?? null;
export const CONSUMER_POLICY_FILE = ".rightkit/consumer-policy.json";
const FIX_POLICY = `fix ${CONSUMER_POLICY_FILE} (see scripts/ci/layer-reach.mjs for its shape)`;
const DEFAULT_CODE_EXT = [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"];
export function loadPolicy(root, files) {
  if (!files.includes(CONSUMER_POLICY_FILE)) return null;
  const text = readText(root, CONSUMER_POLICY_FILE);
  let policy;
  try { policy = JSON.parse(text); } catch (error) { return { error: `${CONSUMER_POLICY_FILE} is not JSON: ${error.message}` }; }
  if (!policy || typeof policy !== "object" || Array.isArray(policy)) return { error: `${CONSUMER_POLICY_FILE} is not a JSON object` };
  if (policy.schema !== 1) return { error: `${CONSUMER_POLICY_FILE} has schema ${JSON.stringify(policy.schema)}; this check reads schema 1` };
  return policy;
}
const policyError = (problem, subject = "policy") => ({ file: CONSUMER_POLICY_FILE, subject, problem, fix: FIX_POLICY });
function sectionOf(policy, key) {
  if (policy[key] === undefined) return { entries: [] };
  if (!Array.isArray(policy[key])) return { error: policyError(`${CONSUMER_POLICY_FILE} ${key} is not an array`, key) };
  const ids = new Set();
  for (const [i, entry] of policy[key].entries()) {
    if (!entry || typeof entry !== "object" || typeof entry.id !== "string" || !/^[a-z0-9][a-z0-9._-]*$/.test(entry.id)) return { error: policyError(`${CONSUMER_POLICY_FILE} ${key}[${i}] needs an id of lower-case letters, digits, '.', '_' or '-'`, key) };
    if (ids.has(entry.id)) return { error: policyError(`${CONSUMER_POLICY_FILE} ${key} repeats the id ${entry.id}`, key) };
    ids.add(entry.id);
  }
  return { entries: policy[key] };
}
const isStringList = (v) => Array.isArray(v) && v.every((s) => typeof s === "string" && s !== "");
const cleanRel = (p) => typeof p === "string" && p !== "" && !p.includes("\\") && !p.includes("\0") && !p.startsWith("/") && p.split("/").every((s) => s !== "" && s !== "." && s !== "..");
const segmentRegex = new Map();
function segmentMatches(pattern, part) {
  let re = segmentRegex.get(pattern);
  if (!re) {
    re = new RegExp(`^${pattern.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, "[^/]*").replace(/\?/g, "[^/]")}$`);
    segmentRegex.set(pattern, re);
  }
  return re.test(part);
}
function matchParts(pattern, pi, parts, si) {
  if (pi === pattern.length) return si === parts.length;
  if (pattern[pi] === "**") {
    for (let k = si; k <= parts.length; k++) if (matchParts(pattern, pi + 1, parts, k)) return true;
    return false;
  }
  return si < parts.length && segmentMatches(pattern[pi], parts[si]) && matchParts(pattern, pi + 1, parts, si + 1);
}
export function matchGlob(pattern, rel) {
  return matchParts(pattern.split("/"), 0, rel.split("/"), 0);
}
const inSet = (set, rel) => (set.include ?? []).some((g) => matchGlob(g, rel)) && !(set.exclude ?? []).some((g) => matchGlob(g, rel));
const globsOk = (v) => v === undefined || (isStringList(v) && v.every((g) => cleanRel(g.replace(/\*\*?|\?/g, "x"))));
const lineOf = (text, index) => text.slice(0, index).split("\n").length;
const ID_START = /[A-Za-z_$]/;
const ID_PART = /[A-Za-z0-9_$]/;
const REGEX_AFTER = new Set([..."(,=:[!&|?{};+-*%<>~^"]);
const REGEX_AFTER_WORD = new Set(["return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "throw", "case", "do", "else", "yield", "await"]);
export function moduleSpecifiers(text) {
  const out = [];
  const n = text.length;
  let i = 0;
  let prev = "";
  let prev2 = "";
  const setPrev = (t) => { prev2 = prev; prev = t; };
  let stmtWord = "";
  let stmtEq = false;
  const typeStack = [false];
  const TYPE_STMT = new Set(["type", "interface", "declare"]);
  const ANNOTATED = new Set(["let", "const", "var", "function"]);
  const inTypeStatement = () => typeStack[typeStack.length - 1] || TYPE_STMT.has(stmtWord);
  const typePosition = (before) => inTypeStatement() || (before === ":" && ANNOTATED.has(stmtWord) && !stmtEq);
  const skipWs = (j) => {
    for (;;) {
      while (j < n && /\s/.test(text[j])) j++;
      if (text.startsWith("//", j)) { while (j < n && text[j] !== "\n") j++; continue; }
      if (text.startsWith("/*", j)) { const e = text.indexOf("*/", j + 2); j = e < 0 ? n : e + 2; continue; }
      return j;
    }
  };
  const readString = (j) => {
    const q = text[j];
    let v = "";
    for (let k = j + 1; k < n; k++) {
      const c = text[k];
      if (c === "\\") { v += text[k + 1] ?? ""; k++; continue; }
      if (c === q) return { value: v, end: k + 1 };
      if (c === "\n") return null;
      v += c;
    }
    return null;
  };
  const skipTemplate = (j, holes = null) => {
    let depth = 0;
    let hole = 0;
    for (let k = j; k < n; k++) {
      const c = text[k];
      if (c === "\\") { k++; continue; }
      if (depth === 0 && c === "`") return k + 1;
      if (depth === 0 && c === "$" && text[k + 1] === "{") { depth = 1; k++; hole = k + 1; continue; }
      if (depth > 0) {
        if (c === "{") depth++;
        else if (c === "}") { depth--; if (depth === 0 && holes) holes.push([hole, k]); }
        else if (c === "'" || c === '"') { const s = readString(k); if (s) k = s.end - 1; }
        else if (c === "`") k = skipTemplate(k + 1) - 1;
      }
    }
    return n;
  };
  const word = (j) => { let k = j; while (k < n && ID_PART.test(text[k])) k++; return text.slice(j, k); };
  const quoted = (j) => (text[j] === "'" || text[j] === '"' ? readString(j) : null);
  const literalArg = (j) => {
    j = skipWs(j);
    let s = quoted(j);
    if (!s && text[j] === "`") {
      const end = skipTemplate(j + 1);
      const body = text.slice(j + 1, end - 1);
      if (!body.includes("${")) s = { value: body, end };
    }
    if (!s) return null;
    const after = skipWs(s.end);
    return text[after] === ")" || text[after] === "," ? s.value : null;
  };
  const clauseFrom = (j) => {
    let depth = 0;
    for (let k = j; k < n;) {
      k = skipWs(k);
      const c = text[k];
      if (c === undefined) return null;
      if (c === "{") { depth++; k++; continue; }
      if (c === "}") { depth--; k++; continue; }
      if (depth === 0 && (c === ";" || c === "(" || c === "=" || c === "'" || c === '"' || c === "`")) return null;
      if (ID_START.test(c)) {
        const w = word(k);
        if (depth === 0 && w === "from") {
          const s = quoted(skipWs(k + 4));
          return s ? { clause: text.slice(j, k), spec: s.value, end: s.end } : null;
        }
        k += w.length;
        continue;
      }
      k++;
    }
    return null;
  };
  const typeOnlyClause = (clause) => {
    const c = clause.trim();
    if (/^type\s/.test(c) && !/^type\s*,/.test(c) && !/^type\s+from\b/.test(c)) return true;
    const m = /^\{([\s\S]*)\}$/.exec(c);
    if (!m) return false;
    const names = m[1].split(",").map((s) => s.trim()).filter(Boolean);
    return names.length > 0 && names.every((s) => /^type\s/.test(s));
  };
  while (i < n) {
    const c = text[i];
    if (c === "/" && text[i + 1] === "/") { while (i < n && text[i] !== "\n") i++; continue; }
    if (c === "/" && text[i + 1] === "*") { const e = text.indexOf("*/", i + 2); i = e < 0 ? n : e + 2; continue; }
    if (c === "'" || c === '"') { const s = readString(i); i = s ? s.end : text.indexOf("\n", i) < 0 ? n : text.indexOf("\n", i); setPrev("x"); continue; }
    if (c === "`") {
      const holes = [];
      i = skipTemplate(i + 1, holes);
      for (const [a, b] of holes) for (const s of moduleSpecifiers(text.slice(a, b))) out.push({ ...s, index: a + s.index });
      setPrev("x");
      continue;
    }
    if (c === "/") {
      if (prev === "" || REGEX_AFTER.has(prev) || REGEX_AFTER_WORD.has(prev)) {
        let k = i + 1;
        let cls = false;
        for (; k < n && text[k] !== "\n"; k++) {
          if (text[k] === "\\") { k++; continue; }
          if (text[k] === "[") cls = true;
          else if (text[k] === "]") cls = false;
          else if (text[k] === "/" && !cls) break;
        }
        i = k + 1;
        while (i < n && ID_PART.test(text[i])) i++;
        setPrev("x");
        continue;
      }
      setPrev("/"); i++; continue;
    }
    if (ID_START.test(c)) {
      const w = word(i);
      const start = i;
      i += w.length;
      const dotted = text[start - 1] === "." && text[start - 2] !== ".";
      if (!dotted && (w === "import" || w === "export" || w === "require")) {
        const j = skipWs(i);
        if (w === "require" || (w === "import" && text[j] === "(")) {
          if (text[j] === "(") {
            let typeOnly = false;
            if (w === "import") {
              const close = text.indexOf(")", j);
              const after = close < 0 ? "" : text.slice(close + 1, close + 40);
              const member = /^\s*\.\s*([A-Za-z_$][A-Za-z0-9_$]*)/.exec(after);
              if (prev === "typeof") typeOnly = typePosition(prev2);
              else if (member && !["then", "catch", "finally"].includes(member[1])) typeOnly = typePosition(prev);
            }
            out.push({ spec: literalArg(j + 1), typeOnly, via: w === "require" ? "require" : "dynamic-import", index: start });
            i = j + 1;
          }
        } else if (w === "import" && text[j] !== ".") {
          const s = quoted(j);
          if (s) { out.push({ spec: s.value, typeOnly: false, via: "import", index: start }); i = s.end; }
          else {
            const r = clauseFrom(j);
            if (r) { out.push({ spec: r.spec, typeOnly: typeOnlyClause(r.clause), via: "import", index: start }); i = r.end; }
          }
        } else if (w === "export" && (text[j] === "*" || text[j] === "{" || /^type\s*[{*]/.test(text.slice(j, j + 8)))) {
          const r = clauseFrom(j);
          if (r) { out.push({ spec: r.spec, typeOnly: typeOnlyClause(r.clause), via: "export", index: start }); i = r.end; }
        }
      }
      if (stmtWord === "" && w !== "export") stmtWord = w;
      setPrev(w);
      continue;
    }
    if (c === ";") { stmtWord = ""; stmtEq = false; }
    else if (c === "{") { typeStack.push(inTypeStatement()); stmtWord = ""; stmtEq = false; }
    else if (c === "}") { if (typeStack.length > 1) typeStack.pop(); stmtWord = ""; stmtEq = false; }
    else if (c === "=" && !"=>".includes(text[i + 1] ?? "") && !"=!<>".includes(prev)) stmtEq = true;
    if (!/\s/.test(c)) setPrev(c);
    i++;
  }
  return out;
}
const JS_TO_TS = { ".js": [".ts", ".tsx", ".js"], ".jsx": [".tsx", ".jsx"], ".mjs": [".mts", ".mjs"], ".cjs": [".cts", ".cjs"] };
export function resolveSpecifier(spec, fromRel, { root, aliases, fileSet, extensions }) {
  const clean = spec.replace(/[?#].*$/, "");
  let base;
  if (clean.startsWith("./") || clean.startsWith("../") || clean === "." || clean === "..") base = path.posix.join(path.posix.dirname(fromRel), clean);
  else {
    const alias = Object.keys(aliases).sort((a, b) => b.length - a.length).find((a) => clean.startsWith(a));
    if (alias === undefined) return null;
    base = path.posix.join(root, aliases[alias], clean.slice(alias.length));
  }
  if (base.startsWith("../") || base === "..") return null;
  const candidates = [base];
  const ext = path.posix.extname(base);
  for (const alt of JS_TO_TS[ext] ?? []) candidates.push(base.slice(0, -ext.length) + alt);
  for (const e of extensions) candidates.push(base + e);
  for (const e of extensions) candidates.push(`${base}/index${e}`);
  return candidates.find((c) => fileSet.has(c)) ?? null;
}
export function layerBoundaries({ root, files }) {
  const policy = loadPolicy(root, files);
  if (!policy) return [];
  if (policy.error) return [policyError(policy.error)];
  const { entries, error } = sectionOf(policy, "layerBoundaries");
  if (error) return [error];
  const out = [];
  const fileSet = new Set(files);
  for (const entry of entries) {
    const bad = (why) => out.push(policyError(`${CONSUMER_POLICY_FILE} layerBoundaries ${entry.id}: ${why}`, `layerBoundaries:${entry.id}`));
    if (!cleanRel(entry.root)) { bad("root must be a relative directory"); continue; }
    const aliases = entry.aliases ?? {};
    if (typeof aliases !== "object" || Array.isArray(aliases) || !Object.entries(aliases).every(([k, v]) => k !== "" && !k.startsWith(".") && typeof v === "string" && (v === "" || cleanRel(v.replace(/\/$/, ""))))) { bad("aliases map a specifier prefix to a directory under root"); continue; }
    const sets = [entry.from, entry.forbid];
    if (!sets.every((s) => s && isStringList(s.include) && s.include.length > 0 && globsOk(s.include) && globsOk(s.exclude)) || !globsOk(entry.stop)) { bad("from and forbid need include (non-empty) and optional exclude lists of globs relative to root; stop is a list of globs"); continue; }
    const exts = entry.extensions ?? DEFAULT_CODE_EXT;
    if (!isStringList(exts)) { bad("extensions must be a list like [\".ts\"]"); continue; }
    const prefix = `${entry.root}/`;
    const local = (f) => (f.startsWith(prefix) ? f.slice(prefix.length) : null);
    const isCode = (f) => exts.includes(path.posix.extname(f).toLowerCase());
    const ctx = { root: entry.root, aliases, fileSet, extensions: exts };
    const forbidden = (f) => { const l = local(f); return l !== null && inSet(entry.forbid, l); };
    const parsed = new Map();
    const specsOf = (f) => {
      if (!parsed.has(f)) { const text = readText(root, f); parsed.set(f, text === null ? [] : moduleSpecifiers(text).map((s) => ({ ...s, line: lineOf(text, s.index) }))); }
      return parsed.get(f);
    };
    const starts = files.filter((f) => { const l = local(f); return l !== null && isCode(f) && inSet(entry.from, l); });
    const reported = new Set();
    for (const start of starts) {
      const seen = new Set([start]);
      const queue = [[start, [start]]];
      while (queue.length) {
        const [file, chain] = queue.shift();
        for (const s of specsOf(file)) {
          if (s.typeOnly) continue;
          const here = chain.map((c) => c.slice(prefix.length)).join(" -> ");
          if (s.spec === null) {
            const key = `dynamic:${file}:${s.line}`;
            if (!reported.has(key)) { reported.add(key); out.push({ file, subject: `${entry.id}:unreadable:${file.slice(prefix.length)}`, problem: `${file}:${s.line} has a ${s.via} whose argument is not a string literal, reached from ${here}: the layer boundary cannot be checked through it (${CONSUMER_POLICY_FILE} layerBoundaries ${entry.id})`, fix: "use a static import with a literal specifier" }); }
            continue;
          }
          const target = resolveSpecifier(s.spec, file, ctx);
          if (!target || !isCode(target) || local(target) === null) continue;
          if ((entry.stop ?? []).some((g) => matchGlob(g, local(target)))) continue;
          if (forbidden(target)) {
            const key = `${start}\0${target}`;
            if (reported.has(key)) continue;
            reported.add(key);
            out.push({ file: start, subject: `${entry.id}:${start.slice(prefix.length)}->${target.slice(prefix.length)}`, problem: `${file}:${s.line} '${s.spec}': ${here} -> ${target.slice(prefix.length)} reaches a file the layer boundary forbids (${CONSUMER_POLICY_FILE} layerBoundaries ${entry.id})`, fix: "import the value from a permitted layer, or move the file there" });
            continue;
          }
          if (!seen.has(target)) { seen.add(target); queue.push([target, [...chain, target]]); }
        }
      }
    }
  }
  return out;
}
