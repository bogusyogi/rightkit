import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { CliError, Report, usageError } from "./cli-error.mjs";

export const BASELINE_PATH = "ci/text-baseline.json";
export const BASELINE_RULE = "agent-facing prose has a byte budget; a number here may only fall";

export const DEFAULT_GLOBS = [
  "**/AGENTS.md",
  "**/CLAUDE.md",
  "**/AGENTS.override.md",
  "**/SKILL.md",
  ".cursor/rules/**",
  "docs/agent-rules/**/*.md",
];

export const REF_EXTENSIONS = new Set([
  "md", "mdx", "mjs", "cjs", "js", "jsx", "ts", "tsx", "json", "jsonc", "toml", "yaml", "yml", "rs", "py", "sh", "ps1",
  "swift", "kt", "kts", "c", "h", "m", "mm", "css", "scss", "html", "txt", "lock", "cfg", "ini", "plist", "xml", "sql",
  "rb", "go", "java", "gradle",
]);

export const MIN_BULLET_LENGTH = 20;

const EXCLUDED_DIRS = /(^|\/)(node_modules|vendor|Vendor|third_party)\//;
const REF_FORBIDDEN = /[<>{}$*?|=()[\]^"'\\@,;~]/;
const WORD_SLASH_WORD = /^[a-z]+\/[a-z]+$/;
const BARE_JS_NAME = /^[A-Za-z0-9]+\.js$/;

export function globToRegExp(glob) {
  let source = "";
  for (let i = 0; i < glob.length; i += 1) {
    const c = glob[i];
    if (c === "*" && glob[i + 1] === "*") {
      if (glob[i + 2] === "/") {
        source += "(?:.*/)?";
        i += 2;
      } else {
        source += ".*";
        i += 1;
      }
    } else if (c === "*") source += "[^/]*";
    else if (c === "?") source += "[^/]";
    else source += c.replace(/[.+^${}()|[\]\\]/g, "\\$&");
  }
  return new RegExp(`^${source}$`);
}

function walk(root, dir, out) {
  for (const entry of readdirSync(path.join(root, dir), { withFileTypes: true })) {
    if (entry.name === ".git" || entry.name === "node_modules") continue;
    const rel = dir ? `${dir}/${entry.name}` : entry.name;
    if (entry.isDirectory()) walk(root, rel, out);
    else if (entry.isFile()) out.push(rel);
  }
}

export function listRepoFiles(root) {
  let files;
  try {
    const listing = execFileSync("git", ["-C", root, "-c", "core.quotepath=off", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], {
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
    });
    files = listing.split("\0").filter(Boolean);
  } catch {
    files = [];
    walk(root, "", files);
  }
  return [...new Set(files)].filter((f) => !EXCLUDED_DIRS.test(f) && existsSync(path.join(root, f))).sort();
}

export function proseFiles(files, include = []) {
  const matchers = [...DEFAULT_GLOBS, ...include].map(globToRegExp);
  return files.filter((f) => matchers.some((re) => re.test(f)));
}

function stringArray(value, key) {
  if (value === undefined) return undefined;
  if (!Array.isArray(value) || value.some((x) => typeof x !== "string")) throw new CliError(`${BASELINE_PATH}: ${key} must be an array of strings`);
  return value;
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
  for (const [name, bytes] of Object.entries(value.files)) {
    if (!Number.isInteger(bytes) || bytes < 0) throw new CliError(`${BASELINE_PATH}: ${name} is not a whole number`);
  }
  if (!Number.isInteger(value.total) || value.total < 0) throw new CliError(`${BASELINE_PATH}: total is not a whole number`);
  const ignoreRefs = stringArray(value.ignoreRefs, "ignoreRefs");
  for (const pattern of ignoreRefs ?? []) {
    try {
      new RegExp(pattern);
    } catch (error) {
      throw new CliError(`${BASELINE_PATH}: invalid ignoreRefs pattern ${pattern}: ${error.message}`);
    }
  }
  return {
    files: value.files,
    total: value.total,
    include: stringArray(value.include, "include"),
    generated: stringArray(value.generated, "generated"),
    ignoreRefs,
  };
}

export function renderBaseline(total, files, extra = {}) {
  const sorted = Object.fromEntries(Object.entries(files).sort(([a], [b]) => (a < b ? -1 : 1)));
  const body = { rule: BASELINE_RULE, total, files: sorted };
  for (const key of ["include", "generated", "ignoreRefs"]) if (extra[key]) body[key] = extra[key];
  return `${JSON.stringify(body, null, 1)}\n`;
}

export function measure(root, files) {
  const sizes = {};
  for (const f of files) sizes[f] = readFileSync(path.join(root, f)).length;
  return sizes;
}

export function proseLines(text) {
  const out = [];
  let fence = null;
  text.split(/\r?\n/).forEach((line, index) => {
    const mark = /^\s*(```+|~~~+)/.exec(line);
    if (mark) {
      if (fence === null) fence = mark[1][0];
      else if (mark[1][0] === fence) fence = null;
      return;
    }
    if (fence === null) out.push({ line: index + 1, text: line });
  });
  return out;
}

function refCandidate(raw) {
  let ref = raw.trim();
  if (!ref || /\s/.test(ref) || REF_FORBIDDEN.test(ref)) return null;
  ref = ref.replace(/#.*$/, "").replace(/:\d+(-\d+)?$/, "");
  if (!ref || ref.includes(":") || ref.includes("//") || ref.includes("...") || ref.includes("\u2026")) return null;
  if (ref.startsWith("/") || ref.startsWith("-")) return null;
  ref = ref.replace(/\/+$/, "");
  if (!ref || ref === "." || ref === "..") return null;
  const last = ref.slice(ref.lastIndexOf("/") + 1);
  const ext = last.includes(".") ? last.slice(last.lastIndexOf(".") + 1) : "";
  const hasExt = REF_EXTENSIONS.has(ext);
  if (!ref.includes("/") && !hasExt) return null;
  if (!ref.includes("/") && (!/^[A-Za-z0-9_.-]+$/.test(ref) || BARE_JS_NAME.test(ref))) return null;
  return { ref, hasExt };
}

export function deadRefs(root, file, text, context) {
  const found = [];
  const ignore = (context.ignoreRefs ?? []).map((p) => new RegExp(p));
  const dir = path.posix.dirname(file);
  for (const { line, text: body } of proseLines(text)) {
    for (const match of body.matchAll(/`([^`\n]+)`/g)) {
      const candidate = refCandidate(match[1]);
      if (!candidate) continue;
      const { ref, hasExt } = candidate;
      if (ignore.some((re) => re.test(ref) || re.test(match[1].trim()))) continue;
      if (!hasExt && WORD_SLASH_WORD.test(ref) && !existsSync(path.join(root, ref.split("/")[0]))) continue;
      const places = [path.join(root, ref), path.join(root, dir, ref)];
      if (places.some((p) => existsSync(p))) continue;
      if (!ref.includes("/") && context.basenames.has(ref)) continue;
      found.push({ file, line, ref });
    }
  }
  return found;
}

export function normaliseBullet(text) {
  return text.toLowerCase().replace(/\s+/g, " ").trim();
}

export function duplicateBullets(entries) {
  const seen = new Map();
  for (const { file, text } of entries) {
    for (const { line, text: body } of proseLines(text)) {
      const m = /^\s*- (.+)$/.exec(body);
      if (!m) continue;
      const key = normaliseBullet(m[1]);
      if (key.length < MIN_BULLET_LENGTH) continue;
      if (!seen.has(key)) seen.set(key, []);
      seen.get(key).push({ file, line });
    }
  }
  const out = [];
  for (const [bullet, places] of seen) {
    if (new Set(places.map((p) => p.file)).size >= 2) out.push({ bullet, places });
  }
  return out.sort((a, b) => (a.bullet < b.bullet ? -1 : 1));
}

function generatedSet(files, baseline) {
  const matchers = (baseline?.generated ?? []).map(globToRegExp);
  return new Set(files.filter((f) => matchers.some((re) => re.test(f))));
}

function survey(root, baseline) {
  const all = listRepoFiles(root);
  const prose = proseFiles(all, baseline?.include ?? []);
  const sizes = measure(root, prose);
  const total = Object.values(sizes).reduce((a, b) => a + b, 0);
  return { all, prose, sizes, total, generated: generatedSet(prose, baseline) };
}

export function check(root, { update = false } = {}) {
  const baseline = loadBaseline(root);
  const { all, prose, sizes, total, generated } = survey(root, baseline);
  const report = new Report();
  const allowed = baseline?.files ?? {};
  const known = (file) => Object.hasOwn(allowed, file);
  const over = Object.entries(sizes).filter(([file, n]) => !known(file) || n > allowed[file]);
  const totalOver = baseline !== null && total > baseline.total;
  const describeOver = (tag) => {
    for (const [file, n] of over) {
      report.errLine(known(file) ? `${tag} ${file}: ${allowed[file]} bytes allowed, ${n} found` : `${tag} ${file}: ${n} bytes, not in the baseline`);
    }
    if (totalOver) report.errLine(`${tag} total: ${baseline.total} bytes allowed, ${total} found`);
  };
  if (update) {
    if (baseline && (over.length || totalOver)) {
      describeOver("RAISED");
      report.errLine("the baseline only goes down; shorten the prose first");
      report.fail();
      return report;
    }
    const target = path.join(root, BASELINE_PATH);
    mkdirSync(path.dirname(target), { recursive: true });
    writeFileSync(target, renderBaseline(total, sizes, { include: baseline?.include, generated: baseline?.generated, ignoreRefs: baseline?.ignoreRefs }));
    report.outLine(`baseline written: ${total} bytes in ${prose.length} prose files`);
  } else if (!baseline) {
    report.errLine(`no ${BASELINE_PATH}; run docs check --update once`);
    report.fail();
    return report;
  } else {
    describeOver("OVER");
    const allowedTotal = baseline.total;
    report.outLine(`${total} bytes in ${prose.length} prose files; the baseline allows ${allowedTotal}`);
    if (over.length || totalOver) report.fail();
  }
  const basenames = new Set(all.map((f) => f.slice(f.lastIndexOf("/") + 1)));
  const context = { basenames, ignoreRefs: baseline?.ignoreRefs };
  const texts = prose.map((file) => ({ file, text: readFileSync(path.join(root, file), "utf8") }));
  let dead = 0;
  for (const { file, text } of texts) {
    for (const hit of deadRefs(root, file, text, context)) {
      dead += 1;
      report.errLine(`DEAD ${hit.file}:${hit.line}: \`${hit.ref}\` does not exist`);
    }
  }
  const dupes = duplicateBullets(texts.filter((t) => !generated.has(t.file)));
  for (const dupe of dupes) {
    report.errLine(`DUPLICATE "${dupe.bullet.slice(0, 80)}": ${dupe.places.map((p) => `${p.file}:${p.line}`).join(", ")}`);
  }
  if (dead) report.errLine(`${dead} reference(s) point at a path that does not exist`);
  if (dupes.length) report.errLine(`${dupes.length} bullet(s) appear in more than one source file; keep each rule in one place`);
  if (dead || dupes.length) report.fail();
  return report;
}

function readsFile(root) {
  let common;
  try {
    common = execFileSync("git", ["-C", root, "rev-parse", "--git-common-dir"], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  } catch {
    return null;
  }
  return path.join(path.resolve(root, common), "legion", "reads.jsonl");
}

function readPaths(root, file) {
  const seen = new Set();
  for (const line of readFileSync(file, "utf8").split("\n")) {
    if (!line.trim()) continue;
    let value;
    try {
      value = JSON.parse(line);
    } catch {
      continue;
    }
    if (!value || typeof value.path !== "string") continue;
    let p = value.path.replace(/\\/g, "/");
    if (path.isAbsolute(value.path)) p = path.relative(root, value.path).split(path.sep).join("/");
    seen.add(p.replace(/^\.\//, ""));
  }
  return seen;
}

export function report(root) {
  const baseline = loadBaseline(root);
  const { prose, sizes, total, generated } = survey(root, baseline);
  const allowed = baseline?.files ?? {};
  const files = prose.map((file) => ({
    path: file,
    bytes: sizes[file],
    budget: Object.hasOwn(allowed, file) ? allowed[file] : null,
    headroom: Object.hasOwn(allowed, file) ? allowed[file] - sizes[file] : null,
    generated: generated.has(file),
  }));
  const out = {
    root,
    files,
    total,
    budget: baseline ? { total: baseline.total, headroom: baseline.total - total } : null,
    reads: null,
  };
  const reads = readsFile(root);
  if (reads && existsSync(reads)) {
    const seen = readPaths(root, reads);
    out.reads = { file: reads, zeroReads: prose.filter((f) => !seen.has(f)) };
  }
  const result = new Report();
  result.outLine(JSON.stringify(out, null, 2));
  return result;
}

export function runDocs(command, { root, update = false }) {
  if (command === "check") return check(root, { update });
  if (command === "report") return report(root);
  throw usageError(`unknown docs command: ${command ?? ""}`);
}
