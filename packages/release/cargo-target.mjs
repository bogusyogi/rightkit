#!/usr/bin/env node
import { realpathSync } from "node:fs";
import { execFileSync } from "./background-process.mjs";
import { carriedOutputDir } from "./stage-seam.mjs";
import { runCargoSync } from "./managed-cargo.mjs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export function resolveTargetRoot(manifestPath, options = {}) {
  if (!manifestPath) throw new Error("resolveTargetRoot requires a Cargo.toml manifest path");
  const execute = options.execFileSync ?? execFileSync;
  if (!options.execFileSync) { const receipt = carriedOutputDir(options.env ?? process.env, manifestPath); if (receipt) return path.resolve(receipt); }
  let output;
  try {
    const args = ["metadata", "--offline", "--format-version", "1", "--no-deps", "--manifest-path", manifestPath];
    if (options.execFileSync) {
      output = execute("cargo", args, { cwd: path.dirname(manifestPath), ...(options.env ? { env: options.env } : {}), encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
    } else {
      const result = runCargoSync(args, { cwd: path.dirname(manifestPath), ...(options.env ? { env: options.env } : {}), encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
      if (result.error) throw result.error;
      if (result.status !== 0) throw new Error(String(result.stderr ?? "").trim() || `exited ${result.status}`);
      if (typeof result.outputDir === "string") return path.resolve(result.outputDir);
      output = result.stdout;
    }
  } catch (error) {
    throw new Error(`metadata failed for ${manifestPath}: ${error.message}`);
  }
  const { target_directory: directory } = JSON.parse(output);
  if (typeof directory !== "string" || directory.length === 0 || !path.isAbsolute(directory)) {
    throw new Error(`metadata for ${manifestPath} did not report an absolute target_directory`);
  }
  return path.resolve(directory);
}

const realOrSelf = (file) => { try { return realpathSync(file); } catch { return path.resolve(file); } };
if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) {
  const manifestPath = process.argv[2];
  if (!manifestPath) {
    console.error("usage: cargo-target.mjs <path-to-Cargo.toml>");
    process.exit(1);
  }
  try {
    process.stdout.write(`${resolveTargetRoot(manifestPath)}\n`);
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
