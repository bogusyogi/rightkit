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
export const RESUME_REFUSED = "--resume-from is not available for a Tauri recipe target: `right-release package` always starts from the unsigned app the gate stored and verifies it before it signs, and `right-release build-app` always builds from the commit";
export const MIN_GATE_FOR_STORED_APP = "0.6.7";
export const BUILD_APP_COMMAND = "pnpm exec right-release build-app --platform mac|win";
const TREE_ROOT = "\u0000rightkit-root\u0000";

/** A Tauri recipe target is the one the two halves handle. Any other target keeps the one-command flow it has always had. */
export const SPLIT_PLATFORMS = Object.freeze(["mac"]);
export const isRecipeTarget = (platform, target) => SPLIT_PLATFORMS.includes(platform) && ((platform === "mac" && Boolean(target?.macPackage)) || (platform === "win" && Boolean(target?.winPackage)));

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

export const buildAppOutDir = (env = process.env) => path.join(env.GATE_TARGET_DIR, STORE_OUTPUT);

const posix = (value) => String(value).replaceAll("\\", "/");
const entryFile = (entry) => (typeof entry === "string" ? entry : entry?.file);
const isUnder = (child, parent) => { const rel = path.relative(parent, child); return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel)); };

/**
 * What the build half carries into the store, as { role, source (absolute), restoreTo (app-relative, as the config declares it), store }.
 * `declared` is the raw target, `expanded` the target after the recipe expanded it (same order of sign.prePackageFiles); `resolve` turns a
 * declared or expanded path into the file the build wrote; `plans` are the planned sidecar and externalBin files; `identityOut` is the
 * windows.identity output folder. Every payload root must exist. Nothing is signed or read from a credential store here.
 */
export function collectPayload({ platform, root, declared, expanded, resolve, plans = [], identityFiles = [], readFile = (file) => fs.readFileSync(file, "utf8"), exists = fs.existsSync }) {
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
  if (platform === "mac") {
    add({ role: "app", source: resolve(expanded.notarize.app), restoreTo: declared.notarize.app });
  }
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
