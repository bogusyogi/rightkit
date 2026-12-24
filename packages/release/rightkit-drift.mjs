#!/usr/bin/env node
import { spawnSync } from "./background-process.mjs";
import { existsSync, readFileSync, writeFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const DEPENDENCY_SECTIONS = ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"];
const CARGO_HEADER = /^\s*\[\[?\s*([^\]]+?)\s*\]\]?\s*(?:#.*)?$/;
const CARGO_TARGET = /^target\s*\.\s*(?:'[^']*'|"[^"]*"|[^.'"]+)\s*\./;
// The line up to its comment; a `#` inside a string is not one.
const CARGO_CODE = /^(?:[^"'#]|"(?:[^"\\]|\\.)*"|'[^']*')*/;
// A pinned version, its pre-release part (`-rc.37`) included.
const VERSION = String.raw`\d+\.\d+\.\d+(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?`;
const CARGO_BARE = new RegExp(String.raw`^(\s*"?[A-Za-z0-9_-]+"?\s*=\s*")([=^~]?)(${VERSION})(")`);
const CARGO_KEYED = new RegExp(String.raw`(\bversion\s*=\s*")([=^~]?)(${VERSION})(")`);
const OWN_VERSION = new RegExp(String.raw`^\s*version\s*=\s*"([=^~]?)(${VERSION})"`);
const BARE_VALUE = new RegExp(String.raw`^"([=^~]?)(${VERSION})"`);
const KEYED_VALUE = new RegExp(String.raw`\bversion\s*=\s*"([=^~]?)(${VERSION})"`);
const NPM_SPEC = new RegExp(String.raw`^([\^~=]?)(${VERSION})$`);

/**
 * The RightKit pins of one Cargo.toml: `name = "1"`, `name = { version = "1", package = "real" }` and own-table
 * `[dependencies.name]` (with `version` and `package` lines), in any dependency table (dev, build, target, workspace).
 * A renamed dependency is named by its `package`, never its alias; path and git dependencies are not pins.
 * Each pin carries the line index and the regex that writes its version back.
 */
export function cargoPins(text) {
  const pins = [];
  const lines = text.split(/\r?\n/);
  let mode = null; let own = null;
  const flush = () => {
    if (own?.index !== undefined && !own.skip && own.name.startsWith("rightkit-")) pins.push({ index: own.index, name: own.name, current: own.current, pattern: CARGO_KEYED });
    own = null;
  };
  lines.forEach((full, index) => {
    const line = full.match(CARGO_CODE)[0];
    const header = line.match(CARGO_HEADER);
    if (header) {
      flush(); mode = null;
      const rest = header[1].replace(CARGO_TARGET, "").replace(/^workspace\s*\./, "");
      if (/^(?:dev-|build-)?dependencies$/.test(rest)) mode = "table";
      else if (/^(?:dev-|build-)?dependencies\./.test(rest)) { mode = "own"; own = { name: rest.replace(/^(?:dev-|build-)?dependencies\./, "").replace(/^"(.*)"$/, "$1"), skip: false }; }
      return;
    }
    if (mode === "own") {
      const pkg = line.match(/^\s*package\s*=\s*"([^"]+)"/);
      if (pkg) own.name = pkg[1];
      if (/^\s*(?:path|git)\s*=/.test(line)) own.skip = true;
      const version = line.match(OWN_VERSION);
      if (version) { own.index = index; own.current = version[2]; }
      return;
    }
    if (mode !== "table") return;
    const dep = line.match(/^\s*"?([A-Za-z0-9_-]+)"?\s*=\s*(.*)$/);
    if (!dep) return;
    const value = dep[2];
    if (value.startsWith('"')) {
      const bare = value.match(BARE_VALUE);
      if (bare && dep[1].startsWith("rightkit-")) pins.push({ index, name: dep[1], current: bare[2], pattern: CARGO_BARE });
    } else if (value.startsWith("{") && !/\b(?:path|git)\s*=/.test(value)) {
      const version = value.match(KEYED_VALUE);
      const name = value.match(/\bpackage\s*=\s*"([^"]+)"/)?.[1] ?? dep[1];
      if (version && name.startsWith("rightkit-")) pins.push({ index, name, current: version[2], pattern: CARGO_KEYED });
    }
  });
  flush();
  return pins;
}

export function loadRightkitVersions() {
  for (const name of ["rightkit-versions.json", "ownership-session-versions.json"]) {
    const file = path.join(here, name);
    if (existsSync(file)) return JSON.parse(readFileSync(file, "utf8"));
  }
  throw new Error("rightkit versions manifest not found next to rightkit-drift.mjs");
}

const numeric = (value) => String(value).split("-")[0].split(".").map((part) => Number.parseInt(part, 10) || 0);
const prerelease = (value) => String(value).match(/^[^-+]*-([^+]*)/)?.[1] ?? "";
// The three numbers first; then a release is above its own pre-releases, and those order by their numbers (rc.5 < rc.37).
const newer = (candidate, current) => {
  const a = numeric(candidate); const b = numeric(current);
  const x = prerelease(candidate); const y = prerelease(current);
  if (x && !y) return false;
  for (let i = 0; i < 3; i += 1) if (a[i] !== b[i]) return a[i] > b[i];
  if (x === y) return false;
  return !x || (y !== "" && x.localeCompare(y, "en", { numeric: true }) > 0);
};
export const breakingBump = (from, to) => { const a = numeric(from); const b = numeric(to); return a[0] === 0 && b[0] === 0 ? a[1] !== b[1] : a[0] !== b[0]; };
const latestFor = (versions, ecosystem, name) => versions.registry
  ? versions.registry[ecosystem]?.[name]
  : ecosystem === "npm" ? versions.stagedNpm?.[name] ?? versions.npm?.[name] : versions.stagedCargo?.[name] ?? versions.cargo?.[name];

export function dependencyManifests(appRoot) {
  const listed = spawnSync("git", ["-C", appRoot, "ls-files", "-z", "--", "package.json", "*/package.json", "Cargo.toml", "*/Cargo.toml"], { encoding: "utf8", windowsHide: true, maxBuffer: 16 * 1024 * 1024 });
  const files = listed.status === 0 ? listed.stdout.split("\0").filter(Boolean) : ["package.json", "Cargo.toml"].filter((file) => existsSync(path.join(appRoot, file)));
  return files.filter((file) => !/(^|\/)(node_modules|vendor|target|dist)\//.test(file) && !file.startsWith("rightkit/"));
}

export function rightkitDrift(appRoot, versions = loadRightkitVersions()) {
  const drift = [];
  for (const file of dependencyManifests(appRoot)) {
    const text = readFileSync(path.join(appRoot, file), "utf8");
    if (file.endsWith("package.json")) {
      let manifest; try { manifest = JSON.parse(text); } catch { continue; }
      for (const section of DEPENDENCY_SECTIONS) {
        for (const [name, spec] of Object.entries(manifest[section] ?? {})) {
          const match = name.startsWith("@rightkit/") && typeof spec === "string" ? spec.match(NPM_SPEC) : null;
          const latest = match && latestFor(versions, "npm", name);
          if (latest && newer(latest, match[2])) drift.push({ ecosystem: "npm", name, file, current: match[2], latest, breaking: breakingBump(match[2], latest) });
        }
      }
      continue;
    }
    for (const pin of cargoPins(text)) {
      const latest = latestFor(versions, "cargo", pin.name);
      if (latest && newer(latest, pin.current)) drift.push({ ecosystem: "cargo", name: pin.name, file, current: pin.current, latest, breaking: breakingBump(pin.current, latest) });
    }
  }
  return drift;
}

const SHIM_EXE_LINE = /^"([A-Za-z]:\\[^"%\r\n<>|&^!*?]+\.exe)" %\*$/m;

export function launchOf(command, args, { platform = process.platform, spawn = spawnSync, readFile = (f) => readFileSync(f, "utf8") } = {}) {
  if (command !== "rustright") return { command, args, shell: platform === "win32" };
  if (platform !== "win32") return { command, args, shell: false };
  const where = spawn("where", ["rustright"], { encoding: "utf8", windowsHide: true, shell: false, timeout: 20_000 });
  const found = String(where?.stdout ?? "").split(/\r?\n/).map((l) => l.trim()).filter((l) => /^[A-Za-z]:\\/.test(l));
  const exe = found.find((l) => /\.exe$/i.test(l));
  if (exe) return { command: exe, args, shell: false };
  const shim = found.find((l) => /\.(cmd|bat)$/i.test(l));
  let target = null;
  if (shim) { try { target = SHIM_EXE_LINE.exec(readFile(shim))?.[1] ?? null; } catch { target = null; } }
  if (!target) throw new Error("RK_BROKER_CLIENT_UNRESOLVED: the RustRight client (rustright.exe) cannot be resolved from PATH; nothing was started");
  return { command: target, args, shell: false };
}

function run(command, args, cwd, { spawn = spawnSync, platform = process.platform, readFile, env } = {}) {
  const launch = launchOf(command, args, { platform, spawn, readFile });
  const result = spawn(launch.command, launch.args, { cwd, stdio: "inherit", windowsHide: true, shell: launch.shell, ...(env ? { env } : {}) });
  if (result.status !== 0) throw new Error(`${command} ${args.join(" ")} failed in ${cwd} (exit ${result.status ?? result.error?.message})`);
}

export function applyRightkitAdoption(appRoot, versions = loadRightkitVersions(), { refreshLocks = true, includeBreaking = false, runOptions = {} } = {}) {
  const drift = rightkitDrift(appRoot, versions).filter((item) => includeBreaking || !item.breaking);
  const byFile = Map.groupBy(drift, (item) => item.file);
  for (const [file, items] of byFile) {
    const full = path.join(appRoot, file); let text = readFileSync(full, "utf8");
    if (file.endsWith("package.json")) {
      const manifest = JSON.parse(text);
      for (const item of items) for (const section of DEPENDENCY_SECTIONS) {
        const spec = manifest[section]?.[item.name];
        // Only the section that pins this very version: `0.6.120` is also the start of `0.6.120-rc.5`.
        if (typeof spec === "string" && spec.match(NPM_SPEC)?.[2] === item.current) manifest[section][item.name] = spec.replace(item.current, item.latest);
      }
      text = `${JSON.stringify(manifest, null, 2)}\n`;
    } else {
      // Write each pin's own line: the same scan that found it, matched by crate name and the version it had.
      const latest = new Map(items.map((item) => [`${item.name}@${item.current}`, item.latest]));
      const lines = text.split("\n");
      for (const pin of cargoPins(text)) {
        const next = latest.get(`${pin.name}@${pin.current}`);
        if (next) lines[pin.index] = lines[pin.index].replace(pin.pattern, (all, before, prefix, version, close) => `${before}${prefix}${next}${close}`);
      }
      text = lines.join("\n");
    }
    writeFileSync(full, text);
  }
  if (refreshLocks) {
    for (const file of byFile.keys()) {
      const dir = path.join(appRoot, path.dirname(file));
      if (file.endsWith("package.json")) run("pnpm", ["install", "--lockfile-only", "--ignore-scripts"], dir, runOptions);
    }
    // Gate discovers all Rust workspaces in this checkout. Refresh once per adoption.
    if (drift.some((item) => item.ecosystem === "cargo")) run("gate", ["lock", "."], appRoot, runOptions);
  }
  return drift;
}

export function formatDrift(drift) {
  if (!drift.length) return "RightKit pins are current.";
  return [`RightKit updates available (${drift.length}):`, ...drift.map((d) => `- ${d.name} ${d.current} -> ${d.latest}${d.breaking ? " (breaking)" : ""} (${d.file})`)].join("\n");
}

const realOrSelf = (file) => { try { return realpathSync(file); } catch { return path.resolve(file); } };
if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) {
  const args = process.argv.slice(2); const apply = args.includes("--apply");
  const root = path.resolve(args.find((arg) => !arg.startsWith("--")) ?? process.cwd());
  try {
    const drift = apply ? applyRightkitAdoption(root, undefined, { includeBreaking: args.includes("--all") }) : rightkitDrift(root);
    process.stdout.write(`${apply && drift.length ? `Adopted:\n${formatDrift(drift).split("\n").slice(1).join("\n")}` : formatDrift(drift)}\n`);
  } catch (error) { process.stderr.write(`rightkit-drift: ${error.message}\n`); process.exitCode = 1; }
}
