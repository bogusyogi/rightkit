import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { CliError, Report, usageError } from "./cli-error.mjs";
import { createStrict, STRICT_DOC_DERIVE, STRICT_OUTSIDE, STRICT_REQUIRED } from "./strict.mjs";

export const BASELINE_PATH = path.join("ci", "comment-baseline.json");
export const BASELINE_RULE = "no comments in code; a number here may only fall";

export const LANGUAGE = {
  rs: "rust",
  swift: "swift",
  kt: "kotlin",
  kts: "kotlin",
  ts: "js",
  tsx: "js",
  js: "js",
  jsx: "js",
  mjs: "js",
  cjs: "js",
  h: "c",
  c: "c",
  m: "c",
  mm: "c",
  sh: "hash",
  ps1: "hash",
  py: "hash",
};

export const OPTIONAL_LANGUAGE = {
  go: "go",
  toml: "hash",
  yml: "hash",
  yaml: "hash",
  css: "css",
};

export const REQUIRED = [
  { lang: "rust", test: /^\/[/*]+\s*SAFETY\b/i, why: "clippy::undocumented_unsafe_blocks reads the SAFETY line above an unsafe block" },
  { lang: "rust", test: /#\s*Safety\b/, why: "clippy::missing_safety_doc reads the section of an unsafe item" },
  { lang: "rust", test: /^\/\/\s*rk-test:/, why: "RightKit QA reads the rk-test marker to classify a test" },
  { lang: "swift", test: /^\/\/\s*swift-tools-version/, why: "SwiftPM reads the first line of Package.swift" },
  { lang: "swift", test: /^\/\/\s*swiftlint:/, why: "SwiftLint directive" },
  { lang: "kotlin", test: /ktlint-|noinspection/, why: "linter directive" },
  {
    lang: "js",
    test: /^\/\/\/\s*<reference|@ts-(expect-error|ignore|nocheck|check)|eslint-|oxlint-|prettier-ignore|biome-ignore|@vite-ignore|webpack[A-Z]|@jsxImportSource|c8 ignore|istanbul ignore/,
    why: "compiler, bundler or linter directive",
  },
  { lang: "js", test: /^\/\*\*[\s\S]*@(type|typedef|param|returns?|template|satisfies|import)\b/, why: "a JSDoc type the checker reads" },
  { lang: "hash", test: /^#\s*shellcheck\b|^#requires\b/i, why: "ShellCheck or PowerShell directive" },
  { lang: "hash", test: /^#\s*noqa\b/, why: "Python linter directive" },
  { lang: "go", test: /^\/\/(go:|line |export |nolint|\s*\+build\b)|^\/\/\s*Code generated .* DO NOT EDIT\.$/m, why: "Go toolchain, cgo or linter directive" },
  { lang: "c", test: /^\/\/\s*swift-tools-version|NS_ASSUME|clang-format (on|off)/, why: "tool directive" },
];

export const ALWAYS_OUTSIDE = [/(^|\/)Vendor\//, /^third_party\//, /(^|\/)vendor\//, /(^|\/)node_modules\//];

const CLAP_DERIVE = /#\[derive\(([^)]*)\)\]/g;
const CLAP_NAMES = /\b(Parser|Subcommand|Args|ValueEnum)\b/;
const CLAP_WHY = "clap derive prints the doc comment as --help text";
const OPENS_SAFETY = /^\/\/+\s*SAFETY\b/i;
const TOOLS_VERSION = /^\/\/\s*swift-tools-version/;
const REGEX_AFTER = new Set(["return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "throw", "case", "do", "else", "yield", "await"]);

const isWord = (c) => c !== undefined && /[A-Za-z0-9_]/.test(c);
const isIdent = (c) => c !== undefined && (/[A-Za-z0-9_$]/.test(c) || c.charCodeAt(0) > 127);

function lineEnd(s, i) {
  const j = s.indexOf("\n", i);
  return j < 0 ? s.length : j;
}

function nestedBlockEnd(s, i, nested) {
  let depth = 1;
  let j = i + 2;
  while (j < s.length && depth > 0) {
    if (nested && s[j] === "/" && s[j + 1] === "*") {
      depth += 1;
      j += 2;
    } else if (s[j] === "*" && s[j + 1] === "/") {
      depth -= 1;
      j += 2;
    } else j += 1;
  }
  return j;
}

function quotedEnd(s, i, quote) {
  let j = i + 1;
  while (j < s.length) {
    if (s[j] === "\\") j += 2;
    else if (s[j] === quote) return j + 1;
    else j += 1;
  }
  return s.length;
}

function lexRust(s) {
  const out = [];
  let i = 0;
  while (i < s.length) {
    const c = s[i];
    const d = s[i + 1];
    if (c === "/" && d === "/") {
      const e = lineEnd(s, i);
      out.push({ start: i, end: e, kind: "line" });
      i = e;
      continue;
    }
    if (c === "/" && d === "*") {
      const e = nestedBlockEnd(s, i, true);
      out.push({ start: i, end: e, kind: "block" });
      i = e;
      continue;
    }
    if (c === '"') {
      i = quotedEnd(s, i, '"');
      continue;
    }
    if (c === "r") {
      let p = i - 1;
      if (s[p] === "b" || s[p] === "c") p -= 1;
      if (!isWord(s[p])) {
        let k = i + 1;
        let hashes = 0;
        while (s[k] === "#") {
          hashes += 1;
          k += 1;
        }
        if (s[k] === '"') {
          const close = `"${"#".repeat(hashes)}`;
          const e = s.indexOf(close, k + 1);
          i = e < 0 ? s.length : e + close.length;
          continue;
        }
      }
    }
    if (c === "'") {
      if (d === "\\") {
        let j = i + 3;
        while (j < s.length && s[j] !== "'") j += 1;
        i = j + 1;
        continue;
      }
      const wide = s.codePointAt(i + 1) > 0xffff ? 2 : 1;
      if (s[i + 1 + wide] === "'") {
        i += 2 + wide;
        continue;
      }
      i += 1;
      continue;
    }
    i += 1;
  }
  return out;
}

function lexFramed(s, lang) {
  const out = [];
  const stack = [{ mode: "code", interp: false, depth: 0 }];
  let i = 0;
  let last = null;
  while (i < s.length) {
    const top = stack[stack.length - 1];
    const c = s[i];
    const d = s[i + 1];
    if (top.mode === "str") {
      const hashes = "#".repeat(top.hashes);
      if (top.multi ? s.startsWith(`"""${hashes}`, i) : c === '"' && s.startsWith(hashes, i + 1)) {
        stack.pop();
        i += (top.multi ? 3 : 1) + top.hashes;
        last = '"';
        continue;
      }
      if (lang === "swift" && c === "\\" && s.startsWith(hashes, i + 1)) {
        const after = i + 1 + top.hashes;
        if (s[after] === "(") {
          stack.push({ mode: "code", interp: true, open: "(", close: ")", depth: 1 });
          i = after + 1;
          continue;
        }
        i = after + 1;
        continue;
      }
      if (lang === "kotlin") {
        if (!top.multi && c === "\\") {
          i += 2;
          continue;
        }
        if (c === "$" && d === "{") {
          stack.push({ mode: "code", interp: true, open: "{", close: "}", depth: 1 });
          i += 2;
          continue;
        }
      }
      if (!top.multi && c === "\n") {
        stack.pop();
        continue;
      }
      i += 1;
      continue;
    }
    if (top.mode === "tmpl") {
      if (c === "\\") {
        i += 2;
        continue;
      }
      if (c === "`") {
        stack.pop();
        i += 1;
        last = '"';
        continue;
      }
      if (c === "$" && d === "{") {
        stack.push({ mode: "code", interp: true, open: "{", close: "}", depth: 1 });
        i += 2;
        continue;
      }
      i += 1;
      continue;
    }
    if (c === "/" && d === "/" && lang !== "css") {
      const e = lineEnd(s, i);
      out.push({ start: i, end: e, kind: "line" });
      i = e;
      continue;
    }
    if (c === "/" && d === "*") {
      const e = nestedBlockEnd(s, i, lang === "swift" || lang === "kotlin");
      out.push({ start: i, end: e, kind: "block" });
      i = e;
      continue;
    }
    if (lang === "swift") {
      let k = i;
      let hashes = 0;
      while (s[k] === "#") {
        hashes += 1;
        k += 1;
      }
      if (s[k] === '"' && (hashes === 0 || !isWord(s[i - 1]))) {
        const multi = s.startsWith('"""', k);
        stack.push({ mode: "str", hashes, multi });
        i = k + (multi ? 3 : 1);
        continue;
      }
    }
    if (lang === "kotlin" && c === '"') {
      const multi = s.startsWith('"""', i);
      stack.push({ mode: "str", hashes: 0, multi });
      i += multi ? 3 : 1;
      continue;
    }
    if (lang === "kotlin" && c === "'") {
      if (d === "\\") {
        let j = i + 3;
        while (j < s.length && s[j] !== "'") j += 1;
        i = j + 1;
        continue;
      }
      i += 3;
      continue;
    }
    if (lang === "go" && c === "`") {
      const e = s.indexOf("`", i + 1);
      i = e < 0 ? s.length : e + 1;
      last = '"';
      continue;
    }
    if (lang === "js" || lang === "c" || lang === "go" || lang === "css") {
      if (c === '"' || c === "'") {
        i = Math.min(quotedEnd(s, i, c), lineEnd(s, i) + 1);
        last = '"';
        continue;
      }
      if (lang === "js" && c === "`") {
        stack.push({ mode: "tmpl" });
        i += 1;
        continue;
      }
      if (lang === "js" && c === "/") {
        const allowed = last === null || REGEX_AFTER.has(last) || (last.length === 1 && "(,=:[!&|?{};+-*%>~^".includes(last));
        if (allowed) {
          let j = i + 1;
          let inClass = false;
          let closed = false;
          while (j < s.length && s[j] !== "\n") {
            if (s[j] === "\\") {
              j += 2;
              continue;
            }
            if (s[j] === "[") inClass = true;
            else if (s[j] === "]") inClass = false;
            else if (s[j] === "/" && !inClass) {
              closed = true;
              break;
            }
            j += 1;
          }
          if (closed) {
            i = j + 1;
            while (isWord(s[i])) i += 1;
            last = '"';
            continue;
          }
        }
      }
    }
    if (top.interp) {
      if (c === top.open) top.depth += 1;
      else if (c === top.close) {
        top.depth -= 1;
        if (top.depth === 0) {
          stack.pop();
          i += 1;
          continue;
        }
      }
    }
    if (isWord(c)) {
      let j = i;
      while (isWord(s[j])) j += 1;
      last = s.slice(i, j);
      i = j;
      continue;
    }
    if (!/\s/.test(c)) last = c;
    i += 1;
  }
  return out;
}

function lexHash(s, name) {
  const out = [];
  const shell = name.endsWith(".sh");
  const python = name.endsWith(".py") || name.endsWith(".toml");
  const power = name.endsWith(".ps1");
  const lines = s.split("\n");
  let offset = 0;
  let inBlock = false;
  let blockStart = 0;
  let carry = null;
  let triple = null;
  let hereString = null;
  let here = null;
  const pending = [];
  lines.forEach((line, index) => {
    const at = offset;
    offset += line.length + 1;
    if (here) {
      const probe = here.tabs ? line.replace(/^\t+/, "") : line;
      if (probe === here.word) here = pending.shift() ?? null;
      return;
    }
    if (power) {
      if (hereString) {
        if (line.startsWith(`${hereString}@`)) hereString = null;
        return;
      }
      if (inBlock) {
        const e = line.indexOf("#>");
        if (e >= 0) {
          out.push({ start: blockStart, end: at + e + 2, kind: "block" });
          inBlock = false;
        }
        return;
      }
      const b = line.indexOf("<#");
      if (b >= 0 && line.indexOf("#>", b) < 0) {
        inBlock = true;
        blockStart = at + b;
        return;
      }
    }
    let k = 0;
    if (triple) {
      const e = line.indexOf(triple);
      if (e < 0) return;
      k = e + 3;
      triple = null;
    }
    let quote = shell ? carry : null;
    for (; k < line.length; k += 1) {
      const c = line[k];
      if (quote) {
        if (c === "\\" && quote === '"') k += 1;
        else if (c === quote) quote = null;
        continue;
      }
      if (python && (line.startsWith('"""', k) || line.startsWith("'''", k))) {
        const mark = line.slice(k, k + 3);
        const e = line.indexOf(mark, k + 3);
        if (e < 0) {
          triple = mark;
          break;
        }
        k = e + 2;
        continue;
      }
      if (power && c === "@" && (line[k + 1] === '"' || line[k + 1] === "'") && line.slice(k + 2).trim() === "") {
        hereString = line[k + 1];
        break;
      }
      if (c === '"' || c === "'") {
        quote = c;
        continue;
      }
      if (shell && c === "\\") {
        k += 1;
        continue;
      }
      if (shell && c === "<" && line[k + 1] === "<" && line[k + 2] !== "<" && line[k - 1] !== "<") {
        const m = /^<<(-?)\s*(['"]?)([A-Za-z_][A-Za-z0-9_]*)\2/.exec(line.slice(k));
        if (m) {
          pending.push({ word: m[3], tabs: m[1] === "-" });
          k += m[0].length - 1;
          continue;
        }
      }
      if (c === "#" && (k === 0 || /\s/.test(line[k - 1]))) {
        if (!(index === 0 && line.startsWith("#!"))) out.push({ start: at + k, end: at + line.length, kind: "line" });
        break;
      }
    }
    carry = shell ? quote : null;
    if (shell && pending.length) here = pending.shift();
  });
  return out;
}

export function languageOf(file, rules = null) {
  const base = file.slice(file.lastIndexOf("/") + 1);
  const ext = base.includes(".") ? base.slice(base.lastIndexOf(".") + 1).toLowerCase() : "";
  if (rules?.strict) return Object.hasOwn(rules.strict.language, ext) ? rules.strict.language[ext] : null;
  if (Object.hasOwn(LANGUAGE, ext)) return LANGUAGE[ext];
  return Object.hasOwn(OPTIONAL_LANGUAGE, ext) ? OPTIONAL_LANGUAGE[ext] : null;
}

function isCounted(file, rules) {
  if (rules.strict) return languageOf(file, rules) !== null;
  const ext = file.slice(file.lastIndexOf(".") + 1).toLowerCase();
  return languageOf(file) !== null && (!Object.hasOwn(OPTIONAL_LANGUAGE, ext) || rules.extensions.has(ext));
}

function widenJsxContainer(text, c) {
  if (c.kind !== "block") return;
  let open = c.start - 1;
  while (open >= 0 && (text[open] === " " || text[open] === "\t")) open -= 1;
  let close = c.end;
  while (close < text.length && (text[close] === " " || text[close] === "\t")) close += 1;
  if (text[open] !== "{" || text[close] !== "}") return;
  let before = open - 1;
  while (before >= 0 && /\s/.test(text[before])) before -= 1;
  let after = close + 1;
  while (after < text.length && /\s/.test(text[after])) after += 1;
  const child = (text[before] === ">" && text[before - 1] !== "=") || text[before] === "}";
  if (!child || (text[after] !== "<" && text[after] !== "{")) return;
  c.start = open;
  c.end = close + 1;
  c.widened = true;
}

function lineStartsOf(text) {
  const starts = [0];
  for (let i = 0; i < text.length; i += 1) if (text[i] === "\n") starts.push(i + 1);
  return starts;
}

export function commentsOf(file, text, rules = null) {
  const lang = languageOf(file, rules);
  if (!lang) return [];
  const base = file.slice(file.lastIndexOf("/") + 1);
  const raw = rules?.strict?.comments(lang, file, text) ?? (lang === "rust" ? lexRust(text) : lang === "hash" ? lexHash(text, base) : lexFramed(text, lang));
  const starts = lineStartsOf(text);
  const lineOf = (pos) => {
    let lo = 0;
    let hi = starts.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (starts[mid] <= pos) lo = mid;
      else hi = mid - 1;
    }
    return lo;
  };
  if (lang === "js" && /\.[jt]sx$/i.test(file)) for (const c of raw) widenJsxContainer(text, c);
  return raw.map((c) => {
    const body = text.slice(c.start, c.end);
    const first = lineOf(c.start);
    const last = lineOf(Math.max(c.start, c.end - 1));
    const before = text.slice(starts[first], c.start);
    const after = text.slice(c.end, lineEnd(text, c.end));
    return { ...c, text: body, firstLine: first, lastLine: last, ownLine: before.trim() === "" && after.trim() === "" };
  });
}

export function groupOf(comments, text) {
  const lines = text.split("\n");
  const groups = [];
  for (const c of comments) {
    const prev = groups[groups.length - 1];
    const opensRequired = OPENS_SAFETY.test(c.text);
    const closesRequired = prev && prev.members.length === 1 && TOOLS_VERSION.test(prev.text);
    const joins =
      prev && !opensRequired && !closesRequired && prev.kind === "line" && c.kind === "line" && prev.ownLine && c.ownLine && c.firstLine === prev.lastLine + 1;
    if (joins) {
      prev.members.push(c);
      prev.lastLine = c.lastLine;
      prev.text += `\n${c.text}`;
    } else {
      groups.push({ kind: c.kind, ownLine: c.ownLine, firstLine: c.firstLine, lastLine: c.lastLine, text: c.text, members: [c] });
    }
  }
  for (const g of groups) g.next = (lines[g.lastLine + 1] ?? "").trim().slice(0, 140);
  return groups;
}

function clapItems(text, comments) {
  const chars = text.split("");
  for (const c of comments) for (let i = c.start; i < c.end; i += 1) if (chars[i] !== "\n") chars[i] = " ";
  const code = chars.join("");
  const items = [];
  for (const m of code.matchAll(CLAP_DERIVE)) {
    if (!CLAP_NAMES.test(m[1])) continue;
    const open = code.indexOf("{", m.index + m[0].length);
    const semi = code.indexOf(";", m.index + m[0].length);
    if (open < 0 || (semi >= 0 && semi < open)) continue;
    let depth = 0;
    let i = open;
    for (; i < code.length; i += 1) {
      const ch = code[i];
      if (ch === '"') {
        i += 1;
        while (i < code.length && code[i] !== '"') i += code[i] === "\\" ? 2 : 1;
      } else if (ch === "{") depth += 1;
      else if (ch === "}") {
        depth -= 1;
        if (depth === 0) break;
      }
    }
    items.push({ derive: m.index, end: i });
  }
  return items;
}

function markClap(file, text, comments, groups, rules) {
  if (languageOf(file) !== "rust") return;
  if (rules.strict) {
    if (STRICT_DOC_DERIVE.test(text)) for (const g of groups) if (/^\/\/[/!]/.test(g.text)) g.clap = true;
    return;
  }
  if (!text.includes("#[derive(")) return;
  const items = clapItems(text, comments);
  if (items.length === 0) return;
  const lines = text.split("\n");
  const starts = lineStartsOf(text);
  for (const g of groups) {
    if (!/^\/\/\/(?!\/)/.test(g.text)) continue;
    const at = g.members[0].start;
    if (items.some((it) => at > it.derive && at < it.end)) {
      g.clap = true;
      continue;
    }
    let n = g.lastLine + 1;
    while (n < lines.length && /^\s*#\[/.test(lines[n]) && !/#\[derive\(/.test(lines[n])) n += 1;
    const here = starts[n];
    if (here !== undefined && items.some((it) => it.derive >= here && it.derive < here + (lines[n] ?? "").length + 1)) g.clap = true;
  }
}

function compilePattern(pattern, where) {
  try {
    return new RegExp(pattern);
  } catch (error) {
    throw usageError(`${where}: invalid pattern ${pattern}: ${error.message}`);
  }
}

export function buildRules(baseline = null, { root = process.cwd() } = {}) {
  const strict = baseline?.strict ? createStrict(root, baseline.strict === true ? {} : baseline.strict) : null;
  const outside = strict ? [...ALWAYS_OUTSIDE, ...STRICT_OUTSIDE] : [...ALWAYS_OUTSIDE];
  const required = strict ? [...STRICT_REQUIRED] : [...REQUIRED];
  for (const pattern of baseline?.outside ?? []) outside.push(compilePattern(pattern, BASELINE_PATH));
  for (const entry of baseline?.required ?? []) {
    if (!entry || typeof entry.lang !== "string" || typeof entry.test !== "string") {
      throw new CliError(`${BASELINE_PATH}: a required entry needs lang and test`);
    }
    required.push({
      lang: entry.lang,
      path: entry.path ? compilePattern(entry.path, BASELINE_PATH) : null,
      test: compilePattern(entry.test, BASELINE_PATH),
      why: typeof entry.why === "string" ? entry.why : "required by the repository's baseline",
    });
  }
  const extensions = new Set();
  for (const ext of baseline?.extensions ?? []) {
    if (!Object.hasOwn(OPTIONAL_LANGUAGE, ext)) throw new CliError(`${BASELINE_PATH}: unknown extension ${ext}`);
    extensions.add(ext);
  }
  return { outside, required, extensions, strict };
}

export function isOutside(file, rules) {
  return rules.outside.some((re) => re.test(file));
}

export function requiredBy(file, group, rules) {
  const lang = languageOf(file, rules);
  if (group.clap) return CLAP_WHY;
  const hit = rules.required.find((r) => r.lang === lang && (!r.path || r.path.test(file)) && (!r.firstLines || group.firstLine < r.firstLines) && r.test.test(group.text));
  return hit ? hit.why : null;
}

export function analyse(file, text, rules = buildRules()) {
  const comments = commentsOf(file, text, rules);
  const groups = groupOf(comments, text);
  markClap(file, text, comments, groups, rules);
  let lines = 0;
  for (const g of groups) if (!requiredBy(file, g, rules)) lines += g.lastLine - g.firstLine + 1;
  return { text, groups, lines };
}

function normalise(raw) {
  const crlf = raw.includes("\r\n");
  return { crlf, text: crlf ? raw.replace(/\r\n/g, "\n") : raw };
}

export function stripText(file, text, rules = buildRules()) {
  const { groups } = analyse(file, text, rules);
  const doomed = groups.filter((g) => !requiredBy(file, g, rules));
  if (doomed.length === 0) return { text, removed: 0 };
  const lines = text.split("\n");
  const starts = lineStartsOf(text);
  const dropLine = new Set();
  const edits = new Map();
  for (const g of doomed) {
    for (const c of g.members) {
      if (c.sole) continue;
      if (c.ownLine) {
        for (let l = c.firstLine; l <= c.lastLine; l += 1) dropLine.add(l);
        continue;
      }
      for (let l = c.firstLine; l <= c.lastLine; l += 1) {
        const from = Math.max(c.start, starts[l]) - starts[l];
        const to = Math.min(c.end, starts[l] + lines[l].length) - starts[l];
        if (!edits.has(l)) edits.set(l, []);
        edits.get(l).push([from, to, c.widened === true]);
      }
    }
  }
  const out = [];
  let removed = 0;
  let afterDrop = false;
  lines.forEach((line, l) => {
    if (dropLine.has(l)) {
      removed += 1;
      afterDrop = true;
      return;
    }
    let current = line;
    if (edits.has(l)) {
      for (const [from, to, widened] of edits.get(l).sort((a, b) => b[0] - a[0])) {
        const joins = !widened && /\S/.test(current[from - 1] ?? "") && /\S/.test(current[to] ?? "");
        current = current.slice(0, from) + (joins ? " " : "") + current.slice(to);
      }
      current = current.replace(/[ \t]+$/, "");
      if (current.trim() === "") {
        removed += 1;
        afterDrop = true;
        return;
      }
    }
    if (afterDrop && current.trim() === "") {
      const prev = out[out.length - 1];
      if (prev === undefined || prev.trim() === "" || /[{([]$/.test(prev.trimEnd())) {
        removed += 1;
        return;
      }
    }
    if (afterDrop && /^[})\]]/.test(current.trim())) {
      while (out.length && out[out.length - 1].trim() === "") {
        out.pop();
        removed += 1;
      }
    }
    afterDrop = false;
    out.push(current);
  });
  return { text: out.join("\n"), removed };
}

export function codeOnly(file, text, rules = null) {
  let out = "";
  let at = 0;
  for (const c of commentsOf(file, text, rules)) {
    out += `${text.slice(at, c.start)} `;
    at = c.end;
  }
  out += text.slice(at);
  const squeezed = out.replace(/\s+/g, " ");
  let joined = "";
  for (let i = 0; i < squeezed.length; i += 1) {
    if (squeezed[i] === " " && !(isIdent(squeezed[i - 1]) && isIdent(squeezed[i + 1]))) continue;
    joined += squeezed[i];
  }
  return joined.replace(/,(?=[)\]}])/g, "");
}

export function loadBaseline(root) {
  const file = path.join(root, BASELINE_PATH);
  if (!existsSync(file)) return null;
  let value;
  try {
    value = JSON.parse(readFileSync(file, "utf8"));
  } catch (error) {
    throw new CliError(`${BASELINE_PATH}: ${error.message}`);
  }
  if (!value || typeof value.files !== "object" || value.files === null || Array.isArray(value.files)) {
    throw new CliError(`${BASELINE_PATH}: no files object`);
  }
  for (const [name, count] of Object.entries(value.files)) {
    if (!Number.isInteger(count) || count < 0) throw new CliError(`${BASELINE_PATH}: ${name} is not a whole number`);
  }
  for (const key of ["outside", "required", "extensions"]) {
    if (value[key] !== undefined && !Array.isArray(value[key])) throw new CliError(`${BASELINE_PATH}: ${key} is not an array`);
  }
  if (value.outside?.some((p) => typeof p !== "string")) throw new CliError(`${BASELINE_PATH}: outside holds a non-string`);
  const { strict } = value;
  if (strict !== undefined && typeof strict !== "boolean" && (typeof strict !== "object" || strict === null || Array.isArray(strict) || (strict.typescript !== undefined && typeof strict.typescript !== "string"))) {
    throw new CliError(`${BASELINE_PATH}: strict is true, false or { "typescript": "<package folder>" }`);
  }
  return { files: value.files, outside: value.outside, required: value.required, extensions: value.extensions, strict };
}

export function renderBaseline(total, files, extra = {}) {
  const sorted = Object.fromEntries(Object.entries(files).sort(([a], [b]) => (a < b ? -1 : 1)));
  const body = { rule: BASELINE_RULE, total, files: sorted };
  if (extra.outside) body.outside = extra.outside;
  if (extra.required) body.required = extra.required;
  if (extra.strict) body.strict = extra.strict;
  if (extra.extensions) body.extensions = extra.extensions;
  return `${JSON.stringify(body, null, 1)}\n`;
}

function git(root, args) {
  return execFileSync("git", ["-C", root, "-c", "core.quotepath=off", ...args], {
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
  });
}

const escapeRe = (text) => text.replace(/[.+^${}()|[\]\\/*?]/g, "\\$&");

function globSource(glob) {
  let out = "";
  for (let i = 0; i < glob.length; i += 1) {
    const c = glob[i];
    if (c === "*" && glob[i + 1] === "*") {
      if (glob[i + 2] === "/") {
        out += "(?:.*/)?";
        i += 2;
      } else {
        out += ".*";
        i += 1;
      }
    } else if (c === "*") out += "[^/]*";
    else if (c === "?") out += "[^/]";
    else if (c === "[") {
      const close = glob.indexOf("]", i + 1);
      if (close < 0) {
        out += "\\[";
        continue;
      }
      out += `[${glob.slice(i + 1, close).replace(/^!/, "^").replace(/\\/g, "\\\\")}]`;
      i = close;
    } else if (c === "\\" && i + 1 < glob.length) {
      out += escapeRe(glob[i + 1]);
      i += 1;
    } else out += escapeRe(c);
  }
  return out;
}

function ignoreRules(root, dir) {
  const file = path.join(root, dir, ".gitignore");
  if (!existsSync(file)) return [];
  const rules = [];
  for (let line of readFileSync(file, "utf8").split(/\r?\n/)) {
    line = line.replace(/(?<!\\)\s+$/, "");
    if (!line || line.startsWith("#")) continue;
    const negate = line.startsWith("!");
    if (negate) line = line.slice(1);
    const dirOnly = line.endsWith("/");
    if (dirOnly) line = line.slice(0, -1);
    const anchored = line.includes("/");
    line = line.replace(/^\//, "");
    const prefix = dir ? escapeRe(`${dir}/`) : "";
    const re = new RegExp(`^${prefix}${anchored ? "" : "(?:.*/)?"}${globSource(line)}$`);
    rules.push({ re, negate, dirOnly });
  }
  return rules;
}

function ignored(rel, isDir, rules) {
  let hit = false;
  for (const r of rules) if ((!r.dirOnly || isDir) && r.re.test(rel)) hit = !r.negate;
  return hit;
}

function walk(root, dir, rules, out) {
  const here = rules.concat(ignoreRules(root, dir));
  for (const entry of readdirSync(path.join(root, dir), { withFileTypes: true })) {
    if (entry.name === ".git") continue;
    const rel = dir ? `${dir}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      if (!ignored(rel, true, here)) walk(root, rel, here, out);
    } else if (entry.isFile() && !ignored(rel, false, here)) out.push(rel);
  }
  return out;
}

function insideWorkTree(root) {
  try {
    return git(root, ["rev-parse", "--is-inside-work-tree"]).trim() === "true";
  } catch {
    return false;
  }
}

function listed(root, paths) {
  if (insideWorkTree(root)) {
    try {
      return git(root, ["ls-files", "-z", "--", ...paths]).split("\0");
    } catch (error) {
      throw new CliError(`git ls-files failed in ${root}: ${String(error.stderr ?? error.message).trim()}`);
    }
  }
  const wanted = paths.map((p) => path.relative(root, path.resolve(root, p)).split(path.sep).join("/")).filter((p) => p !== "");
  return walk(root, "", [], []).filter((f) => wanted.length === 0 || wanted.some((p) => f === p || f.startsWith(`${p}/`)));
}

export function tracked(root, paths, rules) {
  const files = listed(root, paths).filter((f) => f && isCounted(f, rules) && !isOutside(f, rules) && existsSync(path.join(root, f)));
  rules.strict?.prime(files.map((f) => ({ lang: languageOf(f, rules), text: normalise(readFileSync(path.join(root, f), "utf8")).text })));
  return files;
}

function measure(root, file, rules) {
  const { text, crlf } = normalise(readFileSync(path.join(root, file), "utf8"));
  return { ...analyse(file, text, rules), crlf };
}

function headText(root, file) {
  try {
    return normalise(git(root, ["show", `HEAD:./${file}`])).text;
  } catch {
    return null;
  }
}

export function gather(root, rules) {
  const counts = {};
  const byLanguage = {};
  for (const file of tracked(root, [], rules)) {
    const { lines } = measure(root, file, rules);
    if (lines) counts[file] = lines;
    const lang = languageOf(file, rules);
    byLanguage[lang] = (byLanguage[lang] ?? 0) + lines;
  }
  const total = Object.values(counts).reduce((a, b) => a + b, 0);
  return { counts, byLanguage, total };
}

export function list(root, paths, rules) {
  const report = new Report();
  for (const file of tracked(root, paths, rules)) {
    for (const g of measure(root, file, rules).groups) {
      report.outLine(
        JSON.stringify({
          id: `${file}:${g.firstLine + 1}`,
          lines: g.lastLine - g.firstLine + 1,
          ownLine: g.ownLine,
          required: requiredBy(file, g, rules),
          text: g.text,
          next: g.next,
        }),
      );
    }
  }
  return report;
}

const OPENER = /^(\/\/|\/\*|#|<#)/;
const DOC_OPENER = /^[rRbBuU]*["']/;
const WIDENED_OPENER = /^\{\s*\/\*/;

function isCommentSpan(c) {
  if (c.widened) return WIDENED_OPENER.test(c.text);
  if (c.kind === "doc") return DOC_OPENER.test(c.text);
  const single = c.text.startsWith("//") || (c.text.startsWith("#") && !c.text.startsWith("#>"));
  return OPENER.test(c.text) && !(single && c.text.includes("\n"));
}

export function strip(root, paths, rules) {
  if (paths.length === 0) throw usageError("strip needs at least one path; it never runs on the whole repository");
  const report = new Report();
  const planned = [];
  for (const file of tracked(root, paths, rules)) {
    const measured = measure(root, file, rules);
    const doomed = measured.groups.filter((g) => !requiredBy(file, g, rules)).flatMap((g) => g.members);
    if (doomed.length === 0) continue;
    const wrong = doomed.find((c) => !c.sole && !isCommentSpan(c));
    if (wrong) throw new CliError(`${file}:${wrong.firstLine + 1}: a span to delete is not a comment (${JSON.stringify(wrong.text.slice(0, 40))}); nothing written`);
    planned.push({ file, before: measured.text, crlf: measured.crlf, ...stripText(file, measured.text, rules) });
  }
  rules.strict?.prime(planned.map((p) => ({ lang: languageOf(p.file, rules), text: p.text })));
  for (const { file, before, text } of planned) {
    if (codeOnly(file, before, rules) !== codeOnly(file, text, rules)) throw new CliError(`${file}: code outside comments would change; nothing written`);
  }
  let total = 0;
  for (const { file, crlf, text, removed } of planned) {
    writeFileSync(path.join(root, file), crlf ? text.replace(/\n/g, "\r\n") : text);
    if (removed) {
      total += removed;
      report.outLine(`${removed}\t${file}`);
    }
  }
  report.outLine(`${total} lines removed`);
  return report;
}

export function verify(root, paths, rules) {
  const report = new Report();
  let bad = 0;
  let seen = 0;
  for (const file of tracked(root, paths, rules)) {
    const before = headText(root, file);
    if (before === null) continue;
    const after = normalise(readFileSync(path.join(root, file), "utf8")).text;
    if (before === after) continue;
    seen += 1;
    if (codeOnly(file, before, rules) !== codeOnly(file, after, rules)) {
      bad += 1;
      report.errLine(`CODE CHANGED ${file}`);
    }
  }
  report.outLine(`${seen} changed file(s), ${bad} with a change that is not a comment or layout`);
  if (bad) report.fail();
  return report;
}

export function count(root, rules) {
  const { counts, byLanguage, total } = gather(root, rules);
  const report = new Report();
  for (const [lang, n] of Object.entries(byLanguage).sort((a, b) => b[1] - a[1])) report.outLine(`${n}\t${lang}`);
  report.outLine(`${total}\tcomment lines in ${Object.keys(counts).length} files`);
  return report;
}

export function check(root, { update = false } = {}) {
  const baseline = loadBaseline(root);
  const rules = buildRules(baseline, { root });
  const { counts, total } = gather(root, rules);
  const report = new Report();
  const allowed = baseline?.files ?? {};
  const allowedOf = (file) => (Object.hasOwn(allowed, file) ? allowed[file] : 0);
  const over = Object.entries(counts).filter(([file, n]) => n > allowedOf(file));
  if (update) {
    if (baseline && over.length) {
      for (const [file, n] of over) report.errLine(`RAISED ${file}: ${allowedOf(file)} allowed, ${n} found`);
      report.errLine("the baseline only goes down; delete the new comments first");
      report.fail();
      return report;
    }
    const target = path.join(root, BASELINE_PATH);
    mkdirSync(path.dirname(target), { recursive: true });
    writeFileSync(target, renderBaseline(total, counts, { outside: baseline?.outside, required: baseline?.required, extensions: baseline?.extensions, strict: baseline?.strict }));
    report.outLine(`baseline written: ${total} comment lines in ${Object.keys(counts).length} files`);
    return report;
  }
  if (!baseline) {
    report.errLine(`no ${BASELINE_PATH.split(path.sep).join("/")}; run check --update once`);
    report.fail();
    return report;
  }
  for (const [file, n] of over) report.errLine(`COMMENT ${file}: ${allowedOf(file)} allowed, ${n} found`);
  const allowedTotal = Object.values(allowed).reduce((a, b) => a + b, 0);
  report.outLine(`${total} comment lines; the baseline allows ${allowedTotal}`);
  if (over.length) {
    report.errLine(`${over.length} file(s) gained comments. Code carries no comments: put a decision in an ADR and a shortcut in an issue.`);
    report.fail();
  }
  return report;
}

export function runComments(command, { root, paths = [], update = false }) {
  if (command === "check") return check(root, { update });
  if (!["list", "strip", "verify", "count"].includes(command)) throw usageError(`unknown comments command: ${command ?? ""}`);
  const rules = buildRules(loadBaseline(root), { root });
  if (command === "list") return list(root, paths, rules);
  if (command === "strip") return strip(root, paths, rules);
  if (command === "verify") return verify(root, paths, rules);
  return count(root, rules);
}
