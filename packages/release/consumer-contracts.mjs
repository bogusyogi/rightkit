import { createHash } from "node:crypto";
import { thirdPartyCargoDepsDigest, thirdPartyPnpmDepsDigest } from "./license-notice-deps.mjs";
import fs from "node:fs";
import path from "node:path";
import { loadTomlParse, rethrowIfTomlLoadError } from "./toml-parser.mjs";

const DATA_FILE = new URL("./consumer-contracts.json", import.meta.url);
let cachedData = null;
export function contractData() {
  cachedData ??= JSON.parse(fs.readFileSync(DATA_FILE, "utf8"));
  return cachedData;
}

const SKIPPED_TREE = /(^|\/)(node_modules|vendor|target)\//;
const HISTORY_TREE = /(^|\/)(evidence|release-evidence|receipts?|fixtures?|archive|audits|plans|handoffs?|reports?|provenance)\//i;
const readText = (root, rel) => { try { return fs.readFileSync(path.join(root, rel), "utf8").replace(/^﻿/, ""); } catch { return null; } };
const readBytes = (root, rel) => { try { return fs.readFileSync(path.join(root, rel)); } catch { return null; } };
const lineOf = (text, offset) => { let line = 1; for (let i = text.indexOf("\n"); i !== -1 && i < offset; i = text.indexOf("\n", i + 1)) line += 1; return line; };
const dirOf = (file) => (file.includes("/") ? file.slice(0, file.lastIndexOf("/")) : "");
const join = (dir, rel) => (dir ? `${dir}/${rel}` : rel);
const upward = (dir) => { const out = []; for (let d = dir; ; d = dirOf(d)) { out.push(d); if (d === "") return out; } };

export function versionParts(text) {
  const m = /^v?(\d+)(?:\.(\d+|x|\*))?(?:\.(\d+|x|\*))?$/i.exec(String(text).trim());
  if (!m) return null;
  const n = (s) => (s === undefined || /^[x*]$/i.test(s) ? null : Number(s));
  return [Number(m[1]), n(m[2]), n(m[3])];
}
export function compareVersions(a, b) {
  const pa = versionParts(a) ?? [0, 0, 0], pb = versionParts(b) ?? [0, 0, 0];
  for (let i = 0; i < 3; i += 1) { const d = (pa[i] ?? 0) - (pb[i] ?? 0); if (d) return Math.sign(d); }
  return 0;
}
export function selectionBelow(selected, floor) {
  const s = versionParts(selected), f = versionParts(floor);
  if (!s || !f) return false;
  for (let i = 0; i < 3; i += 1) {
    if (s[i] === null) return false;
    if (s[i] !== (f[i] ?? 0)) return s[i] < (f[i] ?? 0);
  }
  return false;
}
const pnpmRow = (table, version) => [...table].reverse().find((row) => compareVersions(version, row.pnpm) >= 0) ?? null;

function pnpmPin(root, file) {
  try { return /^pnpm@(\d+\.\d+\.\d+)/.exec(JSON.parse(readText(root, file) ?? "null")?.packageManager ?? "")?.[1] ?? null; } catch { return null; }
}

const CONFIG_FILE = /(^|\/)right-release\.config\.(?:mjs|json)$/;
const SAFE_APP = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const SAFE_VERSION = /^[A-Za-z0-9][A-Za-z0-9._+-]*$/;

export function blankJs(text) {
  let out = "";
  for (let i = 0; i < text.length;) {
    const c = text[i], next = text[i + 1];
    const keep = (s) => s.replace(/[^\n]/g, " ");
    if (c === "/" && next === "/") { const end = text.indexOf("\n", i); const stop = end < 0 ? text.length : end; out += keep(text.slice(i, stop)); i = stop; continue; }
    if (c === "/" && next === "*") { const end = text.indexOf("*/", i + 2); const stop = end < 0 ? text.length : end + 2; out += keep(text.slice(i, stop)); i = stop; continue; }
    if (c === "'" || c === '"' || c === "`") {
      let j = i + 1;
      while (j < text.length && text[j] !== c) { if (text[j] === "\\") j += 1; else if (c !== "`" && text[j] === "\n") break; j += 1; }
      out += c + keep(text.slice(i + 1, j)) + (j < text.length ? c : ""); i = j + 1; continue;
    }
    out += c; i += 1;
  }
  return out;
}

function objectKeys(skel, text, open) {
  const keys = new Map();
  let spread = false, depth = 0, expectKey = true;
  for (let i = open; i < skel.length; i += 1) {
    const c = skel[i];
    if (c === "{" || c === "[" || c === "(") { depth += 1; if (depth === 1) expectKey = true; continue; }
    if (c === "}" || c === "]" || c === ")") { depth -= 1; if (depth === 0) return { keys, spread, close: i }; continue; }
    if (depth !== 1) continue;
    if (c === ",") { expectKey = true; continue; }
    if (!expectKey || /\s/.test(c)) continue;
    expectKey = false;
    if (skel.startsWith("...", i)) { spread = true; continue; }
    const quoted = /^(['"])([^'"\n]*)\1\s*:/.exec(text.slice(i));
    if (quoted) { keys.set(quoted[2], i); continue; }
    const ident = /^([A-Za-z_$][\w$]*)\s*(?=[:,}(])/.exec(skel.slice(i));
    if (ident) keys.set(ident[1], i);
  }
  return null;
}

function defaultExportObject(skel) {
  const m = /\bexport\s+default\s+/.exec(skel);
  if (!m) return null;
  let at = m.index + m[0].length;
  const call = /^[A-Za-z_$][\w$.]*\s*\(\s*/.exec(skel.slice(at));
  if (call) at += call[0].length;
  if (skel[at] === "{") return { open: at };
  const name = /^([A-Za-z_$][\w$]*)\s*;?/.exec(skel.slice(at))?.[1];
  if (!name) return null;
  const decl = new RegExp(`\\b(?:const|let|var)\\s+${name.replace(/\$/g, "\\$")}\\s*=\\s*`).exec(skel);
  if (!decl) return null;
  const open = decl.index + decl[0].length;
  return skel[open] === "{" ? { open } : null;
}

function propertyValue(skel, text, offset) {
  const key = /^(['"]?)([A-Za-z_$][\w$-]*)\1\s*/.exec(text.slice(offset));
  if (!key) return null;
  let i = offset + key[0].length;
  if (skel[i] !== ":") return { shorthand: key[2] };
  i += 1;
  let depth = 0, j = i;
  for (; j < skel.length; j += 1) {
    const c = skel[j];
    if (c === "{" || c === "[" || c === "(") depth += 1;
    else if (c === "}" || c === "]" || c === ")") { if (depth === 0) break; depth -= 1; }
    else if (c === "," && depth === 0) break;
  }
  const raw = text.slice(i, j), lead = raw.length - raw.trimStart().length;
  return { expr: raw.trim(), at: i + lead };
}

const NON_STRING = /^(undefined|null|true|false|void\s+0|NaN|-?\d[\d_]*(\.\d+)?([eE][+-]?\d+)?|\[[^]*\]|\{[^]*\})$/;
export function staticString(skel, text, expr, seen = []) {
  const str = /^(['"])((?:[^'"\\\n]|\\.)*)\1$/.exec(expr) ?? /^(`)([^`$\\]*)`$/.exec(expr);
  if (str) return { value: str[2] };
  if (NON_STRING.test(expr)) return { bad: `${expr.length > 40 ? `${expr.slice(0, 40)}…` : expr} (not a string)` };
  const name = /^[A-Za-z_$][\w$]*$/.exec(expr)?.[0];
  if (!name) return { unsupported: `the expression \`${expr.length > 60 ? `${expr.slice(0, 60)}…` : expr}\`` };
  if (seen.includes(name) || seen.length >= 4) return { unsupported: `the name chain ${[...seen, name].join(" -> ")}` };
  if (new RegExp(`\\bimport\\b[^;]*\\b${name.replace(/\$/g, "\\$")}\\b[^;]*\\bfrom\\b`).test(skel)) return { unsupported: `\`${name}\`, an imported binding` };
  const decl = new RegExp(`\\b(const|let|var)\\s+${name.replace(/\$/g, "\\$")}\\s*=\\s*`, "g");
  for (let m; (m = decl.exec(skel));) {
    const before = skel.slice(0, m.index);
    const depth = (before.match(/[{([]/g) ?? []).length - (before.match(/[})\]]/g) ?? []).length;
    if (depth !== 0) continue;
    if (m[1] !== "const") return { unsupported: `\`${name}\`, declared with ${m[1]} (it can be reassigned)` };
    const at = m.index + m[0].length;
    let d = 0, j = at;
    for (; j < skel.length; j += 1) {
      const c = skel[j];
      if (c === "{" || c === "[" || c === "(") d += 1;
      else if (c === "}" || c === "]" || c === ")") d -= 1;
      else if ((c === ";" || c === "\n") && d === 0) break;
    }
    const resolved = staticString(skel, text, text.slice(at, j).trim(), [...seen, name]);
    return resolved.unsupported && !seen.length ? { unsupported: `\`${name}\` = ${resolved.unsupported}` } : resolved;
  }
  return { unsupported: `\`${name}\`, which has no top-level declaration in this file` };
}


export function resolveTyped(root, set, appDir, node) {
  const json = "$fromJson" in node;
  const spec = json ? node.$fromJson : node.$fromToml;
  const kind = json ? "$fromJson" : "$fromToml";
  if (!spec || typeof spec !== "object" || typeof spec.file !== "string" || (!json && typeof spec.path !== "string")) return { bad: `has a ${kind} that is not { file, ${json ? "pointer" : "path"} }` };
  const rel = spec.file.replaceAll("\\", "/");
  if (!rel.trim() || rel.startsWith("/") || /^[A-Za-z]:/.test(rel) || rel.split("/").includes("..")) return { bad: `reads ${JSON.stringify(spec.file)}, which is not a relative path inside the app` };
  const file = path.posix.normalize(join(appDir, rel));
  if (!set.has(file)) return { bad: `reads ${JSON.stringify(spec.file)}, which is not a committed file` };
  const text = readText(root, file);
  let current;
  const where = json ? (spec.pointer ?? "") : spec.path;
  if (json) {
    try { current = JSON.parse(text); } catch { return { bad: `reads ${spec.file}, which is not valid JSON` }; }
    if (where !== "") {
      if (typeof where !== "string" || !where.startsWith("/")) return { bad: `has a pointer ${JSON.stringify(where)} that is not a JSON pointer such as /version` };
      for (const raw of where.slice(1).split("/")) {
        const k = raw.replaceAll("~1", "/").replaceAll("~0", "~");
        if (!current || typeof current !== "object" || !Object.prototype.hasOwnProperty.call(current, k)) return { bad: `selects ${where}, which is not in ${spec.file}` };
        current = current[k];
      }
    }
  } else {
    const parse = loadTomlParse();
    try { current = parse(text); } catch (e) { rethrowIfTomlLoadError(e); return { bad: `reads ${spec.file}, which is not valid TOML` }; }
    for (const k of where.split(".")) {
      if (!current || typeof current !== "object" || Array.isArray(current) || !Object.prototype.hasOwnProperty.call(current, k)) return { bad: `selects ${where}, which is not in ${spec.file}` };
      current = current[k];
    }
  }
  if (typeof current !== "string") return { bad: `selects ${spec.file} ${where || "(the whole file)"}, which is ${current === null ? "null" : Array.isArray(current) ? "an array" : typeof current} (not a string)` };
  if (!current) return { bad: `selects ${spec.file} ${where}, which is an empty string` };
  return { value: current };
}

const UNSUPPORTED_BOUND = "release-config-identity proves a key only from a string literal or a top-level const bound to one in the same file";

function releaseConfigIdentity({ root, files }) {
  const out = [];
  const set = new Set(files);
  for (const file of files.filter((f) => CONFIG_FILE.test(f) && !SKIPPED_TREE.test(f))) {
    const text = readText(root, file);
    if (text === null) continue;
    const add = (key, line, why) => out.push({
      file, subject: key, problem: `${file}:${line} ${why}: right-release build refuses it ("release config must expose app and version", build-release.mjs) after install, before it compiles`,
      fix: `export a top-level ${key} string (a literal, a top-level const string, or in right-release.config.json a $fromJson/$fromToml node)`,
    });
    const unsupported = (key, line, what) => out.push({
      file, subject: `${key}:unsupported`, problem: `${file}:${line} UNSUPPORTED: \`${key}\` is ${what}; ${UNSUPPORTED_BOUND}, so it is not proven present (right-release build refuses a missing one)`,
      fix: `make ${key} a string literal or a top-level const string, or move the config to right-release.config.json with { "$fromToml": { "file": ..., "path": ... } }`,
    });
    if (file.endsWith(".json")) {
      let config;
      try { config = JSON.parse(text); } catch { continue; }
      if (!config || typeof config !== "object" || Array.isArray(config) || !("schema" in config)) continue;
      for (const key of ["app", "version"]) {
        const value = config[key];
        if (value && typeof value === "object" && !Array.isArray(value) && ("$fromJson" in value || "$fromToml" in value)) {
          const r = resolveTyped(root, set, dirOf(file), value);
          if (r.unsupported) unsupported(key, 1, r.unsupported);
          else if (r.bad) add(key, 1, `"${key}" ${r.bad}`);
          else if (!(key === "app" ? SAFE_APP : SAFE_VERSION).test(r.value)) add(key, 1, `"${key}" resolves to ${JSON.stringify(r.value)}, which is not a safe release-id component`);
          continue;
        }
        if (typeof value === "string" && value.includes("{{")) continue;
        if (typeof value !== "string" || !value) add(key, 1, `has no top-level "${key}" string (found ${JSON.stringify(value ?? null)})`);
        else if (!(key === "app" ? SAFE_APP : SAFE_VERSION).test(value)) add(key, 1, `"${key}": ${JSON.stringify(value)} is not a safe release-id component`);
      }
      continue;
    }
    const skel = blankJs(text);
    const target = defaultExportObject(skel);
    const declaresSchema = /\bschema\s*:/.test(skel);
    if (!target) { if (declaresSchema) unsupported("default", 1, "exported in a form this reader cannot follow (not an object literal, a wrapped one, or a const bound to one)"); continue; }
    const literal = objectKeys(skel, text, target.open);
    if (!literal) continue;
    if (!literal.keys.has("schema")) continue;
    for (const key of ["app", "version"]) {
      if (!literal.keys.has(key)) {
        if (literal.spread) unsupported(key, lineOf(text, target.open), "absent from the literal, which spreads another object that may or may not supply it");
        else add(key, lineOf(text, target.open), `the default export has no top-level \`${key}\``);
        continue;
      }
      const at = literal.keys.get(key);
      const prop = propertyValue(skel, text, at);
      const resolved = !prop ? { unsupported: "an unreadable property" } : staticString(skel, text, prop.shorthand ?? prop.expr);
      if (resolved.unsupported) unsupported(key, lineOf(text, at), resolved.unsupported);
      else if (resolved.bad) add(key, lineOf(text, at), `\`${key}\` is ${resolved.bad}`);
      else if (!resolved.value) add(key, lineOf(text, at), `\`${key}\` is an empty string`);
      else if (!(key === "app" ? SAFE_APP : SAFE_VERSION).test(resolved.value)) add(key, lineOf(text, at), `\`${key}: ${JSON.stringify(resolved.value)}\` is not a safe release-id component`);
    }
  }
  return out;
}

const WORKFLOW = /^\.github\/workflows\/[^/]+\.ya?ml$/;
const unquote = (s) => s.replace(/\s+#.*$/, "").trim().replace(/^(['"])(.*)\1$/, "$2");

export function workflowJobs(text) {
  const lines = text.split(/\r?\n/).map((t, i) => ({ no: i + 1, text: t }));
  const jobsAt = lines.findIndex((l) => /^jobs:\s*(#.*)?$/.test(l.text));
  if (jobsAt < 0) return [];
  const indent = (t) => /^ */.exec(t)[0].length;
  const body = [];
  for (const l of lines.slice(jobsAt + 1)) { if (/^\S/.test(l.text)) break; body.push(l); }
  const content = body.filter((l) => l.text.trim() && !/^\s*#/.test(l.text));
  if (!content.length) return [];
  const jobIndent = indent(content[0].text);
  const jobs = [];
  for (const l of content) {
    if (indent(l.text) === jobIndent && /^\s*[\w-]+:\s*(#.*)?$/.test(l.text)) jobs.push({ id: l.text.trim().replace(/:.*$/, ""), line: l.no, lines: [] });
    else jobs.at(-1)?.lines.push(l);
  }
  for (const job of jobs) {
    job.steps = [];
    let dash = null;
    for (const l of job.lines) {
      const m = /^(\s*)-\s/.exec(l.text);
      if (m && (dash === null || m[1].length === dash)) { dash = m[1].length; job.steps.push({ line: l.no, lines: [{ no: l.no, text: l.text.slice(dash + 2) }] }); continue; }
      if (dash !== null && indent(l.text) <= dash) { dash = null; continue; }
      job.steps.at(-1)?.lines.push(l);
    }
  }
  return jobs;
}
const stepValue = (step, key) => {
  for (const l of step.lines) { const m = new RegExp(`^\\s*${key}:\\s*(.*)$`).exec(l.text); if (m) return { value: unquote(m[1]), line: l.no }; }
  return null;
};

function pnpmNodeFloor({ root, files }) {
  const data = contractData().pnpm;
  const pins = files.filter((f) => /(^|\/)package\.json$/.test(f) && !SKIPPED_TREE.test(f)).map((f) => ({ file: f, pnpm: pnpmPin(root, f) })).filter((p) => p.pnpm);
  const floors = pins.map((p) => ({ ...p, node: pnpmRow(data.nodeFloor, p.pnpm)?.node })).filter((p) => p.node);
  if (!floors.length) return [];
  const need = floors.reduce((a, b) => (compareVersions(b.node, a.node) > 0 ? b : a));
  const why = `${need.file} pins pnpm ${need.pnpm} (packageManager), which requires Node ${need.node}; on an older Node pnpm stops before installing ("No such built-in module: node:sqlite")`;
  const out = [];
  for (const file of files.filter((f) => WORKFLOW.test(f))) {
    const text = readText(root, file);
    if (text === null) continue;
    for (const job of workflowJobs(text)) {
      const usesPnpm = job.steps.some((s) => /pnpm\/action-setup@/.test(stepValue(s, "uses")?.value ?? "") || /(^|[\s;&|(])pnpm(\s|$)/m.test(s.lines.map((l) => l.text).join("\n")));
      if (!usesPnpm) continue;
      for (const step of job.steps) {
        if (!/^actions\/setup-node@/.test(stepValue(step, "uses")?.value ?? "")) continue;
        let selected = stepValue(step, "node-version");
        const versionFile = stepValue(step, "node-version-file");
        if (!selected && versionFile && files.includes(versionFile.value)) selected = { value: (readText(root, versionFile.value) ?? "").trim().split(/\s+/)[0], line: versionFile.line };
        if (!selected || !selectionBelow(selected.value, need.node)) continue;
        out.push({ file, subject: `${job.id}:node-${selected.value}`, problem: `${file}:${selected.line} job ${job.id} sets up Node ${selected.value} and runs pnpm: ${why}`, fix: `select Node ${need.node} or later in that setup-node step (or pin a pnpm whose engines accept the Node it uses)` });
      }
    }
  }
  for (const file of files.filter((f) => /(^|\/)\.(node-version|nvmrc)$/.test(f) && !SKIPPED_TREE.test(f))) {
    const selected = (readText(root, file) ?? "").trim().split(/\s+/)[0];
    if (selectionBelow(selected, need.node)) out.push({ file, subject: `node-${selected}`, problem: `${file}:1 selects Node ${selected}: ${why}`, fix: `select Node ${need.node} or later` });
  }
  return out;
}

const CRATES_IO = /^(registry\+https:\/\/github\.com\/rust-lang\/crates\.io-index|sparse\+https:\/\/index\.crates\.io\/)$/;

export function lockPackages(text) {
  const out = [];
  const re = /^\[\[package\]\]\s*$/gm;
  let m;
  while ((m = re.exec(text))) {
    const end = text.indexOf("\n[", m.index + 1);
    const block = text.slice(m.index, end < 0 ? text.length : end);
    const field = (k) => new RegExp(`^${k}\\s*=\\s*"([^"]*)"`, "m").exec(block)?.[1] ?? null;
    out.push({ name: field("name"), version: field("version"), source: field("source"), line: lineOf(text, m.index) });
  }
  return out;
}

export function toolchainChannel(text) {
  const toml = /^\s*channel\s*=\s*"([^"]+)"/m.exec(text);
  if (toml) return toml[1].trim();
  const legacy = text.trim();
  return /^[\w.-]+$/.test(legacy) ? legacy : null;
}

function rustDependencyMsrv({ root, files }) {
  const table = contractData().cratesRustVersion.crates;
  const set = new Set(files);
  const out = [];
  for (const lock of files.filter((f) => /(^|\/)Cargo\.lock$/.test(f) && !SKIPPED_TREE.test(f))) {
    const toolchainFile = upward(dirOf(lock)).flatMap((d) => [join(d, "rust-toolchain.toml"), join(d, "rust-toolchain")]).find((f) => set.has(f));
    if (!toolchainFile) continue;
    const channel = toolchainChannel(readText(root, toolchainFile) ?? "");
    if (!channel || !versionParts(channel)) continue;
    const text = readText(root, lock);
    if (text === null) continue;
    for (const pkg of lockPackages(text)) {
      if (!pkg.source || !CRATES_IO.test(pkg.source)) continue;
      const required = table[pkg.name]?.[pkg.version];
      if (!required || !selectionBelow(channel, required)) continue;
      out.push({
        file: lock, subject: `${pkg.name}@${pkg.version}`,
        problem: `${lock}:${pkg.line} resolves ${pkg.name} ${pkg.version}, which requires rustc ${required} (crates.io rust_version), but ${toolchainFile} selects ${channel}: cargo refuses it ("rustc ${channel} is not supported by the following packages")`,
        fix: `raise ${toolchainFile} to ${required} or later, or lock a ${pkg.name} version whose rust-version ${channel} meets`,
      });
    }
  }
  return out;
}

export function workspaceReleaseAge(text) {
  const lines = (text ?? "").split(/\r?\n/);
  let minutes = null;
  const exclude = [];
  for (let i = 0; i < lines.length; i += 1) {
    const age = /^minimumReleaseAge:\s*(.+)$/.exec(lines[i]);
    if (age) { const n = Number(unquote(age[1])); if (Number.isFinite(n)) minutes = n; continue; }
    const ex = /^minimumReleaseAgeExclude:\s*(.*)$/.exec(lines[i]);
    if (!ex) continue;
    const inline = unquote(ex[1]);
    if (inline.startsWith("[")) { for (const item of inline.replace(/^\[|\]$/g, "").split(",")) if (item.trim()) exclude.push(unquote(item)); continue; }
    if (inline) { exclude.push(inline); continue; }
    for (let j = i + 1; j < lines.length && (/^\s+-\s/.test(lines[j]) || !lines[j].trim() || /^\s+#/.test(lines[j])); j += 1) {
      const item = /^\s+-\s+(.+)$/.exec(lines[j]);
      if (item) exclude.push(unquote(item[1]));
    }
  }
  return { minutes, exclude };
}

export function excluded(entries, name, version) {
  return entries.some((entry) => {
    const at = entry.lastIndexOf("@");
    const pattern = at > 0 ? entry.slice(0, at) : entry;
    const versions = at > 0 ? entry.slice(at + 1).split("||").map((v) => v.trim()) : null;
    const re = new RegExp(`^${pattern.split("*").map((s) => s.replace(/[.+?^${}()|[\]\\]/g, "\\$&")).join(".*")}$`);
    return re.test(name) && (!versions || versions.includes(version));
  });
}

export function pnpmLockPackages(text) {
  const out = [];
  const lines = text.split(/\r?\n/);
  const start = lines.findIndex((l) => /^packages:\s*$/.test(l));
  if (start < 0) return out;
  for (let i = start + 1; i < lines.length && !/^\S/.test(lines[i]); i += 1) {
    const m = /^ {2}(['"]?)((?:@[^@/'"\s]+\/)?[^@'"\s]+)@([^('"\s:]+)(?:\([^'"]*\))?\1:\s*$/.exec(lines[i]);
    if (m) out.push({ name: m[2], version: m[3], line: i + 1 });
  }
  return out;
}

function releaseAge({ root, files, now = new Date(), registry = contractData().npmPublishTimes.packages }) {
  const out = [];
  const set = new Set(files);
  for (const lock of files.filter((f) => /(^|\/)pnpm-lock\.yaml$/.test(f) && !SKIPPED_TREE.test(f))) {
    const dir = dirOf(lock);
    const workspaceFile = join(dir, "pnpm-workspace.yaml");
    const policy = workspaceReleaseAge(set.has(workspaceFile) ? readText(root, workspaceFile) : "");
    let minutes = policy.minutes, from = `${workspaceFile} minimumReleaseAge`;
    if (minutes === null) {
      const pinFile = upward(dir).map((d) => join(d, "package.json")).find((f) => set.has(f) && pnpmPin(root, f));
      const row = pinFile ? pnpmRow(contractData().pnpm.defaultMinimumReleaseAge, pnpmPin(root, pinFile)) : null;
      if (!row) continue;
      minutes = row.minutes; from = `the pnpm ${pnpmPin(root, pinFile)} default (${pinFile} packageManager)`;
    }
    if (!(minutes > 0)) continue;
    const cutoff = new Date(now.getTime() - minutes * 60 * 1000);
    const text = readText(root, lock);
    if (text === null) continue;
    for (const pkg of pnpmLockPackages(text)) {
      const published = registry[pkg.name]?.[pkg.version];
      if (!published || new Date(published) <= cutoff || excluded(policy.exclude, pkg.name, pkg.version)) continue;
      out.push({
        file: lock, subject: `${pkg.name}@${pkg.version}`,
        problem: `${lock}:${pkg.line} ${pkg.name}@${pkg.version} was published at ${published}, within the minimumReleaseAge cutoff (${cutoff.toISOString()}; ${minutes} minutes from ${from}): pnpm install --frozen-lockfile refuses it (ERR_PNPM_MINIMUM_RELEASE_AGE_VIOLATION)`,
        fix: `wait until ${new Date(new Date(published).getTime() + minutes * 60 * 1000).toISOString()}, or add the reviewed exact version '${pkg.name}@${pkg.version}' to minimumReleaseAgeExclude in ${workspaceFile}`,
      });
    }
  }
  return out;
}

const NOTICE_FILE = /(^|\/)[^/]*(notice|licen[cs]e|third[-_ ]?party)[^/]*\.(html?|md|txt)$/i;
export const isJudgedNotice = (file) => NOTICE_FILE.test(file) && !SKIPPED_TREE.test(file) && !HISTORY_TREE.test(file);
const LOCK_NAME = String.raw`(?:[\w.-]+\/)*(?:pnpm-lock\.yaml|Cargo\.lock|package-lock\.json|yarn\.lock|bun\.lock)`;
export const LOCK_DIGEST = new RegExp(String.raw`` + "`?(" + LOCK_NAME + ")`?" + String.raw`\s+sha256(?:=|[ \t]+)` + "`?" + String.raw`([0-9a-f]{64})\b`, "g");
export const LOCK_DEPS_DIGEST = new RegExp(String.raw`` + "`?(" + LOCK_NAME + ")`?" + String.raw`\s+deps-sha256(?:=|[ \t]+)` + "`?" + String.raw`([0-9a-f]{64})\b`, "g");
const LOCK_LINE = new RegExp(`(${LOCK_NAME})`);
const HEX64 = /\b[0-9a-fA-F]{64}\b/g;

function snapshotHashFiles(root, set, notice) {
  for (const dir of upward(dirOf(notice))) {
    const configFile = join(dir, "legal-snapshot.config.json");
    if (!set.has(configFile)) continue;
    try {
      const config = JSON.parse(readText(root, configFile));
      const output = config?.notices?.path && path.posix.normalize(join(dir, join(config.legalDir ?? "legal", config.notices.path)));
      // notices.copies: further renderings of the same notice (a site's public bundle, its src/legal copy), relative to the
      // config's directory, judged against the same hashes. Each copy is named; nothing else under the directory is covered.
      const copies = Array.isArray(config?.notices?.copies) ? config.notices.copies.filter((f) => typeof f === "string").map((f) => path.posix.normalize(join(dir, f))) : [];
      if (output !== notice && !copies.includes(notice)) return [];
      return Object.values(config.notices.hashes ?? {}).filter((f) => typeof f === "string").map((f) => path.posix.normalize(join(dir, f)));
    } catch { return []; }
  }
  return [];
}

function noticeLockDigest({ root, files }) {
  const set = new Set(files);
  const out = [];
  const digests = new Map();
  const depsDigests = new Map();
  const digest = (file) => {
    if (!digests.has(file)) { const bytes = readBytes(root, file); digests.set(file, bytes && createHash("sha256").update(bytes).digest("hex")); }
    return digests.get(file);
  };
  const depsDigest = (file) => {
    if (!depsDigests.has(file)) {
      const bytes = readBytes(root, file);
      if (!bytes) depsDigests.set(file, null);
      else if (file.endsWith("Cargo.lock")) depsDigests.set(file, thirdPartyCargoDepsDigest(bytes.toString("utf8")));
      else if (file.endsWith("pnpm-lock.yaml")) depsDigests.set(file, thirdPartyPnpmDepsDigest(bytes.toString("utf8")));
      else depsDigests.set(file, createHash("sha256").update(bytes).digest("hex"));
    }
    return depsDigests.get(file);
  };
  for (const file of files.filter(isJudgedNotice)) {
    const text = readText(root, file);
    if (text === null) continue;
    const declared = snapshotHashFiles(root, set, file);
    const seen = new Set();
    const consumed = new Set();
    for (const [pattern, mode] of [[LOCK_DIGEST, "raw"], [LOCK_DEPS_DIGEST, "deps"]]) {
      for (const m of text.matchAll(pattern)) {
        const [, ref, recorded] = m;
        consumed.add(m.index + m[0].lastIndexOf(recorded));
        const line = lineOf(text, m.index);
        const lock = declared.includes(ref) ? ref
          : declared.find((f) => f.endsWith(`/${ref}`)) ?? upward(dirOf(file)).map((d) => join(d, ref)).find((f) => set.has(f));
        if (!lock || !set.has(lock)) {
          out.push({ file, subject: `${ref}:unresolved`, problem: `${file}:${line} UNSUPPORTED: records ${ref} ${mode === "deps" ? "deps-sha256" : "sha256"} ${recorded}, but no committed ${ref} at or above ${dirOf(file) || "."} (nor in a legal-snapshot notices.hashes entry) can be compared, so its freshness is not proven`, fix: `commit the lock the notice was generated from beside the app, or regenerate the notice from the lock that is committed` });
          continue;
        }
        if (seen.has(`${mode}|${lock}|${recorded}`)) continue;
        seen.add(`${mode}|${lock}|${recorded}`);
        const actual = mode === "deps" ? depsDigest(lock) : digest(lock);
        if (actual === recorded) continue;
        out.push({
          file, subject: lock,
          problem: `${file}:${line} records ${ref} ${mode === "deps" ? "deps-sha256" : "sha256"} ${recorded}, but the committed ${lock} hashes to ${actual}: the notice was generated from another ${mode === "deps" ? "third-party dependency set" : "lockfile"}`,
          fix: `regenerate the notice from the committed ${lock} (the app's notice generator) and commit both together`,
        });
      }
    }
    const lines = text.split("\n");
    let offset = 0;
    for (let i = 0; i < lines.length; offset += lines[i].length + 1, i += 1) {
      if (!LOCK_LINE.test(lines[i])) continue;
      let previous = 0;
      for (const hex of lines[i].matchAll(HEX64)) {
        const segment = lines[i].slice(previous, hex.index);
        previous = hex.index + hex[0].length;
        if (consumed.has(offset + hex.index)) continue;
        const owner = [...segment.matchAll(/[\w./-]+\.[A-Za-z]+/g)].at(-1)?.[0] ?? "";
        if (!LOCK_LINE.test(owner)) continue;
        out.push({ file, subject: `${owner}:format:${i + 1}`, problem: `${file}:${i + 1} UNSUPPORTED: a sha256-length digest after ${owner} in a form this rule does not read (it reads the generated \`<lock> sha256=<hex>\` and \`<lock> sha256 <hex>\`), so its freshness is not proven`, fix: "write the digest as `<lock> sha256=<hex>` or `<lock> sha256 <hex>` (what @rightkit/legal legal-snapshot and right-release license-notices write), or regenerate the notice with them" });
        break;
      }
    }
  }
  return out;
}

export function docCommentBareCrs(text) {
  const found = [];
  const lines = text.split("\n");
  let block = false;
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i].endsWith("\r") ? lines[i].slice(0, -1) : lines[i];
    const lineDoc = /^\s*\/\/(\/(?!\/)|!)/.test(line);
    let doc = block || lineDoc;
    if (!block) { const open = /\/\*(\*(?![*/])|!)/.exec(line); if (open && !lineDoc) { doc = true; block = !line.slice(open.index + 3).includes("*/"); } }
    else if (line.includes("*/")) block = false;
    if (!doc) continue;
    for (let at = line.indexOf("\r"); at !== -1; at = line.indexOf("\r", at + 1)) found.push({ line: i + 1, column: at + 1 });
  }
  return found;
}

function docCommentBareCr({ root, files }) {
  const out = [];
  for (const file of files.filter((f) => f.endsWith(".rs") && !SKIPPED_TREE.test(f))) {
    const bytes = readBytes(root, file);
    if (!bytes || !bytes.includes(13)) continue;
    for (const hit of docCommentBareCrs(bytes.toString("latin1"))) {
      out.push({ file, subject: `line-${hit.line}`, problem: `${file}:${hit.line}:${hit.column} a carriage return that ends no line sits inside a doc comment: rustc refuses the file ("bare CR not allowed in doc-comment")`, fix: "remove the stray \\r byte (a backslash path such as bridge\\relay.json written through a tool that read \\r as an escape); write a literal backslash instead" });
    }
  }
  return out;
}

export const CONSUMER_CONTRACT_RULES = Object.freeze([
  { id: "release-config-identity", gap: "CA-01", run: releaseConfigIdentity },
  { id: "pnpm-node-floor", gap: "CA-05", run: pnpmNodeFloor },
  { id: "rust-dependency-msrv", gap: "CA-05", run: rustDependencyMsrv },
  { id: "release-age", gap: "CA-06", run: releaseAge },
  { id: "notice-lock-digest", gap: "CA-14", run: noticeLockDigest },
  { id: "doc-comment-bare-cr", gap: "CA-15", run: docCommentBareCr },
]);
