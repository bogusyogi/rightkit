import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { CHECKOUT_ENV, readDoorRun } from "./gate-stages.mjs";

export { CHECKOUT_ENV };
export const SOURCE_SPLIT_CODE = "RK_SOURCE_SPLIT";
export const SOURCE_SPLIT_UNSUPPORTED = "RK_SOURCE_SPLIT_UNSUPPORTED";

const OBJECT_ID = /^[0-9a-f]{40}([0-9a-f]{24})?$/;
const REPO_KEY = /^[0-9a-f]{16}$/;
export const GO_GATE_SNAPSHOT_LANES = Object.freeze(new Set(["setup", "b", "build", "package", "test"]));

export class SourceSplitError extends Error {
  constructor(message, code = SOURCE_SPLIT_CODE) { super(message); this.name = "SourceSplitError"; this.code = code; }
}

const real = (p) => { try { return fs.realpathSync.native(p); } catch { return path.resolve(p); } };
const fold = (p) => (process.platform === "win32" || process.platform === "darwin" ? p.toLowerCase() : p);
const contains = (parent, child) => { const rel = path.relative(fold(real(parent)), fold(real(child))); return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel)); };

export function goGateRepoKey(commonDir) {
  let normalized = real(commonDir).replaceAll("\\", "/").replace(/\/+$/, "");
  if (normalized.length > 1 && normalized[1] === ":") {
    normalized = normalized[0].toLowerCase() + normalized.slice(1);
  }
  return createHash("sha256").update(normalized).digest("hex").slice(0, 16);
}

export function hasGoGateSnapshotEnv(env = process.env) {
  const commit = String(env?.GATE_COMMIT ?? "").trim();
  const home = String(env?.GATE_HOME ?? "").trim();
  const workspace = String(env?.GATE_WORKSPACE ?? "").trim();
  const lane = String(env?.GATE_LANE ?? "").trim();
  return Boolean(commit && home && workspace && GO_GATE_SNAPSHOT_LANES.has(lane));
}

function locateGoGateSnapshot(cwd, env = process.env) {
  if (!hasGoGateSnapshotEnv(env)) return null;
  const gateHome = String(env.GATE_HOME ?? "").trim();
  if (!path.isAbsolute(gateHome)) return null;
  const buildsRoot = real(path.join(gateHome, "builds"));
  const cwdReal = real(cwd);
  if (!contains(buildsRoot, cwdReal)) return null;
  const buildsParts = buildsRoot.split(/[\\/]+/).filter(Boolean);
  const cwdParts = cwdReal.split(/[\\/]+/).filter(Boolean);
  const relParts = cwdParts.slice(buildsParts.length);
  if (relParts.length < 2 || !REPO_KEY.test(relParts[0]) || relParts[1] !== "src") return null;
  const rkey = relParts[0];
  return {
    rkey,
    snapshot: path.join(buildsRoot, rkey, "src"),
    appDir: relParts.length > 2 ? relParts.slice(2).join("/") : ".",
  };
}

const inPlaceAnswers = new Map();
/** The checkout a gate step works in, when the gate runs it in the repository's own folder (Gate after 0.6.12): the checkout is then also
 * the snapshot, since the gate holds the folder at the commit while the step runs. Null when `cwd` is in no checkout at GATE_COMMIT. */
function gateCheckoutAt(cwd, env, run) {
  if (!hasGoGateSnapshotEnv(env)) return null;
  const commit = String(env.GATE_COMMIT).trim();
  const key = `${commit} ${cwd}`;
  if (run === spawnSync && inPlaceAnswers.has(key)) return inPlaceAnswers.get(key);
  const asked = run("git", ["rev-parse", "HEAD", "HEAD^{tree}", "--show-toplevel", "--git-common-dir"], { cwd, encoding: "utf8", windowsHide: true });
  const [head, tree, top, common] = asked?.status === 0 ? String(asked.stdout ?? "").split(/\r?\n/) : [];
  const answer = head === commit && OBJECT_ID.test(tree ?? "") && top && common
    ? { checkout: real(top), tree, commonDir: real(path.resolve(cwd, common)), appDir: path.relative(real(top), real(cwd)).split(path.sep).join("/") || "." }
    : null;
  if (run === spawnSync) inPlaceAnswers.set(key, answer);
  return answer;
}

export function isGoGateSnapshotCwd(cwd = process.cwd(), env = process.env) {
  return locateGoGateSnapshot(cwd, env) !== null || gateCheckoutAt(cwd, env, spawnSync) !== null;
}

function readGoGateSourceSplit({ env, cwd, run, readFile }) {
  if (!hasGoGateSnapshotEnv(env)) return null;
  const gateCommit = String(env.GATE_COMMIT).trim();
  const gateHome = String(env.GATE_HOME).trim();
  const gateLane = String(env.GATE_LANE).trim();
  if (!OBJECT_ID.test(gateCommit)) throw new SourceSplitError(`GATE_COMMIT is not a valid commit object id (got ${JSON.stringify(gateCommit)})`);
  if (!path.isAbsolute(gateHome)) throw new SourceSplitError(`GATE_HOME must be an absolute path (got ${JSON.stringify(gateHome)})`);

  const located = locateGoGateSnapshot(cwd, env);
  if (!located) {
    const here = gateCheckoutAt(cwd, env, run);
    if (!here) return null;
    const appRoot = here.appDir === "." ? here.checkout : path.join(here.checkout, ...here.appDir.split("/"));
    return Object.freeze({
      checkout: here.checkout, snapshot: here.checkout, commit: gateCommit, tree: here.tree, appDir: here.appDir, commonDir: here.commonDir,
      appRoot, checkoutAppRoot: appRoot, stage: gateLane,
    });
  }
  const { rkey, snapshot, appDir } = located;
  const readText = readFile ?? ((file) => fs.readFileSync(file, "utf8"));

  let snapshotHead;
  try { snapshotHead = String(readText(path.join(snapshot, ".git", "HEAD"))).trim(); }
  catch (error) { throw new SourceSplitError(`Go gate snapshot ${snapshot} has no readable .git/HEAD: ${error.message}`); }
  if (snapshotHead !== gateCommit) {
    throw new SourceSplitError(`Go gate snapshot ${snapshot} HEAD is ${snapshotHead || "(empty)"}, not GATE_COMMIT ${gateCommit}`);
  }

  let alternatesText;
  try { alternatesText = String(readText(path.join(snapshot, ".git", "objects", "info", "alternates"))); }
  catch (error) { throw new SourceSplitError(`Go gate snapshot ${snapshot} has no readable .git/objects/info/alternates: ${error.message}`); }
  const alternatesLine = alternatesText.split(/\r?\n/).map((line) => line.trim()).find((line) => line && !line.startsWith("#"));
  if (!alternatesLine || !path.isAbsolute(alternatesLine) || path.basename(alternatesLine).toLowerCase() !== "objects") {
    throw new SourceSplitError(`Go gate snapshot alternates does not point to a git objects directory (got ${JSON.stringify(alternatesLine ?? "")})`);
  }
  const commonDir = real(path.dirname(alternatesLine));
  const expectedKey = goGateRepoKey(commonDir);
  if (expectedKey !== rkey) {
    throw new SourceSplitError(`Go gate snapshot key ${rkey} does not match alternates common dir ${commonDir} (expected ${expectedKey})`);
  }

  let checkout = null;
  const worktrees = run("git", ["--git-dir", commonDir, "worktree", "list", "--porcelain"], {
    cwd: path.dirname(commonDir), encoding: "utf8", windowsHide: true,
  });
  if (worktrees?.status === 0) {
    const first = String(worktrees.stdout ?? "").match(/^worktree (.+)$/m)?.[1]?.trim();
    if (first) checkout = first;
  }
  if (!checkout && path.basename(commonDir).toLowerCase() === ".git") {
    checkout = path.dirname(commonDir);
  }
  if (!checkout) throw new SourceSplitError(`could not resolve primary checkout from Go gate alternates ${commonDir}`);
  checkout = real(checkout);

  const checkoutCommon = run("git", ["rev-parse", "--git-common-dir"], { cwd: checkout, encoding: "utf8", windowsHide: true });
  if (checkoutCommon?.status !== 0 || !String(checkoutCommon.stdout ?? "").trim()) {
    throw new SourceSplitError(`Go gate primary checkout ${checkout} is not a git repository`);
  }
  const resolvedCheckoutCommon = real(path.resolve(checkout, String(checkoutCommon.stdout).trim()));
  if (fold(resolvedCheckoutCommon) !== fold(commonDir)) {
    throw new SourceSplitError(`Go gate primary checkout ${checkout} uses common dir ${resolvedCheckoutCommon}, not snapshot alternates ${commonDir}`);
  }

  const commitCheck = run("git", ["rev-parse", "--verify", "--quiet", `${gateCommit}^{commit}`], { cwd: checkout, encoding: "utf8", windowsHide: true });
  if (commitCheck?.status !== 0 || String(commitCheck.stdout ?? "").trim() !== gateCommit) {
    throw new SourceSplitError(`Go gate commit ${gateCommit} is not present in primary checkout ${checkout}`);
  }
  const treeCheck = run("git", ["rev-parse", "--verify", "--quiet", `${gateCommit}^{tree}`], { cwd: checkout, encoding: "utf8", windowsHide: true });
  const tree = String(treeCheck?.stdout ?? "").trim();
  if (treeCheck?.status !== 0 || !OBJECT_ID.test(tree)) {
    throw new SourceSplitError(`could not resolve tree for Go gate commit ${gateCommit} in ${checkout}`);
  }

  return Object.freeze({
    checkout,
    snapshot,
    commit: gateCommit,
    tree,
    appDir,
    commonDir,
    appRoot: appDir === "." ? snapshot : path.join(snapshot, ...appDir.split("/")),
    checkoutAppRoot: appDir === "." ? checkout : path.join(checkout, ...appDir.split("/")),
    stage: gateLane,
  });
}

export function readSourceSplit({ env = process.env, cwd = process.cwd(), run = spawnSync, readFile, alive } = {}) {
  const named = env[CHECKOUT_ENV];
  if (named === undefined || named === "") {
    return readGoGateSourceSplit({ env, cwd, run, readFile });
  }
  if (!path.isAbsolute(named)) throw new SourceSplitError(`${CHECKOUT_ENV} must be an absolute path (got ${JSON.stringify(named)})`);
  const common = run("git", ["rev-parse", "--git-common-dir"], { cwd: named, encoding: "utf8", windowsHide: true });
  if (common.status !== 0 || !String(common.stdout).trim()) throw new SourceSplitError(`${CHECKOUT_ENV} ${named} is not a git checkout`);
  const commonDir = path.resolve(named, String(common.stdout).trim());
  const found = readDoorRun({ env, commonDir, ...(readFile ? { readFile } : {}), ...(alive ? { alive } : {}) });
  if (found.problem) throw new SourceSplitError(`no live door run ${found.problem === "ended" ? "(it has ended)" : "(RK_GATE_RUN names none)"} under ${named}; a source split exists only inside one`);
  const source = found.run.source;
  if (!source || typeof source !== "object") throw new SourceSplitError("the live door run carries no source split");
  for (const key of ["checkout", "snapshot"]) if (typeof source[key] !== "string" || !path.isAbsolute(source[key])) throw new SourceSplitError(`the door run's source.${key} is not an absolute path`);
  for (const key of ["commit", "tree"]) if (!OBJECT_ID.test(source[key] ?? "")) throw new SourceSplitError(`the door run's source.${key} is not an object id`);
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
