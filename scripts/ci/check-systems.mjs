#!/usr/bin/env node
// Which systems each crate must be checked on: linux for every crate; macos and windows as well when the crate has own code for a
// system (a [target...] table in Cargo.toml, or a cfg naming a platform in src/ or build.rs). A crate with a "platforms" list in
// ci/gate.config.json is checked on exactly those systems.
//   check-systems.mjs <crate>...   prints { "<crate>": ["linux", ...] }
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL, fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const HOST_OF = Object.freeze({ linux: "linux", macos: "darwin", windows: "win32" });
const SYSTEM_OF = Object.freeze(Object.fromEntries(Object.entries(HOST_OF).map(([system, host]) => [host, system])));
const CFG_NAMES = /\b(windows|unix|target_os|target_family|target_vendor|target_arch|target_env|target_pointer_width)\b/;
const PLATFORM_PATHS = /std::os::(unix|windows|macos|linux)\b|env::consts::OS\b|CARGO_CFG_TARGET_/;

/** The host the gate reads feature rows for, under a system's name. */
export function hostOf(system) {
  if (!Object.hasOwn(HOST_OF, system)) throw new Error(`unknown system "${system}": use linux, macos or windows`);
  return HOST_OF[system];
}

/** The argument of each `cfg(`, `cfg!(` and `cfg_attr(` in `text`, up to its matching parenthesis, across lines. */
function cfgArguments(text) {
  const bodies = [];
  for (const match of text.matchAll(/\bcfg(?:_attr)?!?\s*\(/g)) {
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
    bodies.push(text.slice(match.index + match[0].length, end));
  }
  return bodies;
}

/** Whether Rust source names one platform: a cfg on a platform key, std::os::<system>, env::consts::OS or CARGO_CFG_TARGET_*. */
export function namesPlatformCode(text) {
  if (PLATFORM_PATHS.test(text)) return true;
  // The value of `feature = "unix"` is a feature's name, not a platform: only the keys count.
  return cfgArguments(text).some((argument) => CFG_NAMES.test(argument.replace(/"(?:[^"\\]|\\.)*"/g, '""')));
}

/** Whether a Cargo manifest has a [target...] table, which holds the dependencies of one system. */
export function manifestNamesTarget(text) {
  return /^[ \t]*\[target[.'"]/m.test(text);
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

/** Every .rs file of a crate's folder (any depth, target/ left out), and the files its manifest names outside that folder too. */
function rustFiles(crateDirectory) {
  const files = [];
  const walk = (directory) => {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      if (entry.name === "target") continue;
      const file = path.join(directory, entry.name);
      if (entry.isDirectory()) walk(file);
      else if (entry.name.endsWith(".rs")) files.push(file);
    }
  };
  walk(crateDirectory);
  for (const named of manifestPaths(fs.readFileSync(path.join(crateDirectory, "Cargo.toml"), "utf8"))) {
    const file = path.resolve(crateDirectory, named);
    if (fs.existsSync(file) && !files.includes(file)) files.push(file);
  }
  return files;
}

function hasOwnCode(crateDirectory) {
  if (manifestNamesTarget(fs.readFileSync(path.join(crateDirectory, "Cargo.toml"), "utf8"))) return true;
  return rustFiles(crateDirectory).some((file) => namesPlatformCode(fs.readFileSync(file, "utf8")));
}

/** The systems one crate must be checked on, in the order linux, macos, windows. */
export function systemsFor(crate, root = ROOT) {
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
    return Object.keys(HOST_OF).filter((system) => written.includes(system));
  }
  return ["linux", ...(hasOwnCode(crateDirectory) ? ["macos", "windows"] : [])];
}

const NPM_PLATFORM_CODE = /\bprocess\.platform\b|\bos\.platform\s*\(|(["'])(?:win32|darwin)\1/;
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
  const crates = process.argv.slice(2);
  if (crates.length === 0) throw new Error("usage: check-systems.mjs <crate>...");
  console.log(JSON.stringify(Object.fromEntries(crates.map((crate) => [crate, systemsFor(crate)])), null, 2));
}
