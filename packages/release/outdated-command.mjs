#!/usr/bin/env node
import { existsSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawn } from "./background-process.mjs";

export const OUTDATED_PACKAGE = "@rightkit/outdated";
export const OUTDATED_BIN = "right-update";

export const UPDATE_COMMAND = "pnpm exec right-release update run";

export class OutdatedUnavailableError extends Error {
  constructor(message) {
    super(message);
    this.name = "OutdatedUnavailableError";
    this.code = "OUTDATED_UNAVAILABLE";
  }
}

const here = () => path.dirname(fileURLToPath(import.meta.url));

export function findOutdatedPackage(fromDir = here()) {
  let directory = realpathSync(fromDir);
  for (;;) {
    if (path.basename(directory) !== "node_modules") {
      const candidate = path.join(directory, "node_modules", ...OUTDATED_PACKAGE.split("/"));
      if (existsSync(path.join(candidate, "package.json"))) return realpathSync(candidate);
    }
    const parent = path.dirname(directory);
    if (parent === directory) return null;
    directory = parent;
  }
}

export function resolveOutdatedBin(fromDir = here()) {
  const root = findOutdatedPackage(fromDir);
  if (root === null) {
    throw new OutdatedUnavailableError(`${OUTDATED_PACKAGE} is not installed for @rightkit/release; reinstall @rightkit/release so its pinned dependency is present`);
  }
  let manifest;
  try {
    manifest = JSON.parse(readFileSync(path.join(root, "package.json"), "utf8"));
  } catch {
    throw new OutdatedUnavailableError(`${OUTDATED_PACKAGE} has an unreadable package.json at ${root}`);
  }
  const named = typeof manifest.bin === "string" ? manifest.bin : manifest.bin?.[OUTDATED_BIN];
  if (manifest.name !== OUTDATED_PACKAGE || typeof named !== "string" || named === "") {
    throw new OutdatedUnavailableError(`${root} is not an ${OUTDATED_PACKAGE} that provides ${OUTDATED_BIN}`);
  }
  const file = path.resolve(root, named);
  const relative = path.relative(root, file);
  if (relative === "" || relative.startsWith("..") || path.isAbsolute(relative) || !existsSync(file)) {
    throw new OutdatedUnavailableError(`${OUTDATED_PACKAGE} ${manifest.version ?? ""} lists ${OUTDATED_BIN} at ${named}, which is not installed`);
  }
  return file;
}

export function runOutdated(argv, { fromDir = here(), cwd = process.cwd(), env = process.env, stdio = "inherit" } = {}) {
  const bin = resolveOutdatedBin(fromDir);
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [bin, ...argv], { cwd, env, stdio, windowsHide: true });
    child.on("error", reject);
    child.on("exit", (code) => resolve(code ?? 1));
  });
}

const MANIFEST_COMMANDS = new Set(["check", "apply", "gate", "land", "discard", "run"]);

export function missingManifestMessage(argv, { cwd = process.cwd(), fromDir = here() } = {}) {
  if (!MANIFEST_COMMANDS.has(argv[0])) return null;
  const repoFlag = argv.findIndex((arg) => arg === "--repo" || arg.startsWith("--repo="));
  const repo = path.resolve(cwd, repoFlag < 0 ? "." : argv[repoFlag] === "--repo" ? (argv[repoFlag + 1] ?? ".") : argv[repoFlag].slice("--repo=".length));
  if (existsSync(path.join(repo, ".rightkit", "update.json"))) return null;
  const outdated = findOutdatedPackage(fromDir);
  const schema = outdated === null ? "the schema shipped as update.schema.json in @rightkit/outdated" : path.join(outdated, "update.schema.json");
  return `${repo} has no .rightkit/update.json, which \`update ${argv[0]}\` reads. Create it first (the "Manifest" section of the @rightkit/outdated README; schema: ${schema}), or move the pins by hand: set each @rightkit/* pin in package.json and each rightkit-* crate in the crate manifest to the exact latest version the refusal lists, then refresh pnpm-lock.yaml and the crate lock.`;
}

export async function main(argv = process.argv.slice(2)) {
  const missing = missingManifestMessage(argv);
  if (missing !== null) {
    console.error(`right-release update: ${missing}`);
    process.exitCode = 2;
    return;
  }
  try {
    process.exitCode = await runOutdated(argv);
  } catch (error) {
    console.error(`right-release update: ${error.message}`);
    process.exitCode = error instanceof OutdatedUnavailableError ? 2 : 1;
  }
}

const realOrSelf = (file) => { try { return realpathSync(file); } catch { return path.resolve(file); } };
if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) await main();
