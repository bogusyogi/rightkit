#!/usr/bin/env node
// Which systems each crate must be checked on. Linux always. macos and windows are added when the crate's own code asks for them, read
// from its cfg expressions (src/, build.rs, tests, examples, benches and the paths its manifest names), its std::os paths, its
// Objective-C or Swift files, its framework links, its comparisons of the OS name, and its [target...] tables. A crate with a "platforms"
// list in ci/gate.config.json is checked on exactly those systems.
//   check-systems.mjs <crate>...          prints { "<crate>": ["linux", ...] }
//   check-systems.mjs --why <crate>...    prints, per system, the file and line that asks for it, or that nothing does
// A cfg is evaluated as a truth table over the three systems. A system is asked for when the cfg holds there and the cfg names that system,
// or when it holds there and not on Linux. So cfg(unix) and cfg(not(windows)) ask for nothing extra (Linux shows them), and
// not(target_os = "linux") asks for both. An expression the reader cannot evaluate (cfg_if!, the OS name without a comparison) asks for all three.
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL, fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const HOST_OF = Object.freeze({ linux: "linux", macos: "darwin", windows: "win32" });
const SYSTEM_OF = Object.freeze(Object.fromEntries(Object.entries(HOST_OF).map(([system, host]) => [host, system])));
const SYSTEMS = ["linux", "macos", "windows"];
// The systems a reason can ask for: linux is always checked, so an unclear expression asks for the two others.
const ASKABLE = ["macos", "windows"];
// What each system is, as cfg atoms see it. Apple's iOS counts as macOS here (the same Apple code runs on both).
const SYSTEM_OS = { linux: ["linux"], macos: ["macos", "ios"], windows: ["windows"] };
const FAMILY = { linux: "unix", macos: "unix", windows: "windows" };
const VENDOR = { linux: "unknown", macos: "apple", windows: "pc" };
const ENV = { linux: "gnu", macos: "", windows: "msvc" };
const PLATFORM_KEYS = ["target_os", "target_family", "target_vendor", "target_env"];
const CARGO_CFG_KEYS = { OS: "target_os", FAMILY: "target_family", VENDOR: "target_vendor", ENV: "target_env" };
const MAX_FREE_ATOMS = 12;
const PLATFORM_WORD = /\b(windows|unix|macos|darwin|apple|ios|linux|target_os|target_family|target_vendor|target_env)\b/;
const WINDOWS_CRATE = /^(?:windows(?:-[A-Za-z0-9_-]+)?|winapi(?:-[A-Za-z0-9_-]+)?)$/;
const NATIVE_SOURCE = /\.(?:m|mm|swift)$/;
const COMPARE_AFTER = /(==|!=)\s*(?:[A-Za-z_][\w:]*\(\s*)*"(\w+)"/;
const COMPARE_BEFORE = /"(\w+)"\s*(==|!=)\s*[\w:().]*$/;
const MANIFEST_TARGET = /^\s*\[target\.(?:'([^']*)'|"([^"]*)"|([^\].'"]+))(?:\.((?:dev-|build-)?dependencies))?(?:\.([^\].]+))?\]\s*$/;
const WHY_LIMIT = 20;

/** The host the gate reads feature rows for, under a system's name. */
export function hostOf(system) {
  if (!Object.hasOwn(HOST_OF, system)) throw new Error(`unknown system "${system}": use linux, macos or windows`);
  return HOST_OF[system];
}

/**
 * Replaces Rust comments with spaces, line breaks kept so line numbers hold; string and char literals stay as they are, unless `strings`
 * is set: then the text inside string literals is blanked too (the quotes stay), so only code is left.
 */
export function blankRustComments(text, { strings = false } = {}) {
  const out = [];
  const blank = (s) => s.replace(/[^\n]/g, " ");
  let i = 0;
  while (i < text.length) {
    const c = text[i];
    if (c === "/" && text[i + 1] === "/") {
      const end = text.indexOf("\n", i);
      const stop = end < 0 ? text.length : end;
      out.push(blank(text.slice(i, stop)));
      i = stop;
    } else if (c === "/" && text[i + 1] === "*") {
      const close = text.indexOf("*/", i + 2);
      const stop = close < 0 ? text.length : close + 2;
      out.push(blank(text.slice(i, stop)));
      i = stop;
    } else if (c === '"') {
      let j = i + 1;
      while (j < text.length && text[j] !== '"') j += text[j] === "\\" ? 2 : 1;
      const body = text.slice(i + 1, j);
      out.push(`"${strings ? blank(body) : body}"`);
      i = j + 1;
    } else if (c === "r" && !/[A-Za-z0-9_]/.test(text[i - 1] ?? "") && rawStart(text, i)) {
      const raw = rawStart(text, i);
      const close = text.indexOf(`"${raw[1]}`, i + raw[0].length);
      const stop = close < 0 ? text.length : close + 1 + raw[1].length;
      out.push(strings ? blank(text.slice(i, stop)) : text.slice(i, stop));
      i = stop;
    } else if (c === "'") {
      const char = /'(?:\\.[^'\n]*|[^\\'\n])'/y;
      char.lastIndex = i;
      const m = char.exec(text);
      if (m) { out.push(m[0]); i += m[0].length; } else { out.push(c); i += 1; }
    } else {
      out.push(c);
      i += 1;
    }
  }
  return out.join("");
}

/** A raw string opener at `at` (r"..." or r#"..."#): [the opener text, its hashes], else null. */
function rawStart(text, at) {
  const opener = /r(#*)"/y;
  opener.lastIndex = at;
  const m = opener.exec(text);
  return m ? [m[0], m[1]] : null;
}

/** Each `cfg(`, `cfg!(` and `cfg_attr(` in `text`: the body up to its matching parenthesis (quotes respected), its index, and whether it is cfg_attr. */
function cfgCalls(text) {
  const calls = [];
  for (const match of text.matchAll(/\bcfg(_attr)?!?\s*\(/g)) {
    let depth = 0;
    let quoted = false;
    let end = text.length;
    for (let at = match.index + match[0].length - 1; at < text.length; at += 1) {
      const character = text[at];
      if (quoted) {
        if (character === "\\") at += 1;
        else if (character === '"') quoted = false;
      } else if (character === '"') quoted = true;
      else if (character === "(") depth += 1;
      else if (character === ")" && (depth -= 1) === 0) {
        end = at;
        break;
      }
    }
    calls.push({ attr: match[1] !== undefined, body: text.slice(match.index + match[0].length, end), index: match.index });
  }
  return calls;
}

// A cfg predicate is one of: all(...), any(...), not(p), key = "value", or a bare name (windows, unix, test, ...).
const TOKEN = /\s*(?:([A-Za-z_]\w*)|"((?:[^"\\]|\\.)*)"|([=(),]))/y;

function tokenize(body) {
  const tokens = [];
  let at = 0;
  for (;;) {
    TOKEN.lastIndex = at;
    const m = TOKEN.exec(body);
    if (!m) return /^\s*$/.test(body.slice(at)) ? tokens : null;
    at = TOKEN.lastIndex;
    if (m[1] !== undefined) tokens.push({ kind: "id", value: m[1] });
    else if (m[2] !== undefined) tokens.push({ kind: "str", value: m[2] });
    else tokens.push({ kind: "punct", value: m[3] });
  }
}

class Unparsed extends Error {}

const isPunct = (token, value) => token?.kind === "punct" && token.value === value;

function parsePredicate(tokens, state) {
  const token = tokens[state.at++];
  if (token?.kind !== "id") throw new Unparsed();
  const next = tokens[state.at];
  if (isPunct(next, "(")) {
    if (!["all", "any", "not"].includes(token.value)) throw new Unparsed();
    state.at += 1;
    const args = [];
    if (isPunct(tokens[state.at], ")")) state.at += 1;
    else {
      for (;;) {
        args.push(parsePredicate(tokens, state));
        const after = tokens[state.at++];
        if (isPunct(after, ")")) break;
        if (!isPunct(after, ",")) throw new Unparsed();
        if (isPunct(tokens[state.at], ")")) { state.at += 1; break; }
      }
    }
    if (token.value === "not" && args.length !== 1) throw new Unparsed();
    return { op: token.value, args };
  }
  if (isPunct(next, "=")) {
    state.at += 1;
    const value = tokens[state.at++];
    if (value?.kind !== "str") throw new Unparsed();
    return { key: token.value, value: value.value };
  }
  return { key: token.value, value: null };
}

/** The predicate of a cfg body (for cfg_attr, its first predicate), or null when the body is not one the reader parses. */
function parseCfg(body, attr) {
  const tokens = tokenize(body);
  if (!tokens) return null;
  const state = { at: 0 };
  try {
    const node = parsePredicate(tokens, state);
    return attr || state.at === tokens.length ? node : null;
  } catch (error) {
    if (error instanceof Unparsed) return null;
    throw error;
  }
}

const atomName = (node) => (node.value === null ? node.key : `${node.key}="${node.value}"`);

function atomsOf(node, out = []) {
  if (node.op) for (const arg of node.args) atomsOf(arg, out);
  else out.push(node);
  return out;
}

const isPlatformAtom = (node) => (node.value === null ? node.key === "windows" || node.key === "unix" : PLATFORM_KEYS.includes(node.key));
/** cfg(unix) and target_family = "unix": the Unix family, which Linux and macOS share. */
const isUnixAtom = (node) => (node.value === null ? node.key === "unix" : node.key === "target_family" && node.value === "unix");

/** What a platform atom says on one system; undefined for an atom that is not about the platform (test, feature, target_arch, ...). */
function platformValue(node, system) {
  if (node.value === null) {
    if (node.key === "windows") return system === "windows";
    if (node.key === "unix") return FAMILY[system] === "unix";
    return undefined;
  }
  if (node.key === "target_os") return SYSTEM_OS[system].includes(node.value);
  if (node.key === "target_family") return FAMILY[system] === node.value;
  if (node.key === "target_vendor") return VENDOR[system] === node.value;
  if (node.key === "target_env") return ENV[system] === node.value;
  return undefined;
}

function holds(node, system, free) {
  if (node.op === "all") return node.args.every((arg) => holds(arg, system, free));
  if (node.op === "any") return node.args.some((arg) => holds(arg, system, free));
  if (node.op === "not") return !holds(node.args[0], system, free);
  const value = platformValue(node, system);
  return value !== undefined ? value : free.get(atomName(node));
}

/** The systems a predicate can hold on, trying every value of its non-platform atoms; null when there are too many to try. */
function systemsWhereHolds(node) {
  const free = [...new Set(atomsOf(node).filter((atom) => !isPlatformAtom(atom)).map(atomName))];
  if (free.length > MAX_FREE_ATOMS) return null;
  const on = new Set();
  for (const system of SYSTEMS) {
    for (let mask = 0; mask < 2 ** free.length; mask += 1) {
      const values = new Map(free.map((name, i) => [name, Boolean(mask & (2 ** i))]));
      if (holds(node, system, values)) {
        on.add(system);
        break;
      }
    }
  }
  return on;
}

/** The system a platform atom names outright (windows, target_os = "macos", target_vendor = "apple", ...), if any. */
function namedSystem(node) {
  if (node.value === null) return node.key === "windows" ? "windows" : undefined;
  if (node.key === "target_os") {
    if (node.value === "windows") return "windows";
    if (SYSTEM_OS.macos.includes(node.value)) return "macos";
    return undefined;
  }
  if (node.key === "target_family") return node.value === "windows" ? "windows" : undefined;
  if (node.key === "target_vendor") return node.value === "apple" ? "macos" : undefined;
  if (node.key === "target_env") return node.value === "msvc" ? "windows" : undefined;
  return undefined;
}

/**
 * The systems among macos and windows that a predicate asks for: one it holds on and names, or one it holds on while not holding on
 * Linux. [] when it is not about a platform; null when it cannot be evaluated.
 */
function askedBy(node) {
  if (!atomsOf(node).some(isPlatformAtom)) return [];
  const on = systemsWhereHolds(node);
  if (on === null) return null;
  const named = new Set(atomsOf(node).map(namedSystem).filter(Boolean));
  return ["macos", "windows"].filter((system) => on.has(system) && (named.has(system) || !on.has("linux")));
}

/** Reads one Rust file: its cfg expressions, std::os paths, framework links, OS-name comparisons. Each reason is added to `found`. */
function scanRust(rel, text, found) {
  const blanked = blankRustComments(text);
  // Only code: comments and string contents blanked, for the paths that a comment or a string must not make count.
  const code = blankRustComments(text, { strings: true });
  const lines = text.split("\n");
  // `kind`: true for an unclear reading (all three), "unix" for Unix code (Linux and macOS run it differently), else none.
  const note = (systems, index, kind = false) => {
    const line = blanked.slice(0, index).split("\n").length;
    const shown = `${rel}:${line}: ${lines[line - 1].trim().slice(0, 120)}`;
    const prefix = kind === "unix" ? "Unix code, which Linux and macOS run differently: " : kind ? "unclear, so all three: " : "";
    for (const system of systems) found[system].push(prefix + shown);
  };
  for (const call of cfgCalls(blanked)) {
    const node = parseCfg(call.body, call.attr);
    if (!node) {
      if (PLATFORM_WORD.test(call.body)) note(ASKABLE, call.index, true);
      continue;
    }
    const asks = askedBy(node);
    if (asks === null) {
      note(ASKABLE, call.index, true);
      continue;
    }
    note(asks, call.index);
    // Unix code whose true side holds on macOS: Linux and macOS compile it, and run it differently (libc constants, /proc, flock).
    const onMacos = systemsWhereHolds(node)?.has("macos") ?? false;
    if (onMacos && !asks.includes("macos") && atomsOf(node).some(isUnixAtom)) note(["macos"], call.index, "unix");
  }
  for (const match of code.matchAll(/\bstd::os::unix\b|\b(?:libc|nix|rustix)::/g)) note(["macos"], match.index, "unix");
  for (const match of blanked.matchAll(/\bcfg_(?:if|match)!/g)) note(ASKABLE, match.index, true);
  for (const match of blanked.matchAll(/\bstd::os::(macos|darwin)\b/g)) note(["macos"], match.index);
  for (const match of blanked.matchAll(/\bstd::os::windows\b/g)) note(["windows"], match.index);
  for (const match of blanked.matchAll(/kind\s*=\s*"framework"|rustc-link-lib=framework=|-framework\b/g)) note(["macos"], match.index);
  // The OS name read at run time: its comparison with a literal decides the system; a use with no comparison asks for all three.
  const comparedWith = (start, end, key) => {
    const after = blanked.slice(end, end + 200).split(/&&|\|\||[;{}]/)[0];
    const before = blanked.slice(Math.max(0, start - 120), start).split(/&&|\|\||[;{}]/).pop();
    let op;
    let literal;
    const forward = COMPARE_AFTER.exec(after);
    const backward = COMPARE_BEFORE.exec(before);
    if (forward) [, op, literal] = forward;
    else if (backward) [, literal, op] = backward;
    else {
      note(ASKABLE, start, true);
      return;
    }
    let node = { key, value: literal };
    if (op === "!=") node = { op: "not", args: [node] };
    const asks = askedBy(node);
    if (asks === null) note(ASKABLE, start, true);
    else note(asks, start);
  };
  for (const match of blanked.matchAll(/\bconsts::(OS|FAMILY)\b/g)) {
    comparedWith(match.index, match.index + match[0].length, CARGO_CFG_KEYS[match[1]]);
  }
  for (const match of blanked.matchAll(/\bCARGO_CFG_TARGET_(OS|FAMILY|VENDOR|ENV)\b/g)) {
    comparedWith(match.index, match.index + match[0].length, CARGO_CFG_KEYS[match[1]]);
  }
}

/**
 * Reads a manifest: a [target...] table asks for the systems its cfg or triple names (a cfg it cannot evaluate asks for all three),
 * and a windows crate (windows, windows-sys, winapi) in a target table asks for Windows.
 */
function scanManifest(rel, text, found) {
  let inTargetDependencies = false;
  let inFeatures = false;
  text.split("\n").forEach((raw, index) => {
    const shown = `${rel}:${index + 1}: ${raw.trim().slice(0, 120)}`;
    if (/^\s*\[/.test(raw)) {
      inTargetDependencies = false;
      inFeatures = /^\s*\[features\]\s*$/.test(raw);
      const header = MANIFEST_TARGET.exec(raw);
      if (!header) return;
      const spec = header[1] ?? header[2] ?? header[3];
      const { systems, unclear } = targetSpecSystems(spec);
      for (const system of systems) found[system].push(unclear ? `unclear, so all three: ${shown}` : shown);
      if (header[4] !== undefined) {
        inTargetDependencies = true;
        if (header[5] !== undefined && WINDOWS_CRATE.test(header[5])) found.windows.push(shown);
      }
      return;
    }
    const dependency = /^\s*"?([A-Za-z0-9_-]+)"?\s*[.=]/.exec(raw);
    if (inTargetDependencies && dependency && WINDOWS_CRATE.test(dependency[1])) found.windows.push(shown);
    // A feature named for Apple or macOS (fast-apple-datapath) is a macOS build of the crate's own code.
    const feature = /^\s*"?([A-Za-z0-9_-]+)"?\s*=/.exec(raw);
    if (inFeatures && feature && /apple|macos/i.test(feature[1])) found.macos.push(`${shown}`);
  });
}

/** The systems a [target...] spec asks for: a cfg(...) by its predicate, a target triple by its name. */
function targetSpecSystems(spec) {
  if (spec.startsWith("cfg(") && spec.endsWith(")")) {
    const inner = spec.slice(4, -1);
    const node = parseCfg(inner, false);
    if (!node) return PLATFORM_WORD.test(inner) ? { systems: ASKABLE, unclear: true } : { systems: [], unclear: false };
    const asks = askedBy(node);
    return asks === null ? { systems: ASKABLE, unclear: true } : { systems: asks, unclear: false };
  }
  if (/windows/.test(spec)) return { systems: ["windows"], unclear: false };
  if (/apple|darwin/.test(spec)) return { systems: ["macos"], unclear: false };
  return { systems: [], unclear: false };
}

/** The paths a manifest names for its targets ([lib], [[bin]], [[test]], [[bench]], [[example]] path) and its build script (build in [package]). */
export function manifestPaths(text) {
  const paths = [];
  let section = "";
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    const header = /^\[\[?\s*([^\]]+?)\s*\]\]?$/.exec(line);
    if (header) { section = header[1]; continue; }
    // A TOML basic string ("...") or a literal string ('...'): both name a path.
    const named = /^(path|build)\s*=\s*(?:"([^"]+)"|'([^']+)')/.exec(line);
    if (!named) continue;
    const target = named[2] ?? named[3];
    if (named[1] === "build" && section === "package") paths.push(target);
    if (named[1] === "path" && ["lib", "bin", "test", "bench", "example"].includes(section)) paths.push(target);
  }
  return paths;
}

/** The files a crate builds from: every .rs and Objective-C or Swift file of its folder (target/ left out) and the .rs files its manifest names outside it. */
function sourceFiles(crateDirectory) {
  const rust = [];
  const native = [];
  const walk = (directory) => {
    const entries = fs.readdirSync(directory, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const entry of entries) {
      if (entry.name === "target") continue;
      const file = path.join(directory, entry.name);
      if (entry.isDirectory()) walk(file);
      else if (entry.name.endsWith(".rs")) rust.push(file);
      else if (NATIVE_SOURCE.test(entry.name)) native.push(file);
    }
  };
  walk(crateDirectory);
  for (const named of manifestPaths(fs.readFileSync(path.join(crateDirectory, "Cargo.toml"), "utf8"))) {
    const file = path.resolve(crateDirectory, named);
    if (fs.existsSync(file) && !rust.includes(file)) rust.push(file);
  }
  return { rust, native };
}

/** The reasons, per system, that a crate's own code asks for it. Linux is always asked for. */
function crateReasons(crateDirectory, root) {
  const found = { linux: ["every crate"], macos: [], windows: [] };
  const rel = (file) => path.relative(root, file).split(path.sep).join("/");
  const manifest = path.join(crateDirectory, "Cargo.toml");
  scanManifest(rel(manifest), fs.readFileSync(manifest, "utf8"), found);
  const { rust, native } = sourceFiles(crateDirectory);
  for (const file of native) found.macos.push(`${rel(file)}: Objective-C or Swift source`);
  for (const file of rust) scanRust(rel(file), fs.readFileSync(file, "utf8"), found);
  return found;
}

/**
 * For each system, the reasons it is checked (or [] when nothing asks for it): "every crate" for linux, the file and line of a cfg,
 * std::os path, framework link or OS comparison, or the explicit platforms list.
 */
export function systemsReason(crate, root = ROOT) {
  if (!/^[A-Za-z0-9_-]+$/.test(crate)) throw new Error(`not a crate name: "${crate}"`);
  const crateDirectory = path.join(root, "crates", crate);
  if (!fs.existsSync(path.join(crateDirectory, "Cargo.toml"))) throw new Error(`unknown crate "${crate}": no crates/${crate}/Cargo.toml`);
  const config = JSON.parse(fs.readFileSync(path.join(root, "ci", "gate.config.json"), "utf8"));
  const platforms = config.rust?.[crate]?.platforms;
  if (platforms !== undefined) {
    const written = platforms.map((host) => {
      if (!Object.hasOwn(SYSTEM_OF, host)) throw new Error(`ci/gate.config.json rust.${crate}.platforms names unknown host "${host}"`);
      return SYSTEM_OF[host];
    });
    return Object.fromEntries(SYSTEMS.map((system) => [system, written.includes(system) ? [`ci/gate.config.json rust.${crate}.platforms`] : []]));
  }
  return crateReasons(crateDirectory, root);
}

/** The systems one crate must be checked on, in the order linux, macos, windows. */
export function systemsFor(crate, root = ROOT) {
  const reasons = systemsReason(crate, root);
  return SYSTEMS.filter((system) => reasons[system].length > 0);
}

/** The text `--why` prints for one crate: each system, and the reasons it is checked (at most WHY_LIMIT, then a count). */
export function formatWhy(crate, root = ROOT) {
  const reasons = systemsReason(crate, root);
  const lines = [crate];
  for (const system of SYSTEMS) {
    const list = reasons[system];
    if (list.length === 0) {
      lines.push(`  ${system}: not needed`);
      continue;
    }
    if (list.length === 1) {
      lines.push(`  ${system}: ${list[0]}`);
      continue;
    }
    lines.push(`  ${system}:`);
    for (const reason of list.slice(0, WHY_LIMIT)) lines.push(`    ${reason}`);
    if (list.length > WHY_LIMIT) lines.push(`    ... ${list.length - WHY_LIMIT} more`);
  }
  return `${lines.join("\n")}\n`;
}

/** Whether Rust source names platform code: a cfg on a platform key, a std::os platform path, or the OS name read at run time (comments left out). */
export function namesPlatformCode(text) {
  const blanked = blankRustComments(text);
  if (/\bstd::os::(?:unix|windows|macos|darwin|linux)\b|\bconsts::(?:OS|FAMILY)\b|\bCARGO_CFG_TARGET_/.test(blanked)) return true;
  return cfgCalls(blanked).some((call) => {
    const node = parseCfg(call.body, call.attr);
    return node ? atomsOf(node).some(isPlatformAtom) : PLATFORM_WORD.test(call.body);
  });
}

const NPM_PLATFORM_CODE =/\bprocess\.platform\b|\bos\.platform\s*\(|(["'])(?:win32|darwin)\1/;
const NPM_SOURCE = /\.(?:m?[jt]sx?|cjs|cts|mts)$/;
const NPM_TEST_FILE = /\.(?:test|spec)\.|(?:^|\/)(?:__tests__|tests?)\//;
const NPM_SCRIPT_FILE = /\.(?:cmd|ps1|sh)$/;

/** Source text without its comments (block and line comments; a // inside a URL is not a comment), so a platform name in a comment does not count. */
function withoutComments(text) {
  return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:"'\\])\/\/.*$/gm, "$1");
}

/** Every file under a folder, as paths relative to it with / separators; node_modules is left out. */
function folderFiles(folder, relative = "") {
  const files = [];
  for (const entry of fs.readdirSync(path.join(folder, relative), { withFileTypes: true })) {
    if (entry.name === "node_modules") continue;
    const name = relative ? `${relative}/${entry.name}` : entry.name;
    if (entry.isDirectory()) files.push(...folderFiles(folder, name));
    else files.push(name);
  }
  return files;
}

/**
 * The systems one npm package must be checked on, in the order linux, macos, windows: linux for every package, and macos and windows as
 * well when the package has own code for them. Own code is a platform check in its sources (process.platform, os.platform(), a quoted
 * "win32" or "darwin", outside comments and outside test files), an "os" or "cpu" field in package.json, or a .cmd, .ps1 or .sh file.
 * `pkg` is the folder name under packages/.
 */
export function npmSystemsFor(pkg, root = ROOT) {
  if (!/^[A-Za-z0-9._-]+$/.test(pkg)) throw new Error(`not a package folder name: "${pkg}"`);
  const folder = path.join(root, "packages", pkg);
  if (!fs.existsSync(path.join(folder, "package.json"))) throw new Error(`unknown package "${pkg}": no packages/${pkg}/package.json`);
  const manifest = JSON.parse(fs.readFileSync(path.join(folder, "package.json"), "utf8"));
  if (manifest.os !== undefined || manifest.cpu !== undefined) return ["linux", "macos", "windows"];
  for (const file of folderFiles(folder)) {
    if (NPM_SCRIPT_FILE.test(file)) return ["linux", "macos", "windows"];
    if (NPM_SOURCE.test(file) && !NPM_TEST_FILE.test(file) && NPM_PLATFORM_CODE.test(withoutComments(fs.readFileSync(path.join(folder, file), "utf8")))) {
      return ["linux", "macos", "windows"];
    }
  }
  return ["linux"];
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  const why = args[0] === "--why";
  const crates = why ? args.slice(1) : args;
  if (crates.length === 0) {
    process.stderr.write("usage: check-systems.mjs [--why] <crate>...\n");
    process.exitCode = 1;
  } else if (why) {
    process.stdout.write(crates.map((crate) => formatWhy(crate)).join(""));
  } else {
    console.log(JSON.stringify(Object.fromEntries(crates.map((crate) => [crate, systemsFor(crate)])), null, 2));
  }
}
