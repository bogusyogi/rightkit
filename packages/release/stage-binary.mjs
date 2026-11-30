import { statSync } from "node:fs";
import path from "node:path";
import { replaceFileInPlace } from "./in-place-install.mjs";
import { resolveTargetRoot } from "./cargo-target.mjs";

export const DEV_STAGE_DIRECTORY = ".rightkit-dev-bin";

export function stagedBinaryPath({ root, name, triple = null }) {
  if (typeof name !== "string" || !name || name !== path.basename(name) || name === "." || name === "..") throw new Error("staged binary name must be a bare file name");
  if (triple !== null && !/^[A-Za-z0-9_.-]+$/.test(triple)) throw new Error("staged binary triple is not a safe path segment");
  return path.join(path.resolve(root), DEV_STAGE_DIRECTORY, triple ?? "host", name);
}

export function stageDevelopmentBinary({ root, source, name = path.basename(source), triple = null }) {
  const from = path.resolve(root, source);
  if (!statSync(from).isFile()) throw new Error(`staged binary source is not a file: ${from}`);
  const destination = stagedBinaryPath({ root, name, triple });
  replaceFileInPlace(from, destination);
  return destination;
}

const profileDirectory = (profile) => (profile === "dev" || profile === "test" ? "debug" : profile === "bench" ? "release" : profile);

export function resolveStageSource(entry, { root, resolveTarget = resolveTargetRoot, platform = process.platform, managedOutputDirs = [] } = {}) {
  if (entry.source) {
    const from = path.resolve(root, entry.source);
    const unique = [...new Set(managedOutputDirs)];
    const segments = path.relative(path.resolve(root), from).split(path.sep).filter(Boolean);
    const at = segments.indexOf("target");
    if (unique.length && at >= 0 && !segments.includes("..")) {
      if (unique.length > 1) {
        const error = new Error(`development stage source ${JSON.stringify(entry.source)} is under a Cargo target directory, but this build's receipts name ${unique.length} output directories; name the workspace with manifestPath and bin instead`);
        error.code = "DEV_OUTPUT_AMBIGUOUS";
        throw error;
      }
      return path.join(unique[0], ...segments.slice(at + 1));
    }
    return from;
  }
  if (!entry.manifestPath || !entry.bin) throw new Error("development stage entry needs source, or manifestPath and bin");
  const target = resolveTarget(path.resolve(root, entry.manifestPath));
  const file = platform === "win32" ? `${entry.bin}.exe` : entry.bin;
  return path.join(target, ...(entry.targetTriple ? [entry.targetTriple] : []), profileDirectory(entry.profile ?? "dev"), file);
}

export function validateStageEntries(entries, label) {
  if (entries === undefined) return [];
  if (!Array.isArray(entries)) throw new Error(`${label} must be an array`);
  for (const [index, entry] of entries.entries()) {
    if (!entry || typeof entry !== "object" || (!entry.source && !(entry.manifestPath && entry.bin))) throw new Error(`${label}[${index}] needs source, or manifestPath and bin`);
    if (entry.name !== undefined) stagedBinaryPath({ root: ".", name: entry.name });
    if (entry.targetTriple !== undefined) stagedBinaryPath({ root: ".", name: "x", triple: entry.targetTriple });
  }
  return entries;
}

export function stageDevelopmentBinaries(entries, { root, platform = process.platform, resolveTarget, managedOutputDirs = [] } = {}) {
  return entries.map((entry) => {
    const source = resolveStageSource(entry, { root, platform, resolveTarget, managedOutputDirs });
    const name = entry.name ?? path.basename(source);
    return stageDevelopmentBinary({ root, source, name, triple: entry.targetTriple ?? null });
  });
}
