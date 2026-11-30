import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { resolveSelectedCommit } from "./committed-source.mjs";
import { canonicalRepositoryIdentity } from "./ownership-approval.mjs";
import { assertPrimaryReleaseCheckout } from "./release-invocation.mjs";
import { brandReleaseSource, isReleaseSource } from "./release-source-brand.mjs";
import { assertCleanSource } from "./source-gate.mjs";
import { SOURCE_SPLIT_CODE, SourceSplitError, inSnapshot, readSourceSplit } from "./source-split.mjs";

export const RELEASE_SOURCE_IDENTITY_CODE = "RK_SOURCE_IDENTITY";
export const NO_REPOSITORY_CODE = "RK_SOURCE_NO_REPOSITORY";

export class ReleaseSourceError extends Error {
  constructor(message, code = RELEASE_SOURCE_IDENTITY_CODE) { super(message); this.name = "ReleaseSourceError"; this.code = code; }
}

const contexts = new WeakMap();

const OBJECT_ID = /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/;

function plainGit(git, cwd, args) {
  const result = git("git", args, { cwd, encoding: "utf8", windowsHide: true, maxBuffer: 64 * 1024 * 1024 });
  if (result?.status !== 0) throw new Error(`git ${args.join(" ")} failed: ${String(result?.stderr ?? "").trim() || "no output"}`);
  return String(result.stdout);
}

export function resolveReleaseSource({ cwd = process.cwd(), env = process.env, git = spawnSync, readFile, alive } = {}) {
  const context = Object.freeze({ cwd, env, git, ...(readFile ? { readFile } : {}), ...(alive ? { alive } : {}) });
  const split = readSourceSplit({ env, cwd, run: git, ...(readFile ? { readFile } : {}), ...(alive ? { alive } : {}) });
  if (split) {
    let objects;
    try { objects = resolveSelectedCommit(split.checkout, split.commit, { runner: git }); }
    catch (error) { throw new SourceSplitError(`the door run's commit ${split.commit.slice(0, 12)} cannot be read from the object database of ${split.checkout}: ${error.message}`); }
    if (objects.commit !== split.commit) throw new SourceSplitError(`the object database of ${split.checkout} answers ${objects.commit} for the door run's commit ${split.commit}`);
    if (objects.tree !== split.tree) throw new SourceSplitError(`the door run records tree ${split.tree.slice(0, 12)} for commit ${split.commit.slice(0, 12)}, but the object database says ${objects.tree.slice(0, 12)} (R3)`);
    const source = brandReleaseSource(Object.freeze({
      mode: "snapshot", commit: objects.commit, tree: objects.tree, checkout: split.checkout, checkoutAppRoot: split.checkoutAppRoot,
      snapshot: split.snapshot, appRoot: split.appRoot, commonDir: split.commonDir,
    }));
    contexts.set(source, context);
    return source;
  }
  let repoRoot = "";
  let detail = "";
  try { repoRoot = plainGit(git, cwd, ["rev-parse", "--show-toplevel"]).trim(); } catch (error) { detail = ` (${error.message})`; }
  if (!repoRoot) throw new ReleaseSourceError(`${cwd} is not inside a Git repository${detail}`, NO_REPOSITORY_CODE);
  repoRoot = path.normalize(repoRoot);
  const commit = plainGit(git, repoRoot, ["rev-parse", "HEAD"]).trim();
  const tree = plainGit(git, repoRoot, ["rev-parse", `${commit}^{tree}`]).trim();
  if (!OBJECT_ID.test(commit) || !OBJECT_ID.test(tree)) throw new Error("the checkout's HEAD is not a commit");
  const source = brandReleaseSource(Object.freeze({ mode: "checkout", commit, tree, repoRoot, appRoot: path.resolve(cwd) }));
  contexts.set(source, context);
  return source;
}

export function requireReleaseSource(source) {
  if (!isReleaseSource(source)) throw new SourceSplitError("the release source was not resolved by resolveReleaseSource; a hand-built source carries no identity");
  return source;
}

export const isSnapshotSource = (source) => requireReleaseSource(source).mode === "snapshot";
export const gitRootOf = (source) => (requireReleaseSource(source).mode === "snapshot" ? source.checkout : source.repoRoot);
export const sourceRootOf = (source) => (requireReleaseSource(source).mode === "snapshot" ? source.snapshot : source.repoRoot);

export function assertReleaseSource(source, { commandId = "release", env, git, skipPrimaryCheckout = false, skipCleanCheck = false } = {}) {
  requireReleaseSource(source);
  const context = contexts.get(source);
  const runGit = git ?? context.git;
  const environment = env ?? context.env;
  if (source.mode === "checkout") {
    if (!skipPrimaryCheckout) assertPrimaryReleaseCheckout(source.repoRoot, environment);
    if (!skipCleanCheck) assertCleanSource({ status: plainGit(runGit, source.repoRoot, ["status", "--porcelain=v1", "-z", "--untracked-files=all"]), commandId });
    return source;
  }
  const again = resolveReleaseSource({ ...context, env: environment, git: runGit });
  if (again.mode !== "snapshot") throw new SourceSplitError("the door run's source split is gone; nothing may continue from a snapshot that is no longer proven");
  for (const key of ["commit", "tree", "checkout", "snapshot", "appRoot", "checkoutAppRoot"]) {
    if (again[key] !== source[key]) throw new SourceSplitError(`the door run's source.${key} changed while ${commandId} ran`);
  }
  if (!skipPrimaryCheckout) assertPrimaryReleaseCheckout(source.checkout, environment, { split: true });
  return source;
}

export function assertInsideSource(source, file, label = "a source file") {
  if (!isSnapshotSource(source)) return;
  if (typeof file !== "string" || !file) throw new ReleaseSourceError(`${label} has no path; a split build reads only the snapshot of ${source.commit.slice(0, 12)}`);
  if (!inSnapshot({ snapshot: source.snapshot }, path.resolve(file))) {
    throw new ReleaseSourceError(`${label} ${file} is outside the snapshot ${source.snapshot} of ${source.commit.slice(0, 12)}; a split build reads the commit's snapshot and never the checkout (R5)`);
  }
}

export function assertBindsSource(source, record, label = "the record") {
  requireReleaseSource(source);
  if (!record || typeof record !== "object") throw new ReleaseSourceError(`${label} is missing, so it cannot be bound to commit ${source.commit.slice(0, 12)}`);
  if (record.commit !== source.commit) throw new ReleaseSourceError(`${label} is for commit ${String(record.commit ?? "(none)").slice(0, 12)}, not the selected commit ${source.commit.slice(0, 12)} (R4)`);
  if (record.tree !== undefined && record.tree !== source.tree) throw new ReleaseSourceError(`${label} is for tree ${String(record.tree).slice(0, 12)}, not the selected commit's tree ${source.tree.slice(0, 12)} (R4)`);
}

export function snapshotSourceIdentity(source, git = spawnSync) {
  if (!isSnapshotSource(source)) throw new ReleaseSourceError("snapshotSourceIdentity is for a door source split");
  const origin = plainGit(git, source.checkout, ["remote", "get-url", "origin"]).trim();
  return { commit: source.commit, tree: source.tree, repositoryIdentity: canonicalRepositoryIdentity(origin) };
}

export { SOURCE_SPLIT_CODE };
