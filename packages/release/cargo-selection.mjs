// What survives of feature-partition.mjs (removed 2026-11-29 with the feature-resolution split of class B groups, GC-A18): reading a cargo
// command's selectors, and the digest of a workspace's manifests that a group's stored pass is tied to.
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

/**
 * `rest` without its package selectors: every `-p <crate>` / `--package <crate>` pair and `--target <triple>` removed, nothing else touched.
 * Returns { rest, crates, targets }.
 */
export function stripSelectors(argv) {
  const rest = []; const crates = []; const targets = [];
  const stop = argv.indexOf("--"); const own = stop < 0 ? argv : argv.slice(0, stop);
  for (let i = 0; i < own.length; i += 1) {
    const w = own[i];
    if ((w === "-p" || w === "--package") && typeof own[i + 1] === "string") { crates.push(own[i + 1]); i += 1; continue; }
    if (w === "--target" && typeof own[i + 1] === "string") { targets.push(own[i + 1]); i += 1; continue; }
    if (/^--package=/.test(w)) { crates.push(w.slice("--package=".length)); continue; }
    if (/^--target=/.test(w)) { targets.push(w.slice("--target=".length)); continue; }
    rest.push(w);
  }
  return { rest, crates, targets };
}

/**
 * sha256 over what `cargo tree` reads: under `dir` Cargo.lock, every Cargo.toml, rust-toolchain(.toml) and `.cargo/config(.toml)` (target, node_modules and other dot
 * directories skipped), by relative path; above it, every ancestor's and CARGO_HOME's `.cargo` configuration. The partition of a configuration group is cached on it.
 */
export function workspaceManifestDigest(dir, { fsApi = fs, env = process.env } = {}) {
  const h = crypto.createHash("sha256");
  const walk = (d) => {
    let entries; try { entries = fsApi.readdirSync(d, { withFileTypes: true }); } catch { return; }
    for (const e of entries.sort((a, b) => (a.name < b.name ? -1 : 1))) {
      // `.cargo/config.toml` (patches, target cfg, rustflags) is a resolution input; every other dot directory is not.
      if ((e.name.startsWith(".") && e.name !== ".cargo") || e.name === "node_modules" || e.name === "target") continue;
      const p = path.join(d, e.name);
      const inCargoDir = path.basename(d) === ".cargo";
      if (e.isDirectory()) walk(p);
      else if (e.isFile() && (e.name === "Cargo.toml" || e.name === "Cargo.lock" || e.name === "rust-toolchain" || e.name === "rust-toolchain.toml" || (inCargoDir && (e.name === "config.toml" || e.name === "config")))) { h.update(path.relative(dir, p).split(path.sep).join("/")); h.update("\0"); h.update(fsApi.readFileSync(p)); h.update("\0"); }
    }
  };
  walk(dir);
  // Cargo also reads the configuration of every directory above the workspace and of CARGO_HOME (Cargo's config discovery): patches, target cfg and rustflags
  // there change what resolves, so their bytes are inputs too (fresh review of badf93c).
  const extra = [];
  for (let d = path.dirname(path.resolve(dir)); ; d = path.dirname(d)) {
    for (const n of ["config.toml", "config"]) extra.push(path.join(d, ".cargo", n));
    if (path.dirname(d) === d) break;
  }
  const cargoHome = env.CARGO_HOME || (env.HOME || env.USERPROFILE ? path.join(env.HOME || env.USERPROFILE, ".cargo") : null);
  if (cargoHome) for (const n of ["config.toml", "config"]) extra.push(path.join(cargoHome, n));
  for (const f of extra) { let bytes; try { bytes = fsApi.readFileSync(f); } catch { continue; } h.update(`\0config:${f}\0`); h.update(bytes); }
  return h.digest("hex");
}
