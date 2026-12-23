import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import path from "node:path";
import { CliError } from "./cli-error.mjs";

export const STRICT_LANGUAGE = {
  rs: "rust", swift: "swift", kt: "kotlin", kts: "kotlin", java: "kotlin",
  ts: "js", tsx: "js", js: "js", jsx: "js", mjs: "js", cjs: "js",
  c: "c", h: "c", m: "c", mm: "c", cc: "c", cpp: "c",
  css: "css", py: "python", ps1: "powershell", psm1: "powershell", sh: "shell",
};

export const STRICT_REQUIRED = [
  { lang: "rust", test: /^\/[/*]+\s*SAFETY\b/i, why: "clippy::undocumented_unsafe_blocks reads the SAFETY line above an unsafe block" },
  { lang: "rust", test: /#\s*Safety\b/, why: "clippy::missing_safety_doc reads the section of an unsafe item" },
  { lang: "swift", test: /^\/\/\s*swift-tools-version/, why: "SwiftPM reads the first line of Package.swift" },
  { lang: "swift", test: /^\/\/\s*swiftlint:/, why: "SwiftLint directive" },
  { lang: "kotlin", test: /ktlint-|noinspection/, why: "linter directive" },
  { lang: "js", test: /^\/\/\/\s*<reference|@ts-(expect-error|ignore|nocheck|check)\b|biome-ignore|@vite-ignore|@jsxImportSource/, why: "TypeScript, Vite or Biome directive" },
  { lang: "python", test: /^#.*coding[:=]/, firstLines: 2, why: "the Python interpreter reads the encoding declaration" },
  { lang: "python", test: /^#\s*(noqa\b|type:\s*ignore\b|ruff:|pyright:)/i, why: "Ruff, mypy or Pyright directive" },
  { lang: "powershell", test: /^#requires\b/i, why: "PowerShell reads #Requires" },
];

export const STRICT_OUTSIDE = [/(^|\/)[Vv]endor\//, /(^|\/)(node_modules|[Gg]enerated|dist|target|third_party)\//, /\.d\.ts$/, /\.generated\.[a-z]+$/];

export const STRICT_DOC_DERIVE = /derive\([^)]*(Parser|Subcommand|Args|ValueEnum|JsonSchema)/;

const isWord = (c) => c !== undefined && /[A-Za-z0-9_]/.test(c);

function quotedEnd(s, i, q) {
  let j = i;
  while (j < s.length) {
    if (s[j] === "\\") { j += 2; continue; }
    if (s[j] === q) return j + 1;
    j += 1;
  }
  return j;
}

function lexPowershell(s) {
  const out = [];
  let i = 0;
  while (i < s.length) {
    const c = s[i];
    if (c === "`") { i += 2; continue; }
    if (c === "@" && (s[i + 1] === "'" || s[i + 1] === '"') && /^[ \t]*\r?\n/.test(s.slice(i + 2))) {
      const close = new RegExp(`\\n${s[i + 1]}@`);
      const m = close.exec(s.slice(i + 2));
      i = m ? i + 2 + m.index + 3 : s.length;
      continue;
    }
    if (c === "'") {
      let j = i + 1;
      while (j < s.length && !(s[j] === "'" && s[j + 1] !== "'")) j += s[j] === "'" ? 2 : 1;
      i = Math.min(j + 1, s.length);
      continue;
    }
    if (c === '"') {
      let j = i + 1;
      while (j < s.length && !(s[j] === '"' && s[j + 1] !== '"')) j += s[j] === "`" || s[j] === '"' ? 2 : 1;
      i = Math.min(j + 1, s.length);
      continue;
    }
    if (c === "<" && s[i + 1] === "#") {
      const j = s.indexOf("#>", i + 2);
      const e = j < 0 ? s.length : j + 2;
      out.push([i, e]);
      i = e;
      continue;
    }
    if (c === "#" && (i === 0 || /[\s;|&(){},=]/.test(s[i - 1]))) {
      let e = s.indexOf("\n", i);
      if (e < 0) e = s.length;
      if (s[e - 1] === "\r") e -= 1;
      out.push([i, e]);
      i = e;
      continue;
    }
    i += 1;
  }
  return out;
}

function lexCss(s) {
  const out = [];
  let i = 0;
  while (i < s.length) {
    const c = s[i];
    if (c === '"' || c === "'") { i = quotedEnd(s, i + 1, c); continue; }
    if (c === "/" && s[i + 1] === "*") {
      const j = s.indexOf("*/", i + 2);
      const e = j < 0 ? s.length : j + 2;
      out.push([i, e]);
      i = e;
      continue;
    }
    i += 1;
  }
  return out;
}

function lexShell(s) {
  const out = [];
  let i = 0;
  while (i < s.length) {
    const c = s[i];
    if (c === "'") { const j = s.indexOf("'", i + 1); i = j < 0 ? s.length : j + 1; continue; }
    if (c === '"') { i = quotedEnd(s, i + 1, '"'); continue; }
    if (c === "#" && (i === 0 || /[\s;|&(]/.test(s[i - 1]))) {
      let e = s.indexOf("\n", i);
      if (e < 0) e = s.length;
      if (s[e - 1] === "\r") e -= 1;
      if (!(i === 0 && s[1] === "!")) out.push([i, e]);
      i = e;
      continue;
    }
    i += 1;
  }
  return out;
}

const PYTHON = `
import ast, io, json, sys, tokenize
out = {}
for key, src in json.loads(sys.stdin.buffer.read().decode('utf-8')).items():
    lines = io.StringIO(src).readlines()
    starts = [0]
    for line in lines:
        starts.append(starts[-1] + len(line.encode('utf-16-le')) // 2)
    unit = lambda row, col: starts[row - 1] + len(lines[row - 1][:col].encode('utf-16-le')) // 2 if row - 1 < len(lines) else starts[-1]
    ranges = []
    try:
        for tok in tokenize.generate_tokens(io.StringIO(src).readline):
            if tok.type == tokenize.COMMENT and not (tok.start[0] == 1 and tok.string.startswith('#!')):
                ranges.append([unit(*tok.start), unit(*tok.end)])
        char = lambda row, col: len(lines[row - 1].encode('utf-8')[:col].decode('utf-8', 'replace')) if row - 1 < len(lines) else 0
        for node in ast.walk(ast.parse(src)):
            if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)) and node.body:
                first = node.body[0]
                if isinstance(first, ast.Expr) and isinstance(first.value, ast.Constant) and isinstance(first.value.value, str):
                    ranges.append([unit(first.lineno, char(first.lineno, first.col_offset)), unit(first.end_lineno, char(first.end_lineno, first.end_col_offset)), 1, 1 if len(node.body) == 1 and not isinstance(node, ast.Module) else 0])
        ranges.sort(key=lambda r: r[0])
    except (tokenize.TokenError, IndentationError, SyntaxError) as error:
        ranges = {"error": str(error)}
    out[key] = ranges
json.dump(out, sys.stdout)
`;

const POWERSHELL = `
[Console]::InputEncoding = [System.Text.UTF8Encoding]::new($false)
$in = [Console]::In.ReadToEnd() | ConvertFrom-Json
$out = @{}
foreach ($p in $in.PSObject.Properties) {
  $tokens = $null; $errors = $null
  [void][System.Management.Automation.Language.Parser]::ParseInput($p.Value, [ref]$tokens, [ref]$errors)
  $out[$p.Name] = @($tokens | Where-Object { $_.Kind -eq 'Comment' } | ForEach-Object { ,@($_.Extent.StartOffset, $_.Extent.EndOffset) })
}
$out | ConvertTo-Json -Depth 5 -Compress
`;

function external(lang, texts) {
  const keys = Object.keys(texts);
  if (!keys.length) return {};
  const input = JSON.stringify(texts);
  if (lang === "python") {
    const [exe, ...args] = process.platform === "win32" ? ["py", "-3.11", "-I", "-c", PYTHON] : ["python3", "-I", "-c", PYTHON];
    return JSON.parse(execFileSync(exe, args, { input, maxBuffer: 256 << 20, windowsHide: true }).toString("utf8"));
  }
  const shell = process.platform === "win32" ? "powershell.exe" : "pwsh";
  let out;
  try {
    out = execFileSync(shell, ["-NoProfile", "-NonInteractive", "-Command", POWERSHELL], { input, maxBuffer: 256 << 20, windowsHide: true }).toString("utf8").trim();
  } catch (error) {
    if (error?.code !== "ENOENT") throw error;
    return Object.fromEntries(keys.map((k) => [k, lexPowershell(texts[k])]));
  }
  const parsed = out ? JSON.parse(out) : {};
  for (const k of keys) parsed[k] ??= [];
  for (const k of keys) if (!Array.isArray(parsed[k])) parsed[k] = [parsed[k]].flat();
  for (const k of keys) if (parsed[k].length === 2 && typeof parsed[k][0] === "number") parsed[k] = [parsed[k]];
  return parsed;
}

export function typescriptParser(root, location) {
  const file = path.resolve(root, location, "lib", "typescript.js");
  let loaded;
  try {
    loaded = createRequire(import.meta.url)(file);
  } catch (error) {
    throw new CliError(`strict.typescript: cannot load ${file}: ${error.message}`);
  }
  if (typeof loaded?.createSourceFile !== "function") throw new CliError(`strict.typescript: ${file} has no parser API; point it at TypeScript 5 or 6`);
  return loaded;
}

function lexJs(t, s, file) {
  const ext = path.extname(file).toLowerCase();
  const kind = ext === ".tsx" ? t.ScriptKind.TSX : ext === ".ts" ? t.ScriptKind.TS : ext === ".jsx" ? t.ScriptKind.JSX : t.ScriptKind.JS;
  const sf = t.createSourceFile(file, s, t.ScriptTarget.Latest, true, kind);
  const seen = new Map();
  const add = (ranges) => { for (const r of ranges ?? []) seen.set(r.pos, [r.pos, r.end]); };
  const visit = (node) => {
    add(t.getLeadingCommentRanges(s, node.pos));
    add(t.getTrailingCommentRanges(s, node.end));
    if (node.kind === t.SyntaxKind.JsxText) return;
    for (const child of node.getChildren(sf)) visit(child);
  };
  visit(sf);
  if (s.startsWith("#!")) seen.delete(0);
  return [...seen.values()].sort((a, b) => a[0] - b[0]);
}

export function createStrict(root, settings = {}) {
  const cache = new Map();
  const parser = settings.typescript ? typescriptParser(root, settings.typescript) : null;
  const keyOf = (lang, text) => `${lang}\0${text}`;
  const prime = (entries) => {
    for (const lang of ["python", "powershell"]) {
      const texts = {};
      entries.filter((e) => e.lang === lang && !cache.has(keyOf(lang, e.text))).forEach((e, i) => { texts[i] = e.text; });
      for (const [key, ranges] of Object.entries(external(lang, texts))) cache.set(keyOf(lang, texts[key]), ranges);
    }
  };
  const comments = (lang, file, text) => {
    let ranges;
    if (lang === "css") ranges = lexCss(text);
    else if (lang === "shell") ranges = lexShell(text);
    else if (lang === "js") {
      if (!parser) return null;
      ranges = lexJs(parser, text, file);
    } else if (lang === "python" || lang === "powershell") {
      prime([{ lang, text }]);
      ranges = cache.get(keyOf(lang, text));
      if (!Array.isArray(ranges)) throw new CliError(`${file}: cannot be read for comments: ${ranges?.error ?? "no result"}`);
    } else return null;
    return ranges.map(([start, end, doc = 0, sole = 0]) => ({
      start,
      end,
      kind: doc ? "doc" : text.startsWith("/*", start) || text.startsWith("<#", start) ? "block" : "line",
      ...(sole ? { sole: true } : {}),
    }));
  };
  return { language: STRICT_LANGUAGE, prime, comments };
}
