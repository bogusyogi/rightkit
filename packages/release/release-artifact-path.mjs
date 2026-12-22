import { spawnSync } from "node:child_process";
import { existsSync, lstatSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { shimMapOfEnv } from "./cargo-target-shim.mjs";
import { resolveTargetRoot as cargoResolveTargetRoot } from "./cargo-target.mjs";
import { expandRecipeBuildCommands } from "./recipe-build.mjs";
import { SourceSplitError, isGoGateSnapshotCwd, readSourceSplit } from "./source-split.mjs";

export const SPLIT_TARGET_PATH_CODE = "RK_SPLIT_TARGET_PATH";
export const SPLIT_TARGET_UNRESOLVED_CODE = "RK_SPLIT_TARGET_UNRESOLVED";
export const SPLIT_TARGET_DRIFT_CODE = "RK_SPLIT_TARGET_DRIFT";

// What stands where a split binds its target, and is no ignored build output: a commit that carries files there. A build runs in the checkout
// itself, and `package` leaves its app in target/, so an ignored folder is what every build after a package finds.
export function plantedTargets(appRoot, boundTargets, { git = spawnSync } = {}) {
  return boundTargets.filter((bound) => {
    try { lstatSync(path.join(appRoot, bound.prefix)); } catch { return false; }
    const listed = git("git", ["-C", appRoot, "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", bound.prefix], { encoding: "utf8", windowsHide: true });
    return listed.status !== 0 || listed.stdout !== "";
  }).map((bound) => path.join(appRoot, bound.prefix));
}
const DEFAULT_MANIFEST = "src-tauri/Cargo.toml";
const TOOL_ROOT = path.dirname(fileURLToPath(import.meta.url));

export class ArtifactPathError extends Error {
  constructor(code, message, problems = []) { super(`${code}: ${message}`); this.name = "ArtifactPathError"; this.code = code; this.problems = problems; }
}

const posix = (value) => String(value).replaceAll("\\", "/");
const folded = (value) => (process.platform === "win32" ? value.toLowerCase() : value);
const isAbsoluteDeclared = (value) => path.isAbsolute(value) || /^[A-Za-z]:[\\/]/.test(value) || /^[\\/]{2}/.test(value);

function canonical(file) {
  const absolute = path.resolve(file);
  let head = absolute;
  const tail = [];
  for (;;) {
    try { return folded(path.join(realpathSync.native(head), ...tail.reverse())); } catch {  }
    const parent = path.dirname(head);
    if (parent === head) return folded(absolute);
    tail.push(path.basename(head));
    head = parent;
  }
}

const insideCanonical = (child, parent) => {
  const relative = path.relative(parent, child);
  return relative === "" || (relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative));
};

export const isSplitArtifactEnv = (env = process.env, cwd = process.cwd()) =>
  (typeof env?.RK_GATE_CHECKOUT === "string" && env.RK_GATE_CHECKOUT !== "") || isGoGateSnapshotCwd(cwd, env);

function prefixOf(appRoot, dir) {
  const relative = posix(path.relative(appRoot, dir)).replace(/\/+$/, "");
  return relative && relative !== "." && !relative.startsWith("..") ? `${relative}/` : "";
}

export function declaredTargetManifests({ appRoot, nativeLayout = null, target = null, exists = existsSync } = {}) {
  const rows = [];
  const add = (prefix, manifest) => { if (prefix && !rows.some((row) => row.prefix === prefix)) rows.push({ prefix, manifest: path.resolve(manifest) }); };
  if (nativeLayout?.manifestPath) for (const prefix of nativeLayout.targetPrefixes ?? [nativeLayout.targetPrefix]) add(posix(prefix ?? "").replace(/\/*$/, "/").replace(/^\/$/, ""), nativeLayout.manifestPath);
  const targets = Array.isArray(target) ? target : [target];
  for (const spec of targets.flatMap((entry) => [entry?.winPackage, entry?.macPackage])) {
    if (!spec || typeof spec !== "object") continue;
    const explicit = spec.cargoTargetRoot;
    if (explicit !== true && typeof explicit !== "string") continue;
    const cwd = typeof spec.tauriCwd === "string" && spec.tauriCwd !== "." ? posix(spec.tauriCwd) : "";
    const manifestRel = typeof explicit === "string" ? posix(explicit) : path.posix.join(cwd, DEFAULT_MANIFEST);
    const manifest = path.resolve(appRoot, manifestRel);
    add(prefixOf(appRoot, path.join(path.dirname(manifest), "target")), manifest);
  }
  const fallback = path.resolve(appRoot, DEFAULT_MANIFEST);
  if (!rows.length && exists(fallback)) add("src-tauri/target/", fallback);
  return rows.sort((left, right) => right.prefix.length - left.prefix.length);
}

export function splitArtifactContext({
  cwd, env = process.env, nativeLayout = null, config = {}, target = null, resolveTargetRoot = cargoResolveTargetRoot,
  exists = existsSync, snapshotRoot, resolve = true,
} = {}) {
  void config;
  if (!cwd) throw new TypeError("splitArtifactContext requires cwd (the app root)");
  const appRoot = path.resolve(cwd);
  const artifactDir = env.RIGHT_RELEASE_ARTIFACT_DIR ? path.resolve(env.RIGHT_RELEASE_ARTIFACT_DIR) : null;
  if (!isSplitArtifactEnv(env, appRoot)) return Object.freeze({ mode: "checkout", appRoot, snapshotAppRoot: null, boundTargets: Object.freeze([]), prefixes: Object.freeze([]), artifactDir, env, exists });
  const declared = declaredTargetManifests({ appRoot, nativeLayout, target, exists });
  let root = snapshotRoot ? path.resolve(snapshotRoot) : null;
  if (!root) { try { root = readSourceSplit({ env, cwd: appRoot })?.snapshot ?? null; } catch (error) { if (!(error instanceof SourceSplitError)) throw error; } }
  const snapshot = canonical(root ?? appRoot);
  const pinned = typeof env.CARGO_TARGET_DIR === "string" && path.isAbsolute(env.CARGO_TARGET_DIR) ? canonical(env.CARGO_TARGET_DIR) : null;
  const wrapperMap = resolve ? multiWorkspaceWrapperMap(env) : null;
  const cache = new Map();
  const boundTargets = declared.map(({ prefix, manifest }) => {
    if (!resolve) return Object.freeze({ prefix, manifest, dir: null });
    if (!cache.has(manifest)) {
      const mapped = wrapperMap ? wrapperBindingOf(wrapperMap, manifest) : null;
      cache.set(manifest, bindManifest({ manifest, appRoot, snapshot, pinned: wrapperMap ? (mapped?.target ?? null) : pinned, workspace: mapped?.workspace ?? null, resolveTargetRoot, env, exists }));
    }
    return Object.freeze({ prefix, manifest, dir: cache.get(manifest) });
  });
  return Object.freeze({
    mode: "split", appRoot, snapshotAppRoot: appRoot, snapshotRoot: root ?? appRoot, boundTargets: Object.freeze(boundTargets),
    prefixes: Object.freeze(declared.map((row) => row.prefix)), artifactDir, env, exists,
  });
}

function multiWorkspaceWrapperMap(env) {
  const map = shimMapOfEnv(env);
  return map && Object.keys(map.workspaces).length > 1 ? map : null;
}

function wrapperBindingOf(map, manifest) {
  const dir = canonical(path.dirname(manifest));
  let best = null;
  for (const [workspace, target] of Object.entries(map.workspaces)) {
    if (typeof target !== "string" || !path.isAbsolute(target)) continue;
    const root = canonical(workspace);
    if (insideCanonical(dir, root) && (!best || root.length > best.root.length)) best = { root, workspace, target: canonical(target) };
  }
  return best ? { workspace: best.workspace, target: best.target } : null;
}

function bindManifest({ manifest, appRoot, snapshot, pinned, workspace = null, resolveTargetRoot, env, exists }) {
  if (!exists(manifest)) throw new ArtifactPathError(SPLIT_TARGET_UNRESOLVED_CODE, `the Cargo manifest ${manifest} is not in the snapshot, so its target directory cannot be bound; a split never falls back to a snapshot-relative target/`);
  let dir;
  try { dir = resolveTargetRoot(manifest, { env }); } catch (error) {
    throw new ArtifactPathError(SPLIT_TARGET_UNRESOLVED_CODE, `cargo metadata for ${manifest} reported no target directory (${error.message}); a split never falls back to a snapshot-relative target/ (the snapshot carrier must serve cargo metadata for a split child)`);
  }
  if (typeof dir !== "string" || !path.isAbsolute(dir)) throw new ArtifactPathError(SPLIT_TARGET_UNRESOLVED_CODE, `cargo metadata for ${manifest} did not report an absolute target directory`);
  const real = canonical(dir);
  if (insideCanonical(real, snapshot) || insideCanonical(real, canonical(appRoot))) {
    throw new ArtifactPathError(SPLIT_TARGET_UNRESOLVED_CODE, `the Cargo target of ${manifest} resolves inside the snapshot (${dir}); the gate binds a split's target outside it (CARGO_TARGET_DIR, row 7.09) and never to a snapshot-relative target/`);
  }
  if (pinned && real !== pinned) throw new ArtifactPathError(SPLIT_TARGET_DRIFT_CODE, `the Cargo target of ${manifest} is ${dir}, not the CARGO_TARGET_DIR the gate bound for this stage (expected ${pinned}${workspace ? `, the cargo wrapper's target for workspace ${workspace}` : ""})`);
  return path.resolve(dir);
}

export async function loadSplitArtifactContext({ cwd = process.cwd(), env = process.env, configName, ...inject } = {}) {
  if (!isSplitArtifactEnv(env, cwd)) return splitArtifactContext({ cwd, env, ...inject });
  const { defaultReleaseConfigFile, importReleaseConfig } = await import("./release-config.mjs");
  const { resolveNativeCargoLayout, nativeCargoDeclared } = await import("./native-cargo-layout.mjs");
  const appRoot = path.resolve(cwd);
  let config = {};
  try { config = await importReleaseConfig(path.resolve(appRoot, configName ?? defaultReleaseConfigFile(appRoot)), { lenient: true }); } catch {  }
  let nativeLayout = null;
  try { if (nativeCargoDeclared({ appRoot, config })) nativeLayout = resolveNativeCargoLayout({ appRoot, config }); } catch { nativeLayout = null; }
  return splitArtifactContext({ cwd: appRoot, env, nativeLayout, config, target: Object.values(config?.targets ?? {}), ...inject });
}

const insideBound = (file, ctx) => ctx.boundTargets.find((bound) => bound.dir && insideCanonical(canonical(file), canonical(bound.dir)));

export function resolveArtifactPath(declared, ctx, { write = false } = {}) {
  if (typeof declared !== "string" || !declared) throw new TypeError("a declared artifact path is required");
  if (!ctx || (ctx.mode !== "split" && ctx.mode !== "checkout")) throw new TypeError("resolveArtifactPath requires a context from splitArtifactContext");
  if (ctx.mode === "checkout") {
    const local = path.resolve(ctx.appRoot, declared);
    if (ctx.exists(local)) return local;
    const managed = ctx.env.RIGHT_RELEASE_ARTIFACT_DIR;
    if (managed) {
      const candidate = path.join(path.resolve(managed), path.basename(declared));
      if (ctx.exists(candidate)) return candidate;
    }
    return local;
  }
  const normalized = posix(declared);
  if (isAbsoluteDeclared(declared)) {
    const absolute = path.resolve(declared);
    if (insideBound(absolute, ctx)) return absolute;
    if (ctx.artifactDir && insideCanonical(canonical(absolute), canonical(ctx.artifactDir))) return absolute;
    throw new ArtifactPathError(SPLIT_TARGET_PATH_CODE, `${declared} is neither inside a bound Cargo target (${ctx.boundTargets.map((bound) => bound.dir).filter(Boolean).join(", ") || "none"}) nor inside RIGHT_RELEASE_ARTIFACT_DIR; a split reads declared artifacts only there, never from the editable checkout or an unrelated directory`);
  }
  if (normalized.split("/").includes("..")) throw new ArtifactPathError(SPLIT_TARGET_PATH_CODE, `${declared} contains a .. segment; a split resolves a declared artifact path only below the snapshot app root or a bound target`);
  const relative = path.posix.normalize(normalized).replace(/^\.\//, "");
  for (const bound of ctx.boundTargets) {
    const prefix = bound.prefix.replace(/\/+$/, "");
    if (relative === prefix || relative.startsWith(`${prefix}/`)) {
      if (!bound.dir) throw new ArtifactPathError(SPLIT_TARGET_UNRESOLVED_CODE, `${declared} is below ${prefix}/, whose Cargo target was not resolved`);
      return path.join(bound.dir, relative.slice(prefix.length).replace(/^\/+/, ""));
    }
  }
  const local = path.resolve(ctx.snapshotAppRoot, relative);
  if (write) return local;
  if (ctx.exists(local)) {
    if (!insideCanonical(canonical(local), canonical(ctx.snapshotRoot ?? ctx.snapshotAppRoot))) throw new ArtifactPathError(SPLIT_TARGET_PATH_CODE, `${declared} resolves outside the snapshot (${local}); a split never reads the editable checkout`);
    return local;
  }
  if (ctx.artifactDir) {
    const candidate = path.join(ctx.artifactDir, path.basename(relative));
    if (ctx.exists(candidate)) return candidate;
  }
  return local;
}

export function resolveArtifactWritePath(declared, ctx) {
  if (ctx?.mode !== "split") return path.resolve(ctx?.appRoot ?? process.cwd(), declared);
  return resolveArtifactPath(declared, ctx, { write: true });
}

export function boundTargetsEvidence(ctx) {
  if (ctx?.mode !== "split") return [];
  return ctx.boundTargets.map((bound) => ({ prefix: bound.prefix, manifest: posix(path.relative(ctx.snapshotAppRoot, bound.manifest)), dir: bound.dir }));
}

export function crossCheckBoundTargets({ recorded, expected }) {
  const want = [...new Set((expected ?? []).filter(Boolean).map((dir) => canonical(dir)))];
  const got = Array.isArray(recorded) ? recorded.map((entry) => (entry?.dir ? canonical(entry.dir) : null)) : [];
  const problems = [];
  if (want.length && !got.length) problems.push(`the sealed manifest records no bound Cargo target, but the gate bound ${want.join(", ")}`);
  for (const [index, dir] of got.entries()) {
    if (!dir) problems.push(`boundTargets[${index}] records no directory`);
    else if (!want.includes(dir)) problems.push(`boundTargets[${index}] is ${recorded[index].dir}, not the directory the gate bound (${want.join(", ") || "none"})`);
  }
  return problems;
}

const RIGHTKIT_BINS = new Set(["right-release", "rightkit-qa"]);
const RIGHTKIT_SCRIPTS = new Set(["recipe-build.mjs", "create-mac-updater.mjs", "sign-updater.mjs", "mirror-root-artifact.mjs", "win-package-recipe.mjs", "mac-package-recipe.mjs", "right-release.mjs"]);
const binName = (token) => path.posix.basename(posix(token)).replace(/\.(?:cmd|exe|ps1)$/i, "");

export function isRightKitEntry(command) {
  const cmd = typeof command === "string" ? command : command?.cmd;
  const args = typeof command === "string" ? [] : (command?.args ?? []).map(String);
  if (typeof cmd !== "string") return false;
  if (RIGHTKIT_BINS.has(binName(cmd))) return true;
  if (["pnpm", "npx"].includes(binName(cmd)) && args[0] === "exec" && RIGHTKIT_BINS.has(binName(args[1] ?? ""))) return true;
  if (["pnpm", "npx"].includes(binName(cmd)) && RIGHTKIT_BINS.has(binName(args[0] ?? ""))) return true;
  if (binName(cmd) === "node" && args[0]) {
    const script = path.resolve(args[0]);
    if (!RIGHTKIT_SCRIPTS.has(path.basename(script))) return false;
    const dir = path.dirname(script);
    return dir === TOOL_ROOT || dir === path.join(TOOL_ROOT, "cli") || /[\\/]@rightkit[\\/]release(?:[\\/]cli)?$/.test(dir);
  }
  return false;
}

const escapeRegExp = (value) => String(value).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

export function findTargetPrefixedPath(text, prefixes) {
  const value = posix(text);
  for (const prefix of prefixes) {
    const stem = escapeRegExp(prefix.replace(/\/+$/, ""));
    const match = new RegExp(`(?:^|[=:"',\\s])(?:\\./)?(${stem}(?:/[^\\s"',]*)?)(?=$|[\\s"',])`).exec(value);
    if (match) return match[1];
  }
  return null;
}

const COMMAND_KEYS = ["prePackage", "package", "postBuild", "postSign", "preSeal", "publish"];

export function releaseCommandSteps({ target, config = {}, root = process.cwd() }) {
  const steps = [];
  const add = (name, command) => {
    if (!command || typeof command !== "object") return;
    for (const [index, step] of expandRecipeBuildCommands(command, { root }).entries()) steps.push({ name: index === 0 ? name : `${name} (recipe step ${index})`, ...step });
  };
  for (const key of COMMAND_KEYS) {
    const value = target?.[key];
    (Array.isArray(value) ? value : [value]).forEach((command, index, list) => add(list.length > 1 ? `${key}[${index}]` : key, command));
  }
  add("nativeAssembly.packageHook", config?.nativeAssembly?.packageHook);
  for (const recipe of ["winPackage", "macPackage"]) {
    for (const phase of ["prepare", "postBuild"]) {
      const list = target?.[recipe]?.[phase];
      if (Array.isArray(list)) list.forEach((command, index) => add(`${recipe}.${phase}[${index}]`, command));
    }
  }
  return steps;
}

export function assertSplitCommandPaths(steps, ctx) {
  if (!ctx || ctx.mode !== "split") return;
  const prefixes = ctx.prefixes ?? ctx.boundTargets.map((bound) => bound.prefix);
  if (!prefixes.length) return;
  const problems = [];
  steps.forEach((step, index) => {
    const command = typeof step === "string" ? { cmd: step } : step;
    if (!command || isRightKitEntry(command)) return;
    const name = command.name ?? `step ${index + 1}`;
    const values = [command.cmd, ...(command.args ?? []), ...Object.values(command.env ?? {})].filter((value) => typeof value === "string");
    for (const value of values) {
      const hit = findTargetPrefixedPath(value, prefixes);
      if (hit) {
        problems.push(`${name} (${command.cmd}) names the target-relative path ${hit}`);
        break;
      }
    }
  });
  if (problems.length) {
    throw new ArtifactPathError(SPLIT_TARGET_PATH_CODE, `${problems.join("; ")}. A door split has no target directory in its snapshot, and only RightKit's own steps are remapped. Pass the path absolute from resolveTargetRoot (@rightkit/release/cargo-target.mjs), as postright and cutright do; nothing was built`, problems);
  }
}
