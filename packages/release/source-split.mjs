import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { CHECKOUT_ENV, readDoorRun } from "./gate-stages.mjs";

export { CHECKOUT_ENV };
export const SOURCE_SPLIT_CODE = "RK_SOURCE_SPLIT";
export const SOURCE_SPLIT_UNSUPPORTED = "RK_SOURCE_SPLIT_UNSUPPORTED";

export class SourceSplitError extends Error {
  constructor(message, code = SOURCE_SPLIT_CODE) { super(message); this.name = "SourceSplitError"; this.code = code; }
}

const real = (p) => { try { return fs.realpathSync.native(p); } catch { return path.resolve(p); } };
const fold = (p) => (process.platform === "win32" || process.platform === "darwin" ? p.toLowerCase() : p);
const contains = (parent, child) => { const rel = path.relative(fold(real(parent)), fold(real(child))); return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel)); };

export function readSourceSplit({ env = process.env, cwd = process.cwd(), run = spawnSync, readFile, alive } = {}) {
  const named = env[CHECKOUT_ENV];
  if (named === undefined || named === "") return null;
  if (!path.isAbsolute(named)) throw new SourceSplitError(`${CHECKOUT_ENV} must be an absolute path (got ${JSON.stringify(named)})`);
  const common = run("git", ["rev-parse", "--git-common-dir"], { cwd: named, encoding: "utf8", windowsHide: true });
  if (common.status !== 0 || !String(common.stdout).trim()) throw new SourceSplitError(`${CHECKOUT_ENV} ${named} is not a git checkout`);
  const commonDir = path.resolve(named, String(common.stdout).trim());
  const found = readDoorRun({ env, commonDir, ...(readFile ? { readFile } : {}), ...(alive ? { alive } : {}) });
  if (found.problem) throw new SourceSplitError(`no live door run ${found.problem === "ended" ? "(it has ended)" : "(RK_GATE_RUN names none)"} under ${named}; a source split exists only inside one`);
  const source = found.run.source;
  if (!source || typeof source !== "object") throw new SourceSplitError("the live door run carries no source split");
  for (const key of ["checkout", "snapshot"]) if (typeof source[key] !== "string" || !path.isAbsolute(source[key])) throw new SourceSplitError(`the door run's source.${key} is not an absolute path`);
  for (const key of ["commit", "tree"]) if (!/^[0-9a-f]{40}([0-9a-f]{24})?$/.test(source[key] ?? "")) throw new SourceSplitError(`the door run's source.${key} is not an object id`);
  if (typeof source.appDir !== "string" || source.appDir.startsWith("/") || source.appDir.split("/").includes("..") || source.appDir.includes("\\")) throw new SourceSplitError("the door run's source.appDir is not a contained relative path");
  if (real(source.checkout) !== real(named)) throw new SourceSplitError(`the door run was made in ${source.checkout}, not in ${named}`);
  if (found.run.commit !== source.commit) throw new SourceSplitError("the door run's commit and its source split's commit differ");
  const appRoot = source.appDir === "." ? source.snapshot : path.join(source.snapshot, ...source.appDir.split("/"));
  if (!contains(source.snapshot, cwd)) throw new SourceSplitError(`this process runs in ${cwd}, outside the snapshot ${source.snapshot} its door run names; a split child runs only inside the snapshot`);
  return Object.freeze({
    checkout: source.checkout, snapshot: source.snapshot, commit: source.commit, tree: source.tree, appDir: source.appDir, commonDir,
    appRoot, checkoutAppRoot: source.appDir === "." ? source.checkout : path.join(source.checkout, ...source.appDir.split("/")),
    stage: found.run.stage,
  });
}

export const inSnapshot = (split, file) => contains(split.snapshot, file);

export function doorContextFor({ cwd = process.cwd(), env = process.env, run = spawnSync } = {}) {
  const split = readSourceSplit({ env, cwd, run });
  if (split) return { commonDir: split.commonDir, commit: split.commit, split };
  const git = (args) => { const r = run("git", args, { cwd, encoding: "utf8" }); return r.status === 0 ? String(r.stdout).trim() : ""; };
  const common = git(["rev-parse", "--git-common-dir"]);
  if (!common) return null;
  return { commonDir: path.resolve(cwd, common), commit: git(["rev-parse", "HEAD"]), split: null };
}
