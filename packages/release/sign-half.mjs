// The two halves of a Tauri desktop release (OD-10): `right-release build-app` compiles inside a gate step and leaves the unsigned app in
// the gate's store; `right-release package` signs what the gate stored and starts no compiler. This file holds what both halves decide
// and what the build half collects. It starts no program.
import fs from "node:fs";
import path from "node:path";
import { hasGoGateSnapshotEnv } from "./source-split.mjs";
import { underGateStep } from "./gate-step-env.mjs";
import { STORE_OUTPUT, insideRelative } from "./unsigned-app.mjs";

export const STORED_APP_ENV = "RIGHT_RELEASE_STORED_APP";
export const STORED_APP_RECEIPT = "stored-app.json";
export const STORED_APP_RECEIPT_SCHEMA = "rightkit.stored-app-input/1";
export const RESUME_REFUSED = "--resume-from is not available for a target the gate builds: `right-release package` always starts from the unsigned app the gate stored and verifies it before it signs, and `right-release build-app` always builds from the commit";
export const MIN_GATE_FOR_STORED_APP = "0.6.7";
export const BUILD_APP_COMMAND = "pnpm exec right-release build-app --platform mac|win";
const TREE_ROOT = "\u0000rightkit-root\u0000";

/**
 * The targets the two halves handle: a mac or win target the standard builds, which is a Tauri recipe (macPackage, winPackage) or an
 * assembled app (assembly.<platform> with a prePackage). The gate builds it (`right-release build-app`) and `right-release package`
 * signs what the gate stored. Any other target keeps the one-command flow it has always had.
 */
export const SPLIT_PLATFORMS = Object.freeze(["mac", "win"]);
export function isSplitTarget(platform, config) {
  if (!SPLIT_PLATFORMS.includes(platform)) return false;
  const target = config?.targets?.[platform];
  if (!target || typeof target !== "object") return false;
  if (platform === "mac" ? Boolean(target.macPackage) : Boolean(target.winPackage)) return true;
  return Boolean(config?.assembly?.[platform]) && target.prePackage !== undefined;
}
/** The target triples an unsigned app was built for: the recipe's, the assembly's, or the host's own. */
export function splitTriples(platform, config, { macTriple, winDefault, arch = process.arch } = {}) {
  const target = config?.targets?.[platform] ?? {};
  if (platform === "mac" && target.macPackage) return [macTriple(target.macPackage)];
  if (platform === "win" && target.winPackage) return [target.winPackage.triple ?? winDefault];
  const declared = config?.assembly?.[platform]?.targetTriple;
  if (typeof declared === "string" && declared) return [declared];
  return [`${arch === "arm64" ? "aarch64" : "x86_64"}-${platform === "mac" ? "apple-darwin" : "pc-windows-msvc"}`];
}
/**
 * Where `tauri bundle` must look for the EXE the sign half restored: the Cargo target folder is the one that holds
 * `<triple>/release/<name>.exe`. Returned as the absolute folder; a raw EXE anywhere else throws.
 */
export function bundleTargetDir(rawExe, triple) {
  const release = path.dirname(rawExe);
  const tripleDir = path.dirname(release);
  if (path.basename(release) !== "release" || path.basename(tripleDir) !== triple) throw new HalfRefusal(`the restored EXE ${rawExe} is not at <target>/${triple}/release/, so the installer step cannot be told where it is`);
  return path.dirname(tripleDir);
}
export class HalfRefusal extends Error {
  constructor(message) { super(message); this.name = "HalfRefusal"; this.code = "RK_HALF"; }
}

/** `build-app` is the build half and the only command that may start a compiler: it runs inside a gate step, never outside one. */
export function assertBuildAppInGateStep(env = process.env) {
  if (!underGateStep(env) || !hasGoGateSnapshotEnv(env)) {
    throw new HalfRefusal("right-release build-app runs only as a gate step (it is the one command that compiles, and the gate owns the compile). Run `gate build` for the commit; the gate derives and runs this step and stores its output. Then run `right-release package --platform mac|win` outside the gate to sign it");
  }
  if (typeof env.GATE_TARGET_DIR !== "string" || !path.isAbsolute(env.GATE_TARGET_DIR)) throw new HalfRefusal("GATE_TARGET_DIR is not set to an absolute folder: the gate keeps the step's output from `$GATE_TARGET_DIR/app`");
}

/** `package` is the sign half: it never runs inside a gate step, where the old flow compiled and signed in one command. */
export function assertPackageOutsideGate(env = process.env) {
  if (underGateStep(env)) {
    throw new HalfRefusal(`right-release package no longer runs inside the gate: it signs what the gate stored and compiles nothing. The gate's build step is \`${BUILD_APP_COMMAND}\` (derived by the gate, output app/); run \`gate build\` for the commit, then run \`right-release package --platform mac|win\` from the checkout at that commit`);
  }
}

/** The sign half reuses a sealed release only when it was sealed from the gate's stored files (binding "producer"). */
export function assertReusableSeal(manifest, releaseDir) {
  const binding = manifest?.gateAdmission?.binding ?? null;
  if (binding !== "producer") throw new HalfRefusal(`the sealed release at ${releaseDir} was not made from the gate's stored app (gateAdmission.binding is ${JSON.stringify(binding)}); set RK_GATE_IGNORE_SEALED=1 to move it aside and seal again`);
}

export const buildAppOutDir = (env = process.env) => path.join(env.GATE_TARGET_DIR, STORE_OUTPUT);

const posix = (value) => String(value).replaceAll("\\", "/");
const entryFile = (entry) => (typeof entry === "string" ? entry : entry?.file);
const isUnder = (child, parent) => { const rel = path.relative(parent, child); return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel)); };

/**
 * What the build half carries into the store, as { role, source (absolute), restoreTo (app-relative, as the config declares it), store }.
 * `declared` is the target with its paths as a plain checkout has them (a recipe expanded with no Cargo target setting), `expanded` the
 * target as this build expanded it (same order of sign.prePackageFiles); `assembly` is assembly.<platform> of an assembled app; `resolve` turns a
 * declared or expanded path into the file the build wrote; `plans` are the planned sidecar and externalBin files; `identityOut` is the
 * windows.identity output folder. Every payload root must exist. Nothing is signed or read from a credential store here.
 */
export function collectPayload({ platform, root, declared, expanded, resolve, plans = [], identityFiles = [], assembly = null, readFile = (file) => fs.readFileSync(file, "utf8"), exists = fs.existsSync }) {
  const payload = [];
  const names = new Set();
  const add = ({ role, source, restoreTo, store }) => {
    const target = posix(restoreTo).replace(/\/+$/, "");
    if (!insideRelative(target)) throw new HalfRefusal(`${role} ${target} is not a path inside the app, so the store cannot carry it back`);
    if (payload.some((entry) => entry.restoreTo === target)) return;
    if (payload.some((entry) => target.startsWith(`${entry.restoreTo}/`))) return;
    let name = store ?? path.posix.basename(target);
    if (names.has(name)) name = `${role}/${target}`;
    names.add(name);
    payload.push({ role, source, restoreTo: target, store: name });
  };
  // An assembled app is carried whole: its staging folder holds more than the files that get signed.
  if (assembly?.stagingOutput) add({ role: platform === "mac" ? "app" : "staging", source: path.resolve(root, assembly.stagingOutput), restoreTo: assembly.stagingOutput });
  if (assembly?.bindingFile && exists(path.resolve(root, assembly.bindingFile))) add({ role: "file", source: path.resolve(root, assembly.bindingFile), restoreTo: assembly.bindingFile });
  if (platform === "mac" && declared.notarize?.app) {
    add({ role: "app", source: resolve(expanded.notarize.app), restoreTo: declared.notarize.app });
  }
  if (platform === "win" && declared.msix?.stageDir) add({ role: "staging", source: resolve(expanded.msix.stageDir), restoreTo: declared.msix.stageDir });
  const rawFiles = declared.sign?.prePackageFiles ?? [];
  const resolved = expanded.sign?.prePackageFiles ?? [];
  rawFiles.forEach((entry, index) => {
    const declaredPath = entryFile(entry);
    if (platform === "mac" && declaredPath === declared.notarize?.app) return;
    add({ role: platform === "win" ? "exe" : "file", source: resolve(entryFile(resolved[index]) ?? declaredPath), restoreTo: declaredPath });
  });
  for (const plan of plans) for (const file of plan?.files ?? []) {
    const relative = posix(path.relative(root, file.stagedPath));
    add({ role: plan.kind === "externalBin" ? "externalBin" : "sidecar", source: file.stagedPath, restoreTo: relative });
  }
  const stage = declared.sign?.stageReceipt;
  if (stage) {
    const receiptPath = stage.receipt ?? "src-tauri/binaries/stage-sidecar.json";
    add({ role: "receipt", source: path.resolve(root, receiptPath), restoreTo: receiptPath });
    let rows = [];
    try { rows = JSON.parse(readFile(path.resolve(root, receiptPath))).files ?? []; } catch { rows = []; }
    for (const row of rows) if (typeof row?.path === "string" && exists(path.resolve(root, row.path))) add({ role: "file", source: path.resolve(root, row.path), restoreTo: row.path });
    for (const file of Object.keys(stage.bind ?? {})) if (exists(path.resolve(root, file))) add({ role: "file", source: path.resolve(root, file), restoreTo: file });
  }
  for (const file of identityFiles) add({ role: "identity", source: path.resolve(root, file), restoreTo: file });
  return payload;
}

/** The feature-tree text with every absolute root replaced by a marker, so another checkout can read it back (see denormalizeTree). */
export function normalizeTree(text, roots) {
  if (typeof text !== "string") return null;
  let out = text;
  for (const root of [...new Set(roots.filter(Boolean))].sort((a, b) => b.length - a.length)) out = out.replaceAll(root, TREE_ROOT).replaceAll(root.replaceAll("\\", "/"), TREE_ROOT);
  return out;
}
export const denormalizeTree = (text, root) => (typeof text === "string" ? text.replaceAll(TREE_ROOT, root) : undefined);

export function writeStoredAppReceipt({ stateRoot, commit, selected, expected, workDir, writeFile = fs.writeFileSync, mkdir = fs.mkdirSync }) {
  mkdir(stateRoot, { recursive: true });
  const file = path.join(stateRoot, STORED_APP_RECEIPT);
  writeFile(file, `${JSON.stringify({ schema: STORED_APP_RECEIPT_SCHEMA, commit, workspace: selected.workspace, step: selected.step, workDir, expected }, null, 2)}\n`);
  return file;
}

export function readStoredAppReceipt(file, { readFile = fs.readFileSync } = {}) {
  const receipt = JSON.parse(readFile(file, "utf8"));
  if (receipt?.schema !== STORED_APP_RECEIPT_SCHEMA || typeof receipt.workDir !== "string" || typeof receipt.expected !== "object" || receipt.expected === null) throw new HalfRefusal(`${file} is not a ${STORED_APP_RECEIPT_SCHEMA} receipt`);
  return receipt;
}

export const isInside = isUnder;

// The tools the build half records in unsigned-app.json. A Swift app records its swift, a Go app its go; only a Rust app asks cargo and rustc.
export function collectBuildAppTools({ projectType, packageManager = "pnpm", nodeVersion = process.version, toolOutput }) {
  const tools = { node: nodeVersion, packageManager: toolOutput(packageManager, ["--version"]) };
  if (projectType === "swiftpm") tools.swift = toolOutput("swift", ["--version"]);
  else if (projectType === "go") tools.go = toolOutput("go", ["version"]);
  else { tools.cargo = toolOutput("cargo", ["--version"]); tools.rustc = toolOutput("rustc", ["-vV"]); }
  return tools;
}

// The sign half records the tools the build half recorded and asks no cargo or rustc. A store written before swift or go was recorded is read-only probed once for the missing one.
export function resolveSignOnlyTools({ recorded, triples, projectType, packageNode = process.version, toolOutput }) {
  const tools = { ...recorded, packageNode };
  if (!/^host:\s*\S+/m.test(String(tools.rustc ?? ""))) tools.rustc = `${tools.rustc ?? "rustc (not recorded by the build half)"}\nhost: ${triples[0]}`;
  tools.rustHost = /^host:\s*(\S+)/m.exec(tools.rustc)?.[1];
  if (projectType === "swiftpm" && !tools.swift) tools.swift = String(toolOutput("swift", ["--version"]) ?? "").trim() || undefined;
  if (projectType === "go" && !tools.go) tools.go = String(toolOutput("go", ["version"]) ?? "").trim() || undefined;
  return tools;
}
