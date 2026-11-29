// What survives of feature-partition.mjs (removed 2026-11-29 with the feature-resolution split of class B groups, GC-A18): reading a cargo
// command's selectors, and the digest of a workspace's manifests and crate feature context that a group's stored pass is tied to.
import crypto from "node:crypto";
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { parseLock, reach } from "./lock-graph.mjs";

let smolTomlParse;
function tryParseToml(text) {
  try {
    smolTomlParse ??= createRequire(import.meta.url)("smol-toml").parse;
    return smolTomlParse(String(text).replace(/^\uFEFF/, ""));
  } catch {
    return null;
  }
}

const DEP_SECTIONS = ["dependencies", "dev-dependencies", "build-dependencies", "dev_dependencies", "build_dependencies"];
const normalizeCrateName = (name) => String(name ?? "").toLowerCase().replace(/_/g, "-");

function collectDepInfo(doc, dirRel) {
  const pathDeps = new Set();
  const directDepNames = new Set();
  const inspectTable = (table) => {
    if (!table || typeof table !== "object" || Array.isArray(table)) return;
    for (const [key, spec] of Object.entries(table)) {
      if (spec && typeof spec === "object" && !Array.isArray(spec)) {
        const pkgName = typeof spec.package === "string" && spec.package ? spec.package : key;
        directDepNames.add(normalizeCrateName(pkgName));
        if (typeof spec.path === "string" && spec.path) {
          const target = dirRel === "." ? spec.path : path.posix.join(dirRel, spec.path);
          pathDeps.add(path.posix.normalize(target).replace(/\/+$/, "") || ".");
        }
      } else {
        directDepNames.add(normalizeCrateName(key));
      }
    }
  };
  for (const sec of DEP_SECTIONS) inspectTable(doc?.[sec]);
  if (doc?.target && typeof doc.target === "object") {
    for (const entry of Object.values(doc.target)) {
      if (!entry || typeof entry !== "object") continue;
      for (const sec of DEP_SECTIONS) inspectTable(entry[sec]);
    }
  }
  if (doc?.workspace?.dependencies) inspectTable(doc.workspace.dependencies);
  if (doc?.patch && typeof doc.patch === "object") {
    for (const entry of Object.values(doc.patch)) inspectTable(entry);
  }
  const hasWorkspaceBool = (v) => {
    if (!v || typeof v !== "object") return false;
    if (v.workspace === true) return true;
    return Object.values(v).some((child) => hasWorkspaceBool(child));
  };
  const inheritsWorkspace = Boolean(
    hasWorkspaceBool(doc?.package) ||
    hasWorkspaceBool(doc?.lints) ||
    DEP_SECTIONS.some((sec) => Object.values(doc?.[sec] ?? {}).some((spec) => spec && typeof spec === "object" && spec.workspace === true)) ||
    (doc?.target && Object.values(doc.target).some((entry) => entry && typeof entry === "object" && DEP_SECTIONS.some((sec) => Object.values(entry[sec] ?? {}).some((spec) => spec && typeof spec === "object" && spec.workspace === true))))
  );
  const explicitWorkspaceRel = typeof doc?.package?.workspace === "string" && doc.package.workspace
    ? path.posix.normalize(dirRel === "." ? doc.package.workspace : path.posix.join(dirRel, doc.package.workspace)).replace(/\/+$/, "") || "."
    : null;
  return { pathDeps: [...pathDeps], directDepNames: [...directDepNames], inheritsWorkspace, explicitWorkspaceRel };
}

function scanWorkspaceFeatureState(dir, { fsApi = fs, env = process.env } = {}) {
  const rootDir = path.resolve(dir);
  const manifests = new Map(); // dirRel -> { rel, dirRel, bytes, doc, pkgName, pathDeps, directDepNames, inheritsWorkspace, explicitWorkspaceRel }
  const configFiles = [];
  let lockText = null;
  let parseError = false;
  const walk = (d) => {
    let entries;
    try { entries = fsApi.readdirSync(d, { withFileTypes: true }); } catch { parseError = true; return; }
    for (const e of entries.sort((a, b) => (a.name < b.name ? -1 : 1))) {
      if ((e.name.startsWith(".") && e.name !== ".cargo" && e.name !== ".clippy.toml" && e.name !== ".rustfmt.toml") || e.name === "node_modules" || e.name === "target") continue;
      const p = path.join(d, e.name);
      const inCargoDir = path.basename(d) === ".cargo";
      if (e.isDirectory()) { walk(p); continue; }
      if (!e.isFile()) continue;
      const rel = path.relative(rootDir, p).split(path.sep).join("/");
      if (e.name === "Cargo.lock" && rel === "Cargo.lock") {
        try { lockText = fsApi.readFileSync(p, "utf8"); } catch { parseError = true; }
      } else if (e.name === "Cargo.lock") {
        configFiles.push([rel, fsApi.readFileSync(p)]);
      } else if (e.name === "Cargo.toml") {
        let bytes;
        try { bytes = fsApi.readFileSync(p); } catch { parseError = true; return; }
        const doc = tryParseToml(bytes.toString("utf8"));
        if (!doc || typeof doc !== "object") { parseError = true; return; }
        const dirRel = path.posix.dirname(rel);
        const pkgName = typeof doc.package?.name === "string" && doc.package.name ? doc.package.name : null;
        manifests.set(dirRel, { rel, dirRel, bytes, doc, pkgName, ...collectDepInfo(doc, dirRel) });
      } else if (
        e.name === "rust-toolchain" || e.name === "rust-toolchain.toml" ||
        e.name === "clippy.toml" || e.name === ".clippy.toml" ||
        e.name === "rustfmt.toml" || e.name === ".rustfmt.toml" ||
        (inCargoDir && (e.name === "config.toml" || e.name === "config"))
      ) {
        try { configFiles.push([rel, fsApi.readFileSync(p)]); } catch { parseError = true; return; }
      }
    }
  };
  walk(rootDir);
  if (parseError || typeof lockText !== "string") return null;

  const lock = parseLock(lockText);
  const reachMemo = new Map();
  const ancestors = [];
  for (let d = path.dirname(rootDir); ; d = path.dirname(d)) {
    for (const n of ["config.toml", "config"]) ancestors.push(path.join(d, ".cargo", n));
    for (const n of ["rust-toolchain.toml", "rust-toolchain", "clippy.toml", ".clippy.toml", "rustfmt.toml", ".rustfmt.toml"]) ancestors.push(path.join(d, n));
    if (path.dirname(d) === d) break;
  }
  const cargoHome = env.CARGO_HOME || (env.HOME || env.USERPROFILE ? path.join(env.HOME || env.USERPROFILE, ".cargo") : null);
  if (cargoHome) for (const n of ["config.toml", "config"]) ancestors.push(path.join(cargoHome, n));

  const wc = crypto.createHash("sha256");
  for (const [rel, bytes] of configFiles.sort((a, b) => (a[0] < b[0] ? -1 : 1))) {
    wc.update(rel); wc.update("\0"); wc.update(bytes); wc.update("\0");
  }
  for (const f of ancestors) {
    let bytes;
    try { bytes = fsApi.readFileSync(f); } catch { continue; }
    wc.update(`\0ancestor:${f}\0`); wc.update(bytes);
  }
  const rootManifest = manifests.get(".");
  if (rootManifest) {
    if (rootManifest.doc.workspace || !rootManifest.pkgName) {
      const wsSection = rootManifest.pkgName
        ? JSON.stringify({
            workspace: rootManifest.doc.workspace ?? null,
            patch: rootManifest.doc.patch ?? null,
            replace: rootManifest.doc.replace ?? null,
            profile: rootManifest.doc.profile ?? null,
          })
        : rootManifest.bytes;
      wc.update("\0root-workspace\0");
      wc.update(wsSection);
    }
  }
  const workspaceConfigDigest = wc.digest("hex");

  const closureCache = new Map();
  const targetClosure = (name) => {
    if (!closureCache.has(name)) {
      const s = new Set([name, ...reach(lock, name, reachMemo)]);
      closureCache.set(name, s);
    }
    return closureCache.get(name);
  };
  const manifestsByPkg = new Map();
  for (const m of manifests.values()) if (m.pkgName) manifestsByPkg.set(m.pkgName, m);

  return { rootDir, manifests, manifestsByPkg, lock, reachMemo, targetClosure, workspaceConfigDigest, hasRootWorkspace: Boolean(rootManifest?.doc?.workspace) };
}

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

/**
 * F1 (D11 / L84 / B1): per-crate feature-context digest replacing whole-workspace manifest hashing in retained-invocation checks.
 * Covers: (1) workspace config (toolchain, .cargo/config, clippy/rustfmt config, root [workspace]/[patch] settings),
 * (2) crate manifest + transitive path-dependency manifests + workspace inheritance manifests,
 * (3) bidirectional Cargo.lock closure (forward deps reached from crate + reverse dependents reaching crate),
 * (4) sibling manifests in the workspace that share any package with crate (Cargo feature-unification guard).
 * Falls back to workspaceManifestDigest on missing lock, missing crate, or unparseable manifests (never under-approximates).
 */
export function crateFeatureContextDigest(dir, crate, { fsApi = fs, env = process.env, memo = null } = {}) {
  const fallback = () => workspaceManifestDigest(dir, { fsApi, env });
  if (typeof crate !== "string" || !crate) return fallback();
  const rootDir = path.resolve(dir);
  let state;
  if (memo?.has(rootDir)) state = memo.get(rootDir);
  else {
    state = scanWorkspaceFeatureState(rootDir, { fsApi, env });
    if (memo) memo.set(rootDir, state);
  }
  if (!state) return fallback();

  const { manifests, manifestsByPkg, lock, reachMemo, targetClosure, workspaceConfigDigest } = state;
  const crateManifest = manifestsByPkg.get(crate);
  if (!crateManifest || !lock.has(crate)) return fallback();

  const fwd = targetClosure(crate);
  const fwdNorm = new Set([...fwd].map(normalizeCrateName));

  // Include bidirectional Cargo.lock entries: everything crate reaches and everything reaching crate.
  const lockNames = new Set(fwd);
  for (const pkg of lock.keys()) {
    if (reach(lock, pkg, reachMemo).has(crate)) lockNames.add(pkg);
  }

  // Manifest closure: crate itself, any workspace member in bidirectional closure or sharing any dep (feature unification),
  // plus transitive path dependencies and workspace inheritance roots.
  const included = new Map(); // canonicalAbs -> { keyRel, bytes }
  const queue = [crateManifest];
  const queuedDirs = new Set([path.resolve(rootDir, crateManifest.dirRel === "." ? "" : crateManifest.dirRel)]);

  for (const m of manifests.values()) {
    if (!m.pkgName) continue;
    if (m.pkgName === crate) continue;
    const mFwd = targetClosure(m.pkgName);
    const sharesDep = [...mFwd].some((n) => fwd.has(n));
    const revDep = reach(lock, m.pkgName, reachMemo).has(crate);
    const declaresSharedDirect = m.directDepNames.some((n) => fwdNorm.has(n));
    if (sharesDep || revDep || declaresSharedDirect) {
      const absDir = path.resolve(rootDir, m.dirRel === "." ? "" : m.dirRel);
      if (!queuedDirs.has(absDir)) { queuedDirs.add(absDir); queue.push(m); }
    }
  }

  const loadManifestAtDir = (absDir, keyRel) => {
    const cleanDir = path.resolve(absDir);
    const inWsRel = path.relative(rootDir, cleanDir).split(path.sep).join("/") || ".";
    if (manifests.has(inWsRel)) return manifests.get(inWsRel);
    const cargoFile = path.join(cleanDir, "Cargo.toml");
    let bytes;
    try { bytes = fsApi.readFileSync(cargoFile); } catch { return null; }
    const doc = tryParseToml(bytes.toString("utf8"));
    if (!doc || typeof doc !== "object") return null;
    const pkgName = typeof doc.package?.name === "string" && doc.package.name ? doc.package.name : null;
    return { rel: keyRel, dirRel: inWsRel, bytes, doc, pkgName, ...collectDepInfo(doc, inWsRel) };
  };

  while (queue.length) {
    const m = queue.pop();
    const baseAbs = path.resolve(rootDir, m.dirRel === "." ? "" : m.dirRel);
    const canonFile = path.join(baseAbs, "Cargo.toml");
    if (included.has(canonFile)) continue;
    included.set(canonFile, { keyRel: m.rel, bytes: m.bytes });

    for (const relDep of m.pathDeps) {
      const targetAbs = path.resolve(rootDir, relDep === "." ? "" : relDep);
      if (!queuedDirs.has(targetAbs)) {
        const keyRel = path.relative(rootDir, path.join(targetAbs, "Cargo.toml")).split(path.sep).join("/");
        const depManifest = loadManifestAtDir(targetAbs, keyRel);
        if (!depManifest) return fallback();
        queuedDirs.add(targetAbs);
        queue.push(depManifest);
      }
    }

    if (m.inheritsWorkspace) {
      let wsAbs = null;
      if (m.explicitWorkspaceRel) {
        wsAbs = path.resolve(rootDir, m.explicitWorkspaceRel === "." ? "" : m.explicitWorkspaceRel);
      } else {
        for (let cur = path.dirname(baseAbs); ; cur = path.dirname(cur)) {
          const candidate = loadManifestAtDir(cur, path.relative(rootDir, path.join(cur, "Cargo.toml")).split(path.sep).join("/"));
          if (candidate?.doc?.workspace) { wsAbs = cur; break; }
          if (path.dirname(cur) === cur) break;
        }
      }
      if (!wsAbs) return fallback();
      if (!queuedDirs.has(wsAbs)) {
        const wsManifest = loadManifestAtDir(wsAbs, path.relative(rootDir, path.join(wsAbs, "Cargo.toml")).split(path.sep).join("/"));
        if (!wsManifest) return fallback();
        queuedDirs.add(wsAbs);
        queue.push(wsManifest);
      }
    }
  }

  const h = crypto.createHash("sha256");
  h.update("rightkit.feature-context/1\0");
  h.update(workspaceConfigDigest);
  h.update("\0manifests\0");
  const sortedManifests = [...included.values()].sort((a, b) => (a.keyRel < b.keyRel ? -1 : a.keyRel > b.keyRel ? 1 : 0));
  for (const { keyRel, bytes } of sortedManifests) {
    h.update(keyRel); h.update("\0"); h.update(bytes); h.update("\0");
  }
  h.update("\0lock\0");
  for (const pkg of [...lockNames].sort()) {
    const entry = lock.get(pkg);
    if (!entry) continue;
    h.update(pkg); h.update("\0"); h.update(entry.signatures.join("\n")); h.update("\0");
  }
  return h.digest("hex");
}
