// The Rust half of @rightkit/lint: checks every Cargo workspace in a repository
// against the rule set in rules/rust.toml, and can write the missing entries.
//
// A repository passes when, for every Cargo workspace it builds:
//   - the root manifest's [workspace.lints.<group>] carries every rule entry at
//     least as strict as the rule (forbid > deny > warn > allow);
//   - every member crate either opts in with `[lints] workspace = true`, or is
//     declared an owner or FFI crate and carries its own complete table;
//   - every clippy.toml clippy reads for a member carries every rule key and
//     every banned method (clippy reads the nearest clippy.toml, so a crate's
//     own file replaces the root one, and must be complete too);
//   - no tracked Rust file or manifest holds a lint waiver (waivers.mjs).
// A standalone crate (a [package] that no workspace lists) is checked the same
// way, with its own [lints] table standing in for the workspace table.

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parse as parseToml } from "smol-toml";
import { waiverKindOf, waiversIn } from "./waivers.mjs";

const RULES_FILE = fileURLToPath(new URL("../rules/rust.toml", import.meta.url));
const STRICTNESS = { allow: 0, warn: 1, deny: 2, forbid: 3 };
const SKIP_DIRS = new Set([".git", "node_modules", "target", "dist", "build", "vendor", ".pnpm-store", "fixtures"]);

/** The rule set from rules/rust.toml. */
export function loadRules(file = RULES_FILE) {
  const raw = parseToml(readFileSync(file, "utf8"));
  if (raw.version !== 1) throw new Error(`${file}: unsupported rule set version ${raw.version}`);
  return {
    version: raw.version,
    lints: raw.lints,
    ffi: raw.ffi,
    clippyKeys: Object.fromEntries(Object.entries(raw.clippy).filter(([key]) => key !== "disallowed-methods")),
    bannedMethods: raw.clippy["disallowed-methods"] ?? [],
    messages: raw.messages ?? {},
  };
}

/** The app's declarations: owner crates, FFI crates, lines still being adopted. Read from rightkit-lint.json or package.json "rightkitLint". */
export function loadConfig(root) {
  const own = path.join(root, "rightkit-lint.json");
  if (existsSync(own)) return normalizeConfig(JSON.parse(readFileSync(own, "utf8")), own);
  const pkg = path.join(root, "package.json");
  if (existsSync(pkg)) {
    const value = JSON.parse(readFileSync(pkg, "utf8")).rightkitLint;
    if (value) return normalizeConfig(value, `${pkg}#rightkitLint`);
  }
  return normalizeConfig({}, null);
}

function normalizeConfig(value, source) {
  const owners = value.owners ?? {};
  for (const [crate, exempt] of Object.entries(owners)) {
    if (!Array.isArray(exempt) || exempt.length === 0) throw new Error(`${source}: owners["${crate}"] must list the entries that crate owns`);
  }
  return {
    source,
    workspaces: value.workspaces ?? null,
    owners: new Map(Object.entries(owners).map(([crate, exempt]) => [normalizeDir(crate), new Set(exempt)])),
    ffi: new Set((value.ffi ?? []).map(normalizeDir)),
    adopting: new Set(value.adopting ?? []),
  };
}

const normalizeDir = (dir) => dir.replace(/\\/g, "/").replace(/\/+$/, "");
const rel = (root, file) => path.relative(root, file).split(path.sep).join("/");

/** The repository's tracked files (git), so build output, assembled apps and vendored trees are never checked. Falls back to a walk outside git. */
function repoFiles(root) {
  try {
    const out = execFileSync("git", ["-C", root, "ls-files", "-z", "--cached", "--others", "--exclude-standard"], { encoding: "utf8", maxBuffer: 256 * 1024 * 1024, stdio: ["ignore", "pipe", "ignore"] });
    return out.split("\0").filter(Boolean).filter((file) => !file.split("/").some((part) => SKIP_DIRS.has(part)));
  } catch {
    const files = [];
    walk(root, (file) => files.push(rel(root, file)));
    return files;
  }
}

function walk(dir, visit) {
  let entries;
  try { entries = readdirSync(dir, { withFileTypes: true }); } catch { return; }
  for (const entry of entries) {
    if (entry.isDirectory()) {
      if (!SKIP_DIRS.has(entry.name)) walk(path.join(dir, entry.name), visit);
    } else if (entry.isFile()) {
      visit(path.join(dir, entry.name));
    }
  }
}

function readToml(file) {
  return parseToml(readFileSync(file, "utf8"));
}

/** Members of a workspace, resolving the single-segment `*` globs Cargo allows, minus `exclude`. */
function resolveMembers(wsDir, workspace) {
  const excluded = new Set((workspace.exclude ?? []).map((p) => normalizeDir(path.join(wsDir, p))));
  const out = [];
  for (const pattern of workspace.members ?? []) {
    const segments = normalizeDir(pattern).split("/");
    let dirs = [wsDir];
    for (const segment of segments) {
      const next = [];
      for (const dir of dirs) {
        if (segment.includes("*")) {
          const matcher = new RegExp(`^${segment.replace(/[.+?^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*")}$`);
          let names = [];
          try { names = readdirSync(dir); } catch { names = []; }
          for (const name of names) if (matcher.test(name) && statSync(path.join(dir, name)).isDirectory()) next.push(path.join(dir, name));
        } else {
          next.push(path.join(dir, segment));
        }
      }
      dirs = next;
    }
    for (const dir of dirs) {
      if (existsSync(path.join(dir, "Cargo.toml")) && !excluded.has(normalizeDir(dir))) out.push(dir);
    }
  }
  if (workspace.package === undefined && existsSync(path.join(wsDir, "Cargo.toml"))) {
    // The root manifest may itself be a package as well as the workspace root.
    const root = readToml(path.join(wsDir, "Cargo.toml"));
    if (root.package) out.push(wsDir);
  }
  return [...new Set(out)];
}

/** Every Cargo workspace and standalone crate under root. */
export function discover(root, config) {
  const manifests = [];
  if (config.workspaces) {
    for (const ws of config.workspaces) manifests.push(path.join(root, ws, "Cargo.toml"));
  } else {
    for (const file of repoFiles(root)) if (path.posix.basename(file) === "Cargo.toml") manifests.push(path.join(root, file));
  }
  const workspaces = [];
  const claimed = new Set();
  for (const manifest of manifests) {
    if (!existsSync(manifest)) throw new Error(`${rel(root, manifest)}: declared workspace has no Cargo.toml`);
    const doc = readToml(manifest);
    if (!doc.workspace) continue;
    const dir = path.dirname(manifest);
    const members = resolveMembers(dir, doc.workspace);
    for (const member of members) claimed.add(normalizeDir(member));
    workspaces.push({ kind: "workspace", dir, manifest, doc, members });
  }
  if (!config.workspaces) {
    for (const manifest of manifests) {
      const dir = path.dirname(manifest);
      if (claimed.has(normalizeDir(dir))) continue;
      const doc = readToml(manifest);
      if (doc.workspace || !doc.package) continue;
      workspaces.push({ kind: "standalone", dir, manifest, doc, members: [dir] });
    }
  }
  return workspaces;
}

function levelOf(value) {
  if (typeof value === "string") return value;
  if (value && typeof value === "object" && typeof value.level === "string") return value.level;
  return null;
}

/** Entries of `required` ({group: {name: level}}) missing from `table`, or present but looser, minus `exempt`. */
function missingEntries(table, required, exempt = new Set()) {
  const out = [];
  for (const [group, entries] of Object.entries(required)) {
    for (const [name, level] of Object.entries(entries)) {
      if (exempt.has(name)) continue;
      const have = levelOf(table?.[group]?.[name]);
      if (have === null || STRICTNESS[have] === undefined) out.push({ group, name, level, have: null });
      else if (STRICTNESS[have] < STRICTNESS[level]) out.push({ group, name, level, have });
    }
  }
  return out;
}

function requiredFor(rules, crateRel, config) {
  if (!config.ffi.has(crateRel)) return { lints: rules.lints, exempt: config.owners.get(crateRel) ?? new Set() };
  const lints = {};
  for (const [group, entries] of Object.entries(rules.lints)) {
    lints[group] = Object.fromEntries(Object.entries(entries).filter(([name]) => name !== "unsafe_code"));
  }
  for (const [group, entries] of Object.entries(rules.ffi)) lints[group] = { ...(lints[group] ?? {}), ...entries };
  return { lints, exempt: config.owners.get(crateRel) ?? new Set() };
}

/** The clippy.toml clippy reads for a crate: the nearest one from the crate up to the workspace root. */
function clippyConfigFor(crateDir, wsDir) {
  let dir = crateDir;
  for (;;) {
    for (const name of ["clippy.toml", ".clippy.toml"]) {
      const file = path.join(dir, name);
      if (existsSync(file)) return file;
    }
    if (normalizeDir(dir) === normalizeDir(wsDir)) return null;
    const parent = path.dirname(dir);
    if (parent === dir) return null;
    dir = parent;
  }
}

function clippyFindings(rules, file, exempt) {
  const out = [];
  if (!file) {
    out.push({ kind: "clippy-config-missing", entry: "clippy.toml" });
    return out;
  }
  const doc = readToml(file);
  for (const [key, value] of Object.entries(rules.clippyKeys)) {
    if (doc[key] !== value) out.push({ kind: "clippy-key", entry: key, want: value, have: doc[key] ?? null });
  }
  if (!exempt.has("disallowed_methods")) {
    const have = new Set((doc["disallowed-methods"] ?? []).map((m) => (typeof m === "string" ? m : m.path)));
    for (const method of rules.bannedMethods) {
      if (!have.has(method.path)) out.push({ kind: "clippy-banned-method", entry: method.path, reason: method.reason });
    }
  }
  return out;
}

function trackedFiles(root) {
  return repoFiles(root).filter((file) => waiverKindOf(file));
}

/** Check a repository. Returns { workspaces, findings }; a finding carries `adopting: true` when its entry is listed under `adopting`. */
export function check(root, { rules = loadRules(), config = loadConfig(root) } = {}) {
  const findings = [];
  const add = (finding) => {
    const entry = finding.name ?? finding.entry;
    findings.push({ ...finding, message: finding.message ?? rules.messages[finding.name] ?? null, adopting: config.adopting.has(entry) });
  };
  const workspaces = discover(root, config);
  const clippySeen = new Map();
  for (const ws of workspaces) {
    const wsRel = rel(root, ws.dir) || ".";
    const rootTable = ws.kind === "workspace" ? ws.doc.workspace.lints : ws.doc.lints;
    const rootRequired = ws.kind === "standalone" ? requiredFor(rules, rel(root, ws.dir), config) : { lints: rules.lints, exempt: new Set() };
    for (const miss of missingEntries(rootTable, rootRequired.lints, rootRequired.exempt)) {
      add({ kind: miss.have ? "lint-too-loose" : "lint-missing", file: rel(root, ws.manifest), workspace: wsRel, ...miss });
    }
    if (ws.kind === "workspace") {
      for (const member of ws.members) {
        const crateRel = rel(root, member);
        const manifest = path.join(member, "Cargo.toml");
        const doc = member === ws.dir ? ws.doc : readToml(manifest);
        const lints = doc.lints;
        const declared = config.owners.has(crateRel) || config.ffi.has(crateRel);
        if (lints?.workspace === true) {
          if (config.ffi.has(crateRel)) add({ kind: "ffi-crate-inherits", file: rel(root, manifest), workspace: wsRel, entry: crateRel, message: "An FFI owner keeps its own [lints] table so unsafe_code is not forbidden there." });
          continue;
        }
        if (!lints) {
          add({ kind: "member-not-opted-in", file: rel(root, manifest), workspace: wsRel, entry: crateRel, message: "Add `[lints]\\nworkspace = true` so this crate gets the workspace lint table." });
          continue;
        }
        if (!declared) {
          add({ kind: "member-own-table", file: rel(root, manifest), workspace: wsRel, entry: crateRel, message: "Only a crate the app declares as an owner or FFI crate keeps its own lint table; use `workspace = true`." });
          continue;
        }
        const required = requiredFor(rules, crateRel, config);
        for (const miss of missingEntries(lints, required.lints, required.exempt)) {
          add({ kind: miss.have ? "lint-too-loose" : "lint-missing", file: rel(root, manifest), workspace: wsRel, ...miss });
        }
      }
    }
    for (const member of ws.members) {
      const crateRel = rel(root, member);
      const file = clippyConfigFor(member, ws.dir) ?? null;
      const key = file ?? `${wsRel}::<none>`;
      const exempt = config.owners.get(crateRel) ?? new Set();
      // An owner's own file may drop what the owner owns; a shared file is judged once without exemptions.
      const ownFile = file && normalizeDir(path.dirname(file)) === normalizeDir(member) && config.owners.has(crateRel);
      const seenKey = ownFile ? `${key}::${crateRel}` : key;
      if (clippySeen.has(seenKey)) continue;
      clippySeen.set(seenKey, true);
      for (const finding of clippyFindings(rules, file, ownFile ? exempt : new Set())) {
        add({ ...finding, file: file ? rel(root, file) : wsRel === "." ? "clippy.toml" : `${wsRel}/clippy.toml`, workspace: wsRel });
      }
    }
  }
  for (const file of trackedFiles(root)) {
    const kind = waiverKindOf(file);
    for (const waiver of waiversIn(readFileSync(path.join(root, file), "utf8"), kind)) {
      add({ kind: "waiver", file, line: waiver.line, entry: "allow_attributes", message: `${waiver.reason}. ${rules.messages.allow_attributes}` });
    }
  }
  return { workspaces: workspaces.map((ws) => ({ kind: ws.kind, dir: rel(root, ws.dir) || ".", members: ws.members.length })), findings };
}

/** Insert `lines` at the end of TOML table `header` in `text`, creating the table at the end when absent. */
function appendToTable(text, header, lines) {
  if (lines.length === 0) return text;
  const all = text.split("\n");
  const at = all.findIndex((line) => line.trim() === `[${header}]`);
  if (at < 0) {
    const tail = text.endsWith("\n") ? "" : "\n";
    return `${text}${tail}\n[${header}]\n${lines.join("\n")}\n`;
  }
  let end = at + 1;
  while (end < all.length && !/^\s*\[/.test(all[end])) end++;
  while (end > at + 1 && all[end - 1].trim() === "") end--;
  all.splice(end, 0, ...lines);
  return all.join("\n");
}

function tightenInTable(text, header, name, level) {
  const all = text.split("\n");
  const at = all.findIndex((line) => line.trim() === `[${header}]`);
  if (at < 0) return text;
  for (let i = at + 1; i < all.length && !/^\s*\[/.test(all[i]); i++) {
    const match = new RegExp(`^(\\s*${name.replace(/[-]/g, "\\-")}\\s*=\\s*)"(allow|warn|deny|forbid)"`).exec(all[i]);
    if (match) { all[i] = `${match[1]}"${level}"${all[i].slice(match[0].length)}`; return all.join("\n"); }
  }
  return text;
}

function tomlString(value) {
  return JSON.stringify(value);
}

/** Write what `check` reports as missing: lint entries, member opt-ins, clippy keys and banned methods. Waivers are not edited: they are fixed in code. */
export function apply(root, { rules = loadRules(), config = loadConfig(root) } = {}) {
  const { findings } = check(root, { rules, config });
  const edits = new Map();
  const read = (file) => edits.get(file) ?? readFileSync(path.join(root, file), "utf8");
  const manual = [];
  const isWorkspaceRoot = (file) => readToml(path.join(root, file)).workspace !== undefined;
  for (const f of findings) {
    if (f.kind === "lint-missing" || f.kind === "lint-too-loose") {
      const header = isWorkspaceRoot(f.file) ? `workspace.lints.${f.group}` : `lints.${f.group}`;
      const text = read(f.file);
      edits.set(f.file, f.kind === "lint-missing" ? appendToTable(text, header, [`${f.name} = ${tomlString(f.level)}`]) : tightenInTable(text, header, f.name, f.level));
    } else if (f.kind === "member-not-opted-in") {
      const text = read(f.file);
      edits.set(f.file, `${text}${text.endsWith("\n") ? "" : "\n"}\n[lints]\nworkspace = true\n`);
    } else if (f.kind === "clippy-config-missing") {
      const body = [
        ...Object.entries(rules.clippyKeys).map(([key, value]) => `${key} = ${JSON.stringify(value)}`),
        "disallowed-methods = [",
        ...rules.bannedMethods.map((m) => `    { path = ${tomlString(m.path)}, reason = ${tomlString(m.reason)} },`),
        "]",
        "",
      ].join("\n");
      edits.set(f.file, body);
    } else if (f.kind === "clippy-key") {
      const text = read(f.file);
      if (f.have === null) edits.set(f.file, `${f.entry} = ${JSON.stringify(f.want)}\n${text}`);
      else manual.push(f);
    } else if (f.kind === "clippy-banned-method") {
      const text = read(f.file);
      const line = `    { path = ${tomlString(f.entry)}, reason = ${tomlString(f.reason)} },`;
      if (!/^\s*disallowed-methods\s*=/m.test(text)) {
        edits.set(f.file, `${text}${text.endsWith("\n") ? "" : "\n"}disallowed-methods = [\n${line}\n]\n`);
      } else {
        const match = /^(\s*disallowed-methods\s*=\s*\[)/m.exec(text);
        if (match) edits.set(f.file, `${text.slice(0, match.index + match[0].length)}\n${line}${text.slice(match.index + match[0].length)}`);
        else manual.push(f);
      }
    } else {
      manual.push(f);
    }
  }
  for (const [file, text] of edits) writeFileSync(path.join(root, file), text);
  return { written: [...edits.keys()].sort(), manual };
}
