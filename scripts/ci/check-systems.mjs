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

function hasOwnCode(crateDirectory) {
  if (manifestNamesTarget(fs.readFileSync(path.join(crateDirectory, "Cargo.toml"), "utf8"))) return true;
  const sources = [path.join(crateDirectory, "build.rs")];
  const src = path.join(crateDirectory, "src");
  if (fs.existsSync(src)) {
    for (const file of fs.readdirSync(src, { recursive: true })) if (String(file).endsWith(".rs")) sources.push(path.join(src, String(file)));
  }
  return sources.some((file) => fs.existsSync(file) && namesPlatformCode(fs.readFileSync(file, "utf8")));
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

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const crates = process.argv.slice(2);
  if (crates.length === 0) throw new Error("usage: check-systems.mjs <crate>...");
  console.log(JSON.stringify(Object.fromEntries(crates.map((crate) => [crate, systemsFor(crate)])), null, 2));
}
