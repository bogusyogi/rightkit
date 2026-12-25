// The same file-only checks run on every gate route, including ci-only.
import { checkForeignSymbols } from "./foreign-symbols.mjs";
import { unrunTests } from "./unrun-tests.mjs";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { main, namedFolders } from "../preflight.mjs";
import { repositoryName } from "../../packages/release/consumer-input-contracts.mjs";
import { loadTomlParse } from "../../packages/release/toml-parser.mjs";
import { parseYaml } from "./workflow-yaml.mjs";
import { assertGateStartFits, matrixMaxParallel, planHost, planHygiene, planningWorkflow, requiredShardCommands, selectionArgs, shardsConfig } from "./shards.mjs";
import { scanTargets, unrecordedViolations } from "./secret-scan.mjs";
import { readSecretScanRecords, scanCrateForSecrets } from "../../packages/release/secret-scan.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (dir, file) => fs.readFileSync(path.join(dir, file), "utf8");
const json = (dir, file) => JSON.parse(read(dir, file));

function sourceCheckout(dir) {
  try { return path.resolve(sourceRelease(dir), "../.."); } catch { return dir; }
}

/** The tree of the files on disk, read as the gate reads it (its commit.go diskTree): in a copy of the index, with new files and without its own notes. */
function diskTree(dir) {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preflight-index-"));
  const index = path.join(scratch, "index");
  const git = (args, input) => execFileSync("git", args, { cwd: dir, env: { ...process.env, GIT_INDEX_FILE: index }, encoding: "utf8", input, maxBuffer: 1 << 28, stdio: ["pipe", "pipe", "pipe"] });
  try {
    const theirs = path.resolve(dir, execFileSync("git", ["rev-parse", "--git-path", "index"], { cwd: dir, encoding: "utf8" }).trim());
    if (fs.existsSync(theirs)) {
      const { mtime } = fs.statSync(theirs);
      fs.copyFileSync(theirs, index);
      fs.utimesSync(index, mtime, mtime); // by its age git knows which files it has to read again
    }
    const hidden = git(["ls-files", "-v", "-z"]).split("\0").filter((row) => /^[Sa-z] /.test(row)).map((row) => `${row.slice(2)}\0`).join("");
    if (hidden) for (const flag of ["--no-assume-unchanged", "--no-skip-worktree"]) git(["update-index", flag, "-z", "--stdin"], hidden);
    git(["-c", "advice.addEmbeddedRepo=false", "-c", "core.safecrlf=false", "add", "--all", "--", ".", ":(exclude,glob)**/.gate-inputs/**", ":(exclude,glob)**/.legion/**"]);
    return git(["write-tree"]).trim();
  } finally { fs.rmSync(scratch, { recursive: true, force: true }); }
}

/** A commit on HEAD that no branch holds, with `tree` as its files: the rules then read uncommitted files as they read a commit. Its one
 * merge base with main is HEAD's own; HEAD's parent is its second parent because the rules about commit messages leave merges out. */
function standIn(dir, tree) {
  const git = (args, options = {}) => execFileSync("git", args, { cwd: dir, encoding: "utf8", ...options }).trim();
  const env = { ...process.env };
  for (const role of ["AUTHOR", "COMMITTER"]) Object.assign(env, { [`GIT_${role}_NAME`]: "preflight", [`GIT_${role}_EMAIL`]: "preflight@example.invalid", [`GIT_${role}_DATE`]: git(["log", "-1", "--format=%cI"]) });
  return git(["commit-tree", tree, "-p", "HEAD", "-p", "HEAD^1", "-m", "Uncommitted files on disk"], { env });
}

/** The commit the rules check and its base. With uncommitted files the gate names the tree of the files on disk (OD-20): there is no commit, so one stands in. */
export function selectedRange(dir, selected) {
  const git = (rev) => execFileSync("git", ["rev-parse", "--verify", rev], { cwd: dir, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  const isTree = () => spawnSync("git", ["cat-file", "-t", selected], { cwd: dir, encoding: "utf8" }).stdout?.trim() === "tree";
  const named = /^[0-9a-f]{40}$/.test(selected ?? "");
  const isHead = named && git("HEAD") === selected;
  if (!isHead && !(named && isTree() && diskTree(dir) === selected)) throw new Error("GATE_COMMIT must match the selected checkout HEAD or the tree of the files on disk");
  // Gate 0.6.10 checks a copy that has the source's objects and no remotes, so main is asked of the source checkout there.
  const main = [dir, sourceCheckout(dir)].map((at) => spawnSync("git", ["rev-parse", "--verify", "-q", "refs/remotes/origin/main"], { cwd: at, encoding: "utf8" }).stdout?.trim()).find(Boolean);
  const onMain = (rev) => Boolean(main) && spawnSync("git", ["merge-base", "--is-ancestor", rev, main], { cwd: dir, stdio: "ignore" }).status === 0;
  let parent;
  try {
    const first = git("HEAD^1^{commit}");
    let second = null;
    try { second = git("HEAD^2^{commit}"); } catch { /* not a merge */ }
    // A merge is compared with main's side of it: main merged into a branch is its second parent, and what main changed is not this branch's change.
    parent = second && !onMain(first) && onMain(second) ? second : first;
  } catch { throw new Error("preflight requires the selected commit's first parent. Fetch checkout history before starting the gate"); }
  return { commit: isHead ? selected : standIn(dir, selected), parent };
}

// Reuse the production selector, shard planner and secret scanner without
// asserting a GitHub identity, dispatching a run or executing shard commands.
export async function planCommitted(dir, parent, commit) {
  const planFor = (host, args) => {
    const output = execFileSync(process.execPath, ["scripts/ci/gate.mjs", "--plan", "--host", host, "--head", commit, ...args], {
      cwd: dir, encoding: "utf8", maxBuffer: 16 * 1024 * 1024,
    });
    const plan = JSON.parse(output);
    if (plan.host !== host) throw new Error(`expected plan for ${host}, got ${plan.host}`);
    return plan;
  };
  const workflow = planningWorkflow(parseYaml(read(dir, ".github/workflows/ci.yml")), parseYaml(read(dir, ".github/workflows/ci-closure.yml")));
  const config = json(dir, "ci/gate.config.json");
  const shards = shardsConfig(json(dir, "ci/shards.json"));
  const all = planFor("linux", ["--universe"]);
  const universe = { rust: all.rust.test, npm: all.npm.test };
  const packages = universe.npm.map((name) => ({ ...json(dir, `${name}/package.json`), dir: name }));
  const swiftTests = ["swift/RightKitSwift"].filter((name) => fs.existsSync(path.join(dir, name, "Tests")));
  const { args } = selectionArgs({ event: "workflow_dispatch", request: { kind: "gate" }, parent });
  const selections = [];
  const counts = {};
  for (const [host, label, platform, arch] of [["windows", "windows-2025", "win32", "x64"], ["macos", "xcode-27", "darwin", "arm64"]]) {
    const selection = planFor(host, args);
    if (selection.all || selection.rust.all || selection.npm.all) throw new Error(`${host} requests every unit without an exception`);
    selections.push(selection);
    const plan = planHost({ host, label, universe, selection, config, shards, maxJobs: matrixMaxParallel(workflow, host) });
    assertGateStartFits({ workflow, key: host, plan });
    counts[host] = [...plan.shards, ...plan.closure].reduce((n, job) => n + requiredShardCommands(job.tokens, {
      config, packages, swiftTests, nativePublication: { platform, arch },
    }).length, 0);
  }
  const { crates, packages: dirs } = planHygiene(selections);
  const targets = scanTargets(crates, dirs);
  return { ...counts, scanned: await scanFolders(dir, targets) };
}

/** The secret scan over the given folders; returns how many it read. A finding the hygiene scan admits by its fixture record is admitted here too; an invalid records file is refused. */
export async function scanFolders(dir, targets) {
  const { records = new Map(), problems: invalid = [] } = readSecretScanRecords(dir);
  const problems = [...invalid];
  for (const target of targets) {
    const violations = await unrecordedViolations(dir, target, scanCrateForSecrets(path.join(dir, target)), records);
    problems.push(...violations.map((file) => `${target}/${file}`));
  }
  if (problems.length) throw new Error(`secret scan refused ${problems.join(", ")}`);
  return targets.length;
}

// Gate 0.6.13 runs in the checkout itself. An older Gate runs in a copy that has no installed packages and reads the source
// checkout's Git objects through one link: the parser is the one installed there.
export function sourceRelease(dir) {
  const link = ".git/objects/info/alternates";
  if (!fs.existsSync(path.join(dir, link))) return path.join(dir, "packages", "release");
  const objects = read(dir, link).trim();
  if (/[\r\n]/.test(objects) || !path.isAbsolute(objects) || path.basename(objects) !== "objects" || path.basename(path.dirname(objects)) !== ".git") {
    throw new Error("expected the gate copy's source Git object directory");
  }
  return path.resolve(objects, "../../packages/release");
}
export function managedInputs(dir, env) {
  if (env.GATE_LANE !== "check") throw new Error("run through the managed gate");
  const { commit, parent } = selectedRange(dir, env.GATE_COMMIT);
  const release = sourceRelease(dir);
  const installed = json(release, "node_modules/smol-toml/package.json");
  const expected = json(root, "packages/release/package.json").dependencies["smol-toml"];
  if (installed.name !== "smol-toml" || installed.version !== expected) {
    throw new Error(`preflight requires the locked smol-toml ${expected} dependency in the source checkout`);
  }
  return { commit, parent, release };
}

/** The package name a Cargo.toml or package.json declares, or null when the file is absent. */
export function manifestName(dir, file) {
  let text;
  try { text = read(dir, file); } catch { return null; }
  if (file.endsWith("package.json")) { try { return JSON.parse(text).name ?? null; } catch { return null; } }
  return /^\[package\][^\[]*?^name\s*=\s*"([^"]+)"/ms.exec(text)?.[1] ?? null;
}

// The isolated repository deliberately has no remotes. Use only the Git
// metadata of the source whose objects the gate has mounted, never its files.
export function sourceRepositoryName(release) {
  const previous = process.env.RK_REPOSITORY_NAME;
  delete process.env.RK_REPOSITORY_NAME;
  try {
    const name = repositoryName(path.resolve(release, "../.."));
    if (!name) throw new Error("preflight requires a GitHub source origin for Windows checkout path limits");
    return name;
  } finally {
    if (previous !== undefined) process.env.RK_REPOSITORY_NAME = previous;
  }
}

async function managed() {
  const { commit, parent, release } = managedInputs(root, process.env);
  process.env.RK_RELEASE_PACKAGE_ROOT = release;
  process.env.RK_PUSH_BEFORE = parent;
  delete process.env.RK_PREFLIGHT_COMPILE_TIER_PASSED;
  const parseToml = loadTomlParse();
  if (!parseToml(read(root, ".gate.toml")).check?.some((check) => check.id === "repository-preflight" && check.reads_commit === true)) {
    throw new Error("repository-preflight must be bound to the selected commit");
  }
  process.env.RK_REPOSITORY_NAME = sourceRepositoryName(release);
  const files = execFileSync("git", ["ls-tree", "-r", "-z", "--name-only", commit], { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 }).split("\0").filter(Boolean);
  const unlinked = checkForeignSymbols({ root, files });
  const problems = [...unrunTests({ root, files, parseToml }), ...(unlinked.problems ?? [])];
  if (unlinked.notRun) console.log(`preflight: declared system functions not looked up: ${unlinked.notRun}`);
  for (const problem of problems) console.error(`preflight: ${problem}`);
  if (problems.length) return 1;
  console.log(`preflight: repository rules on ${commit}${commit === process.env.GATE_COMMIT ? "" : " (uncommitted files on disk)"}, base ${parent}`);
  const folders = namedFolders(process.env.GATE_WORKSPACES, read(root, ".gate.toml"), (file) => manifestName(root, file));
  console.log(`preflight: build named ${(process.env.GATE_WORKSPACES ?? "").trim() || "no workspace"}; unit rules cover ${folders ? folders.join(", ") : "the whole repository"}`);
  const changed = folders ? execFileSync("git", ["diff", "--name-only", "-z", "--no-renames", parent, commit, "--"], { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 }).split("\0").filter(Boolean) : null;
  const code = await main(["--commit", commit], { snapshot: root, folders, changed });
  if (folders) {
    // A build that names its workspaces dispatches no CI (OD-31), so no CI plan is made for it; the folders it named are still read for secrets.
    console.log(`preflight: no CI plan for a build that names its workspaces; ${await scanFolders(root, folders.filter((folder) => fs.existsSync(path.join(root, folder))))} named directories scanned`);
    return code;
  }
  console.log("preflight: planning Windows and macOS commands and scanning their selected inputs");
  const { windows, macos, scanned } = await planCommitted(root, parent, commit);
  console.log(`preflight: ${windows} Windows and ${macos} macOS commands planned, ${scanned} directories scanned`);
  return code;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { process.exitCode = await managed(); }
  catch (error) { console.error(`preflight: ${error.message}`); process.exitCode = 1; }
}
