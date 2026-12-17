// R2.2 cut step 1 (docs/audits/2026-12-06-release-gate-R2.2/05-ORDER-OF-WORK.md, 03-RIGHTKIT-EXTRACTION.md
// section 3.2): `right-release scan` runs one rule of today's planner on the folder it is started in, and
// `right-release steps` prints the step list the RustRight gate runs for one host. Both read the same planner
// (deterministic-scans.mjs planScans), so a rule cannot exist without being in the step list and no rule is
// added or changed here.
//
//   right-release scan --list                  the Class A rule ids, one per line
//   right-release scan <id> [files...]         exit 0 pass, 1 findings, 2 could not run
//   right-release steps --host <h> [--root <dir>] [--runner "<command>"] [--fingerprint <text>]...
//   right-release steps --qualification-plan --host <h> [--root <dir>] [--verify <plan.json>]
//
// A scan id is a rule id (`node-check`) or one row of it (`changelog-version:rightkit-adapt`). With files,
// only those files are planned (the gate's per-file checks pass the files that changed); with none, every
// tracked file is.

import fs from "node:fs";
import os from "node:os";
import crypto from "node:crypto";
import path from "node:path";
import { execFileSync, spawnSync } from "node:child_process";
import { planScans, runScans, scanFailures, scanDeferrals, scanToolPolicyFromPipeline, defaultSpawnAsync, writeTscProject, TSC_PROJECT } from "../deterministic-scans.mjs";
import { CHECKER_DIR, TOOL_FINGERPRINTS, VERSION_FEED, cargoLayoutWord, cargoPackageReads, cargoWorkspace, checkerFeed, checkerFingerprint, FEED_NOT_READ, feedReads, outsideReads, perFileKeyWord, perFileReads, tscReads, tsconfigReach, watchOpens } from "./check-reads.mjs";
import * as appCheck from "../app-check.mjs";
import * as lockGraph from "../lock-graph.mjs";
import * as crateWorkspaces from "../crate-workspaces.mjs";
import { pathDependencyDirs } from "../crate-graph.mjs";
import { loadTomlParse } from "../toml-parser.mjs";
import { repositoryName } from "../consumer-input-contracts.mjs";

// The Class A rules today's planner can emit. `scan --list` prints these, and the generator refuses a planned
// Class A row whose rule is not here (gate/scan-steps.test.mjs holds the two in step).
// `app-rules` is the app check of `right-release check` (app-check.mjs RULES at the release tier), which the old
// gate runs with its Class A; it is one check of its own here.
export const CLASS_A_RULES = Object.freeze([
  "actionlint", "app-rules", "advisory-exceptions", "biome", "cargo-audit", "cargo-deny", "cargo-metadata", "cargo-package-list",
  "changelog-version", "dependency-freshness", "eslint", "feature-coverage", "generated-docs", "ghsa-audit",
  "gradle-lock", "json-parse", "license", "node-check", "ownership-catalog", "oxlint", "path-policy", "pnpm-audit",
  "pnpm-lockfile", "python-lock", "qa-runner-version", "rightkit-version-feed", "rustfmt", "secret-scan",
  "shellcheck", "signing-notary-readiness", "signing-receipt-in-snapshot", "suite-api", "swift-lock", "toml-parse",
  "tsc", "yaml-parse",
]);

// Rules the gate runs per file: the gate hands the command the files that changed, and keeps a pass per file.
export const PER_FILE = Object.freeze({
  "rustfmt": ["*.rs"],
  "node-check": ["*.mjs", "*.js", "*.cjs"],
  "json-parse": ["*.json"],
  "toml-parse": ["*.toml"],
  "yaml-parse": ["*.yml", "*.yaml"],
});

// One install per pnpm lock root (RightKit has four: the root, e2e-app, desktop-app-template, sync-worker).
export const lockRootsOf = (tracked) => tracked.filter((f) => f === "pnpm-lock.yaml" || f.endsWith("/pnpm-lock.yaml")).map((f) => path.posix.dirname(f)).sort();

// Rules whose planned row lists every file it reads (`files`), so the row's reads can be that list.
const READS_ARE_FILES = new Set(["changelog-version", "ownership-catalog", "rightkit-version-feed", "signing-receipt-in-snapshot", "swift-lock"]);

// App rules that read the history between the trunk and the commit.
export const HISTORY_RULES = Object.freeze(["commit-citations", "lint-waiver-added"]);

const ruleOf = (id) => String(id).split(":")[0];

// These rules actually read Cargo state (or use the pinned Rust formatter). The
// other built-in scans run through the Node checker. A package script is not
// classified from the name of its launcher: arbitrary test execution is moved
// out of preflight below and retains its declared compilation boundary.
const CARGO_CHECK_RULES = new Set(["cargo-audit", "cargo-deny", "cargo-metadata", "cargo-package-list", "rustfmt"]);
const checkKind = (rule) => CARGO_CHECK_RULES.has(rule) ? "cargo" : "node";
export const preflightScan = (row) => row.class === "A" && row.kind !== "test";

// The tracked paths that are links in the commit (git mode 120000): a checkout that cannot make links holds them as files.
export function trackedLinks(root) {
  try {
    return new Set(execFileSync("git", ["ls-files", "-s", "-z"], { cwd: root, encoding: "utf8", maxBuffer: 1 << 30, windowsHide: true }).split("\0").filter(Boolean)
      .map((l) => /^120000 [0-9a-f]+ \d\t(.*)$/s.exec(l)?.[1]).filter((f) => f !== undefined));
  } catch { return new Set(); }
}

export function trackedFiles(root) {
  try {
    return execFileSync("git", ["ls-files", "-z"], { cwd: root, encoding: "utf8", maxBuffer: 1 << 30, windowsHide: true }).split("\0").filter(Boolean);
  } catch {
    const out = [];
    const walk = (rel) => {
      for (const entry of fs.readdirSync(path.join(root, rel), { withFileTypes: true })) {
        if (entry.name === ".git" || entry.name === "node_modules" || entry.name === "target") continue;
        const child = rel ? `${rel}/${entry.name}` : entry.name;
        if (entry.isDirectory()) walk(child); else if (entry.isFile()) out.push(child);
      }
    };
    walk("");
    return out.sort();
  }
}

// A whole-tree plan is the same for every check of one commit, so `scan` keeps it beside the temp folder,
// keyed by the commit's tree, the host and the planner's own bytes. The gate runs a few hundred scans of
// one commit; each would otherwise plan every tracked file again. Never used when files are named.
function treeId(root) {
  try {
    const status = execFileSync("git", ["status", "--porcelain", "--untracked-files=no"], { cwd: root, encoding: "utf8", windowsHide: true });
    if (status.trim()) return null;
    return execFileSync("git", ["rev-parse", "HEAD^{tree}"], { cwd: root, encoding: "utf8", windowsHide: true }).trim();
  } catch { return null; }
}
const PLANNER_DIGEST = (() => {
  const hash = crypto.createHash("sha256");
  for (const f of ["../deterministic-scans.mjs", "./scan-steps.mjs"]) { try { hash.update(fs.readFileSync(new URL(f, import.meta.url))); } catch { hash.update(f); } }
  return hash.digest("hex").slice(0, 16);
})();

// One JSON value per clean commit tree, host and planner, kept beside the temp folder (see memoPlan).
function memoJson(root, what, make, dir = path.join(os.tmpdir(), "rk-scan-plans")) {
  const tree = treeId(root);
  const file = tree ? path.join(dir, `${tree}-${what}-${PLANNER_DIGEST}-${crypto.createHash("sha256").update(path.resolve(root)).digest("hex").slice(0, 12)}.json`) : null;
  if (file) { try { return JSON.parse(fs.readFileSync(file, "utf8")); } catch { /* make it */ } }
  const value = make();
  if (file) {
    try { fs.mkdirSync(dir, { recursive: true }); const tmp = `${file}.${process.pid}.tmp`; fs.writeFileSync(tmp, JSON.stringify(value)); fs.renameSync(tmp, file); } catch { /* made again next time */ }
  }
  return value;
}

export function memoPlan(root, { platform = process.platform, includeTests = false, dir = path.join(os.tmpdir(), "rk-scan-plans") } = {}) {
  const tree = treeId(root);
  const file = tree ? path.join(dir, `${tree}-${platform}-${includeTests ? "t" : "n"}-${PLANNER_DIGEST}-${crypto.createHash("sha256").update(path.resolve(root)).digest("hex").slice(0, 12)}.json`) : null;
  if (file) { try { return JSON.parse(fs.readFileSync(file, "utf8")); } catch { /* plan it */ } }
  const planned = plan(root, { platform, includeTests });
  if (file) {
    try {
      fs.mkdirSync(dir, { recursive: true });
      const tmp = `${file}.${process.pid}.tmp`;
      fs.writeFileSync(tmp, JSON.stringify(planned));
      fs.renameSync(tmp, file);
    } catch { /* a plan not kept is planned again next time */ }
  }
  return planned;
}

// The planner's inputs, as the old gate's whole-commit check builds them (gate/legacy-main.mjs main; its discovery helpers now live in crate-workspaces.mjs): the
// Cargo workspaces and their units (with the gate config's fixtures left out), the npm units and pnpm roots,
// ci/gate.config.json's feature sets, the end-to-end crates, each lock, the crates' reverse dependents and
// vendored inputs, and ci/shards.json's solo list. Without them the planner would see other units and
// other feature sets than the gate it replaces (T57).
export function planContext(root, { files = trackedFiles(root), platform = process.platform } = {}) {
  const read = (f) => fs.readFileSync(path.isAbsolute(f) ? f : path.join(root, f), "utf8");
  const exists = (f) => fs.existsSync(path.isAbsolute(f) ? f : path.join(root, f));
  const tracked = (name) => files.filter((f) => f === name || f.endsWith(`/${name}`));
  let fixtures = [];
  try { const f = JSON.parse(read("ci/gate.config.json")).fixtures; if (Array.isArray(f)) fixtures = f.filter((d) => typeof d === "string"); } catch { /* none */ }
  const spawn = (cmd, args, opts = {}) => spawnSync(cmd, args, { cwd: root, encoding: "utf8", maxBuffer: 1 << 30, windowsHide: true, ...opts });
  const npmUnits = crateWorkspaces.discoverNpmUnits({ root, tracked, readFile: read, exists });
  const npmRoots = crateWorkspaces.discoverPnpmRoots({ root, tracked, exists });
  const rust = memoJson(root, `rust-${platform}`, () => crateWorkspaces.discoverRustWorkspaces({ root, spawn, cargoCommand: ["cargo"], tracked, fixtures, readFile: read }));
  let crateFeatures = {}; let packageFeatures = {}; let swiftPackages = {};
  try { const c = JSON.parse(read("ci/gate.config.json")); crateFeatures = c.rust ?? {}; packageFeatures = c.npm ?? {}; swiftPackages = c.swift && typeof c.swift === "object" ? c.swift : {}; } catch { /* none */ }
  const e2eCrateDirs = rust.units.length ? new Set(appCheck.e2eCrates(root, files).crates.map((c) => c.dir)) : null;
  const rustLocks = {};
  for (const ws of rust.workspaces) {
    try { rustLocks[ws.cargoDir] = lockGraph.parseLock(read(ws.cargoDir === "." ? "Cargo.lock" : `${ws.cargoDir}/Cargo.lock`)); } catch { /* no lock */ }
  }
  let crateDependents = null; let externalInputs = null;
  const crateUnits = rust.units.filter((u) => u.cargoDir === `crates/${u.crate}` && u.name === u.crate);
  if (crateUnits.length) {
    const io = { readFile: (f) => read(f), exists: (f) => exists(f), readdir: (d) => fs.readdirSync(path.isAbsolute(d) ? d : path.join(root, d)) };
    const known = new Set(crateUnits.map((u) => u.name));
    const graph = new Map();
    for (const [name, set] of crateWorkspaces.pathDependencies(root, io, crateWorkspaces.crateWorkspaces(root, io))) if (known.has(name)) graph.set(name, new Set([...set].filter((d) => known.has(d))));
    crateDependents = (names) => crateWorkspaces.reverseDependents([...names].filter((n) => known.has(n)), graph);
    externalInputs = crateWorkspaces.vendorOwners(crateUnits, (u) => read(path.join(u.dir, "Cargo.toml")));
  }
  let shardSolo = [];
  try { const solo = JSON.parse(read("ci/shards.json")).solo; if (Array.isArray(solo)) shardSolo = solo.filter((n) => typeof n === "string"); } catch { /* none */ }
  return { rustUnits: rust.units, npmUnits, npmRoots, crateFeatures, packageFeatures, swiftPackages, e2eCrateDirs, rustLocks, crateDependents, externalInputs, shardSolo, skipped: rust.skipped, platform };
}

export function plan(root, { files = null, platform = process.platform, includeTests = false, quietTests = "ci" } = {}) {
  const all = trackedFiles(root);
  const ctx = planContext(root, { files: all, platform });
  return planScans({
    changed: files ?? all, contentRoot: root, liveRoot: root, trustedRoot: root, platform, includeTests,
    tier: "release", quietTests, cargoCommand: ["cargo"], cargoDir: ".", localCompile: true, classBBatching: true,
    rustUnits: ctx.rustUnits, npmUnits: ctx.npmUnits, npmRoots: ctx.npmRoots, crateFeatures: ctx.crateFeatures,
    packageFeatures: ctx.packageFeatures, swiftPackages: ctx.swiftPackages, e2eCrateDirs: ctx.e2eCrateDirs,
    rustLocks: ctx.rustLocks, crateDependents: ctx.crateDependents, externalInputs: ctx.externalInputs, shardSolo: ctx.shardSolo,
    readBytes: (f) => fs.readFileSync(f),
  });
}

function toolPolicy(root, platform) {
  let policy = {};
  try {
    const { loadScanToolPolicy } = awaitedEnrolment;
    const { resolveManagedRoots } = awaitedRoots;
    policy = { ...loadScanToolPolicy({ dataRoot: resolveManagedRoots({ env: process.env, platform }).gateRoot, platform, fromPipeline: scanToolPolicyFromPipeline }).policy };
  } catch { policy = {}; }
  // RightKit's own repository enrols its CI tools in ci/rk-pipeline.json, as scripts/ci/gate.mjs reads them.
  try {
    const pipeline = JSON.parse(fs.readFileSync(path.join(root, "ci", "rk-pipeline.json"), "utf8"));
    policy = { ...scanToolPolicyFromPipeline(pipeline.tools, platform), ...policy };
  } catch { /* no pipeline file: the host's enrolment alone */ }
  return policy;
}
let awaitedEnrolment = null; let awaitedRoots = null;

const SCAN_OPTION = Object.freeze({ repository: /^[A-Za-z0-9_.-]+$/, inputs: /^[0-9a-f]{32}$/ });

export async function scanCommand(argv, { cwd = process.cwd(), out = (l) => console.log(l), err = (l) => console.error(l), hold = holdToReads, runAppCheck = appCheck.runAppCheck, run = runScans, checkerDir = CHECKER_DIR } = {}) {
  if (argv[0] === "--list") { for (const id of CLASS_A_RULES) out(id); return 0; }
  const usage = "usage: right-release scan --list | right-release scan [--repository=<name>] [--inputs=<digest>] <id> [files...]";
  // Words the step list puts before the rule. They are arguments, and not `NAME=value` words before the command,
  // because only a POSIX shell takes those and the gate runs a check through cmd.exe on Windows.
  //   --repository=<name>  the repository's name, for app-rules: the gate's copy of the commit has no remote.
  //   --inputs=<digest>    in the command so that it is in the check's key (gate/check-reads.mjs); not read here.
  const options = {};
  let rest = argv;
  for (let m; (m = /^--(repository|inputs)=(.*)$/.exec(rest[0])); rest = rest.slice(1)) {
    if (Object.hasOwn(options, m[1]) || !SCAN_OPTION[m[1]].test(m[2])) { err(usage); return 2; }
    options[m[1]] = m[2];
  }
  const [id, ...files] = rest;
  if (!id || id.startsWith("-")) { err(usage); return 2; }
  if (ruleOf(id) === "test") { err(`right-release scan: ${id} is project test execution, not preflight; regenerate the step list and run its declared test/compile stage`); return 2; }
  if (!CLASS_A_RULES.includes(ruleOf(id))) { err(`right-release scan: ${id} is not a Class A rule (right-release scan --list)`); return 2; }
  if (id === "app-rules") {
    const tier = process.env.RK_RULE_TIER ?? "release";
    const repo = path.resolve(cwd);
    // The gate's copy of the commit has no history. The rules that compare with the trunk (which commits are new,
    // which waivers they add) cannot run there; they run where the history is: scripts/preflight.mjs on every
    // RightKit push, and `right-release check` in an app's checkout.
    let rules = appCheck.RULES;
    if (spawnSync("git", ["rev-parse", "--verify", "--quiet", "origin/main^{commit}"], { cwd: repo, windowsHide: true }).status !== 0) {
      rules = appCheck.RULES.filter((rule) => !HISTORY_RULES.includes(rule.id));
      out(`scan app-rules: no trunk history in this copy; ${HISTORY_RULES.join(", ")} run where the history is (preflight, right-release check)`);
    }
    // The rules read the repository's name from RK_REPOSITORY_NAME when the copy has no remote (repositoryName).
    const named = process.env.RK_REPOSITORY_NAME;
    if (options.repository !== undefined) process.env.RK_REPOSITORY_NAME = options.repository;
    let r;
    try { r = runAppCheck({ repo, mode: "commit", commit: "HEAD", tier, rules }); }
    finally { if (named === undefined) delete process.env.RK_REPOSITORY_NAME; else process.env.RK_REPOSITORY_NAME = named; }
    for (const l of r.lines ?? []) out(l);
    for (const l of r.errLines ?? []) err(l);
    return r.exitCode === 0 ? 0 : r.exitCode === 1 ? 1 : 2;
  }
  awaitedEnrolment ??= await import("../scan-tool-enrolment.mjs");
  awaitedRoots ??= await import("../managed-roots.mjs");
  const root = path.resolve(cwd);
  let planned;
  try { planned = files.length ? plan(root, { files: files.map((f) => f.split(path.sep).join("/")) }) : memoPlan(root); }
  catch (error) { err(`scan ${id}: could not run: the planner failed: ${error.message}`); return 2; }
  const selected = planned.scans.filter((s) => s.class === "A" && (s.id === id || (ruleOf(s.id) === id && !id.includes(":"))));
  if (selected.some((s) => !preflightScan(s))) {
    err(`scan ${id}: project test execution is not preflight; regenerate the step list and run its declared test/compile stage`);
    return 2;
  }
  const rows = selected;
  if (!rows.length) { out(`scan ${id}: nothing to check`); return 0; }
  const deferred = rows.filter((s) => s.deferred);
  if (deferred.length) { for (const s of deferred) err(`scan ${s.id}: could not run: ${s.deferred}`); return 2; }
  const tracked = trackedFiles(root);
  // A rule that is held not to open the version feed (FEED_NOT_READ) is refused when it does: the gate keeps its
  // pass through a change to the feed only because the rule never reads it. A per-file rule may open the feed as
  // one of the files it is given (json-parse), and so may one that is given no files and checks them all.
  const feed = FEED_NOT_READ.includes(ruleOf(id)) ? checkerFeed(tracked, root, checkerDir) : null;
  const feedIsInput = feed !== null && Boolean(PER_FILE[ruleOf(id)]?.some((p) => feed.endsWith(p.slice(1)))) && (!files.length || files.map((f) => f.split(path.sep).join("/")).includes(feed));
  let result;
  const runRows = async () => { result = await run({ ...planned, scans: rows }, { classes: ["A"], toolPolicy: toolPolicy(root, process.platform), trackedFiles: tracked }); };
  const feedOpened = feed === null || feedIsInput ? [] : await watchOpens([path.join(root, feed), path.join(checkerDir, VERSION_FEED)], runRows);
  if (feed === null || feedIsInput) await runRows();
  if (feedOpened.length) {
    err(`FAIL ${id}: the rule opened the version feed (${feed}), and the step list says it does not (FEED_NOT_READ in gate/check-reads.mjs): the gate would keep its pass when only the feed changes. Name the feed in the rule's reads and take the rule out of FEED_NOT_READ, or stop it opening the feed.`);
    return 1;
  }
  for (const line of scanDeferrals(result)) err(line);
  const failures = scanFailures(result);
  for (const line of failures) err(`FAIL ${line}`);
  const ran = new Map(result.scans.map((r) => [r.id, r.status]));
  const notRun = rows.filter((s) => ran.get(s.id) !== "pass" && ran.get(s.id) !== "fail");
  if (failures.length || rows.some((s) => ran.get(s.id) === "fail")) return 1;
  if (notRun.length) { for (const s of notRun) err(`scan ${s.id}: could not run (${ran.get(s.id) ?? "no result"})`); return 2; }
  const held = await hold(root, rows, { err });
  if (held !== 0) return held;
  out(`scan ${id}: ${rows.length} row(s) pass`);
  return 0;
}

// An app frontend's type check (app-sync.mjs writes it): `right-release typecheck --read=<path>...` in the frontend's
// folder. The gate keeps the pass until a path the check names changes, so the check is held to them where it runs:
// its tsconfig chain and every repository file tsc opens must be under one of them. 0 pass, 1 fail, 2 could not run.
export const TYPECHECK_PATH = /^[A-Za-z0-9_][A-Za-z0-9_./-]*$/;
export async function typecheckCommand(argv, { cwd = process.cwd(), out = (l) => console.log(l), err = (l) => console.error(l), spawn = defaultSpawnAsync, opens = tscOpens } = {}) {
  const reads = argv.map((a) => /^--read=(.+)$/.exec(a)?.[1]);
  if (!reads.length || reads.some((r) => !r || !TYPECHECK_PATH.test(r) || r.split("/").includes(".."))) {
    err("usage: right-release typecheck --read=<repository path>... (in the frontend's folder)");
    return 2;
  }
  let root;
  try { root = fs.realpathSync(execFileSync("git", ["rev-parse", "--show-toplevel"], { cwd, encoding: "utf8", windowsHide: true }).trim()); }
  catch { err("right-release typecheck: could not run: the folder is not in a git checkout"); return 2; }
  const here = path.relative(root, fs.realpathSync(cwd)).split(path.sep).join("/");
  // A frontend at the repository's root is the repository: its folder cannot be one of the paths it names, so what it names is
  // what its tsconfig lists (app-sync.mjs frontendTypecheck), and the check below holds tsc to exactly that.
  const dir = here || ".";
  const inside = (f) => reads.some((r) => f === r || f.startsWith(`${r}/`));
  if (here.startsWith("..") || (here && !reads.includes(here)) || (!here && reads.includes("."))) { err(`FAIL typecheck ${dir}: the frontend's folder is not one of the paths it names`); return 1; }
  const reach = tsconfigReach(root, dir);
  const beyond = reach.ok ? [...reach.configs, ...reach.paths].filter((f) => !inside(f) && !f.split("/").includes("node_modules")) : [];
  if (!reach.ok || beyond.length) {
    err(`FAIL typecheck ${dir}: its tsconfig reaches ${reach.ok ? beyond.join(", ") : reach.why}, outside what it names; run right-release sync`);
    return 1;
  }
  const row = { id: `tsc:${dir}`, tool: "pnpm", args: ["exec", "tsc", "--noEmit", "-p", "tsconfig.json"], env: { pnpm_config_verify_deps_before_run: "false" }, cwd: dir };
  const r = await spawn(row.tool, row.args, { cwd: path.join(root, dir), env: { ...process.env, ...row.env } });
  if (r?.stdout) out(String(r.stdout).trimEnd());
  if (r?.stderr) err(String(r.stderr).trimEnd());
  if (!r || r.error) { err(`typecheck ${dir}: could not run: ${r?.error?.message ?? "no result"}`); return 2; }
  if (r.status !== 0) { err(`FAIL typecheck ${dir}: tsc exited ${r.status}`); return 1; }
  const opened = await opens(root, row);
  if (opened.error) { err(`typecheck ${dir}: could not run: the files the type check opens could not be listed: ${opened.error}`); return 2; }
  const outside = outsideReads(opened.files, reads, root);
  if (outside.length) {
    err(`FAIL typecheck ${dir}: tsc opens ${outside.length} file(s) outside what the check names: ${outside.slice(0, 10).join(", ")}${outside.length > 10 ? ", ..." : ""}`);
    err(`FAIL typecheck ${dir}: it names ${reads.join(", ")}. Declare the package these files belong to in ${dir}/package.json and run right-release sync; until then the gate would keep this pass when they change.`);
    return 1;
  }
  out(`typecheck ${dir}: pass, within ${reads.join(", ")}`);
  return 0;
}

// The files a type check opens, as the compiler lists them for the same project and without checking a type.
export async function tscOpens(root, s, { spawn = defaultSpawnAsync, env = process.env, tmpdir = os.tmpdir() } = {}) {
  const tmp = fs.mkdtempSync(path.join(tmpdir, "rk-tsc-files-"));
  let project = null;
  try {
    let args = [...s.args];
    if (args.includes(TSC_PROJECT)) {
      project = writeTscProject({ contentRoot: root, packageDir: path.join(root, s.cwd ?? ""), workspace: s.tscWorkspace ?? [], tmpdir });
      args = args.map((a) => (a === TSC_PROJECT ? project.file : a));
    }
    const file = path.join(tmp, "files.txt");
    const r = await spawn(s.tool, [...args, "--listFilesOnly"], { cwd: path.join(root, s.cwd ?? ""), env: { ...env, ...s.env }, stdoutFile: file });
    if (!r || r.error || r.status !== 0) return { error: r?.error?.message ?? (String(r?.stderr ?? "").trim().split("\n").pop() || `exit ${r?.status}`) };
    return { files: fs.readFileSync(file, "utf8").split(/\r?\n/).filter(Boolean) };
  } catch (e) { return { error: e.message }; }
  finally { fs.rmSync(tmp, { recursive: true, force: true }); if (project) fs.rmSync(project.dir, { recursive: true, force: true }); }
}

// A check that says it reads less than the repository is held to it each time it runs: the gate keeps its pass
// until what it names changes, so a file it opens and does not name would change without the check running again.
// 0 when every row keeps to its reads, 1 with the files when one does not, 2 when the files could not be listed.
export async function holdToReads(root, rows, { err = (l) => console.error(l), opens = tscOpens, tracked = null } = {}) {
  const typed = rows.filter((s) => ruleOf(s.id) === "tsc");
  if (!typed.length) return 0;
  const files = tracked ?? trackedFiles(root);
  const lockRoots = lockRootsOf(files);
  for (const s of typed) {
    const reads = tscReads(s, { root, tracked: files, lockRoots });
    if (reads.includes(".")) continue;
    const opened = await opens(root, s);
    if (opened.error) { err(`scan ${s.id}: could not run: the files the type check opens could not be listed: ${opened.error}`); return 2; }
    const outside = outsideReads(opened.files, reads, root);
    if (outside.length) {
      err(`FAIL ${s.id}: the type check opens ${outside.length} file(s) outside what it says it reads: ${outside.slice(0, 10).join(", ")}${outside.length > 10 ? ", ..." : ""}`);
      err(`FAIL ${s.id}: it reads ${reads.join(", ")}. Declare the workspace package these files belong to in ${s.cwd}/package.json; until then the gate would keep this pass when they change.`);
      return 1;
    }
  }
  return 0;
}

// What every crate of the root Cargo workspace builds from besides its own folder and its path dependencies.
export const ROOT_CARGO_INPUTS = Object.freeze(["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo"]);

// The one crate a cargo row names with -p, or null for a row that names none or several.
// Cargo's target selectors: a test row that names any of them already says what it runs.
const TARGET_SELECTORS = new Set(["--lib", "--bin", "--bins", "--test", "--tests", "--example", "--examples", "--bench", "--benches", "--all-targets", "--doc"]);

// Whether a `cargo test` row's package has a library, and whether that library has doctests to run. The package
// is the row's single `-p` crate under crates/, or else the manifest in the row's folder.
export function libraryOf(root, r, crateDirs = new Map()) {
  const name = crateOfRow(r.args.join(" "));
  const dir = name && crateDirs.has(name) ? crateDirs.get(name) : (r.cwd || ".");
  let manifest;
  try { manifest = loadTomlParse()(fs.readFileSync(path.join(root, dir, "Cargo.toml"), "utf8")); } catch { return { has: false, doctests: false }; }
  const libPath = manifest.lib?.path ?? "src/lib.rs";
  const has = manifest.lib !== undefined || fs.existsSync(path.join(root, dir, libPath));
  return { has, doctests: has && manifest.lib?.doctest !== false };
}

export function crateOfRow(cmd) {
  const names = [...new Set([...String(cmd).matchAll(/(?:^|\s)-p\s+([A-Za-z0-9_-]+)/g)].map((m) => m[1]))];
  return names.length === 1 ? names[0] : null;
}

// Split the root Cargo workspace's rows by crate. Each crate's workspace reads its folder, every path dependency it
// reaches (transitively, through [workspace.dependencies] too), the root's [patch] paths and ROOT_CARGO_INPUTS. Rows
// that name no crate (the pnpm test rows run from the root) stay in one workspace, `npm`; the gate needs a Class B
// step in every workspace (qualification-gate config.go), so they run there as its `b`. A row whose crate has no folder
// under crates/ is refused, so no row is dropped.
export function splitRootByCrate(root, w, { exists = (f) => fs.existsSync(path.join(root, f)), dirsOf = null } = {}) {
  const byName = new Map(crateWorkspaces.crateWorkspaces(root).map((c) => [c.name, c.dir]));
  let patches = [];
  try {
    const manifest = loadTomlParse()(fs.readFileSync(path.join(root, "Cargo.toml"), "utf8"));
    patches = Object.values(manifest.patch ?? {}).flatMap((t) => Object.values(t ?? {})).map((spec) => spec?.path).filter((p) => typeof p === "string").map((p) => path.posix.normalize(p.split(path.sep).join("/")));
  } catch { patches = []; }
  const base = [...ROOT_CARGO_INPUTS.filter((f) => exists(f)), ...patches];
  const closure = dirsOf ?? ((dir) => pathDependencyDirs(path.join(root, dir)).map((d) => path.relative(root, d).split(path.sep).join("/")).filter((d) => d && !d.startsWith("..")));
  const crates = new Map();
  const rest = [];
  for (const kind of ["b", "tests"]) {
    for (const cmd of w[kind] ?? []) {
      const name = crateOfRow(cmd);
      if (!name) { rest.push(cmd); continue; }
      if (!byName.has(name)) throw new Error(`right-release steps: root row names crate ${name}, which has no folder under crates/: ${cmd}`);
      if (!crates.has(name)) crates.set(name, { b: [], tests: [] });
      crates.get(name)[kind].push(cmd);
    }
  }
  const out = [];
  for (const [name, rows] of [...crates].sort(([a], [b]) => a.localeCompare(b))) {
    const dir = byName.get(name);
    const reads = [...new Set([dir, ...closure(dir), ...base])].sort();
    out.push({ id: `crate-${name}`, kind: "cargo", dir: ".", reads, b: rows.b, build: [], tests: rows.tests });
  }
  // These commands have no proven Node-only capability. Preserve the managed
  // native boundary instead of guessing from an npm/pnpm executable name.
  if (rest.length) out.push({ id: "npm", kind: "cargo", dir: ".", reads: ["."], b: rest, build: [], tests: [] });
  return out;
}

// The planner's cargo rows (cross-targets.mjs oneOutput) say `--profile release` and name the host's `--target`. The
// pinned gate admits neither as it is written:
//  - gate-standard S4 asks for the one spelling `--release` ("must be --release --locked"): the same profile, and only
//    the words before `--` change;
//  - the gate's compiler admission (qualification-gate/src/standin.go offPolicy) reads rustdoc's output folder, which
//    is `target/<triple>/doc` when `cargo doc` names a target, as a profile called `<triple>` and refuses it. A doc row
//    builds for the host with no `--target`: documentation lands in `target/doc`, which it admits.
export function gateArgs(tool, args) {
  if (tool !== "cargo") return args;
  const end = args.indexOf("--") < 0 ? args.length : args.indexOf("--");
  const doc = args[0] === "doc";
  const out = [];
  for (let i = 0; i < args.length; i += 1) {
    if (i < end && args[i] === "--profile" && args[i + 1] === "release") { out.push("--release"); i += 1; }
    else if (i < end && doc && args[i] === "--target") i += 1;
    else if (i < end && doc && args[i].startsWith("--target=")) continue;
    else out.push(args[i]);
  }
  return out;
}

// The gate finds the programs a step needs by splitting it at white space and skipping leading NAME=value words
// (qualification-gate/src/preflight.go programsOf), so a quoted value with a space in it (`RUSTDOCFLAGS='-D warnings'`)
// reads as a program called `warnings` and the run is refused before anything compiles. A step with such a leading word
// starts with `env`, which the gate leaves unnamed and the shell runs the same.
const SPACED_ENV = /^(?:[A-Za-z_][A-Za-z0-9_]*=(?:[^\s']|'[^']*')*\s+)*[A-Za-z_][A-Za-z0-9_]*='[^']* [^']*'/;
export const gateStep = (cmd) => (SPACED_ENV.test(cmd) ? `env ${cmd}` : cmd);
export function forGate(list) {
  const step = (x) => (typeof x === "string" ? gateStep(x) : { ...x, cmd: gateStep(x.cmd) });
  const own = (w) => { const next = { ...w }; for (const key of ["b", "build", "tests", "package", "setup"]) if (Array.isArray(w[key])) next[key] = w[key].map(step); return next; };
  return { ...list, setup: list.setup.map(step), checks: list.checks.map(step), workspaces: list.workspaces.map(own) };
}

const HOSTS = { linux: "linux", darwin: "darwin", win32: "win32", windows: "win32", macos: "darwin" };

// A step starts with its environment as `NAME=value` words, in POSIX form (value single-quoted when it needs it). The
// gate runs a Windows step through cmd.exe (qualification-gate/src/proc_windows.go, shellCommand), which does not take
// that form: it would look for a program called `RUSTDOCFLAGS=-D`. For a Windows list each leading word becomes
// `set "NAME=value"&& `, which cmd.exe does take (the quotes keep `&`, `|`, `<`, `>` and `^` in the value). Only the
// leading words change; a value cmd.exe would expand (`%`) or end early (`"`) cannot be set this way and fails here.
const ENV_WORD = /^([A-Za-z_][A-Za-z0-9_]*)=((?:[^\s'"]|'(?:[^']|'"'"')*')*)(?:\s+|$)/;
export function windowsEnvWords(cmd) {
  let rest = String(cmd);
  const sets = [];
  for (let m = ENV_WORD.exec(rest); m; m = ENV_WORD.exec(rest)) {
    const value = m[2].replace(/'((?:[^']|'"'"')*)'/g, (_, inner) => inner.replace(/'"'"'/g, "'"));
    if (/["%]/.test(value)) throw new Error(`right-release steps: ${m[1]} cannot be set for a Windows step (its value holds a quote or a percent sign): ${cmd}`);
    sets.push(`set "${m[1]}=${value}"&& `);
    rest = rest.slice(m[0].length);
  }
  return sets.join("") + rest;
}

// The step list for one host, in the shape of RustRight's qualification gate (qualification-gate/src/config.go):
// `checks` (Class A, one per rule or per row) and `workspaces` with `b`, `build`, `package` and `tests`.
export function generateSteps(root, { host, runner = "right-release", fingerprints = [], checkerDir = CHECKER_DIR } = {}) {
  const platform = HOSTS[host];
  if (!platform) throw new Error(`right-release steps: --host must be linux, darwin or win32 (got ${JSON.stringify(host)})`);
  // A standalone step list has no implicit CI shard to inherit omitted tests.
  const planned = plan(root, { platform, includeTests: true, quietTests: "local" });
  if (planned.qualifyOwed?.length) throw new Error(`right-release steps: required qualification work has no declared stage in this standalone step list: ${planned.qualifyOwed.map((row) => row.id).join(", ")}; use the application's explicit qualification workspace rather than replacing it with an incomplete generated list`);
  for (const s of planned.scans) {
    if (s.deferred && !s.advise) throw new Error(`right-release steps: required row ${s.id} cannot be generated: ${s.deferred}; resolve the prerequisite before replacing the step list`);
  }
  const rendered = renderPlannedSteps(root, planned, { host, runner, fingerprints, checkerDir });
  return platform === "win32" ? rendered : { ...rendered, list: forGate(rendered.list) };
}

// Formatting only: callers accepting a whole application use generateSteps,
// which verifies that mandatory work was not omitted before rendering. This
// separate function also lets source tests inspect the Cargo command mapping
// without claiming that an incomplete standalone plan qualifies the app.
export function renderPlannedSteps(root, planned, { host, runner = "right-release", fingerprints = [], checkerDir = CHECKER_DIR } = {}) {
  const platform = HOSTS[host];
  if (!platform) throw new Error(`right-release steps: invalid host ${JSON.stringify(host)}`);
  const notes = [];
  const checks = [];
  const byRule = new Map();
  for (const s of planned.scans.filter(preflightScan)) {
    const rule = ruleOf(s.id);
    if (!CLASS_A_RULES.includes(rule)) throw new Error(`right-release steps: the planner emitted Class A row ${s.id}, whose rule is not in CLASS_A_RULES`);
    if (s.deferred) { notes.push(`${s.id}: advisory only: ${s.deferred}`); continue; }
    if (!byRule.has(rule)) byRule.set(rule, []);
    byRule.get(rule).push(s);
  }
  const posix = (p) => String(p).split(path.sep).join("/");
  const repoName = repositoryName(root);
  const tracked = trackedFiles(root);
  const lockRoots = lockRootsOf(tracked);
  // One reading of each Cargo workspace's manifests for all of its rows.
  const cargoWorkspaces = new Map();
  const tomlParse = loadTomlParse();
  const cargoWorkspaceOf = (dir) => {
    if (!cargoWorkspaces.has(dir)) cargoWorkspaces.set(dir, cargoWorkspace(dir, tracked, { read: (f) => fs.readFileSync(path.join(root, f), "utf8"), parse: tomlParse, isLink }));
    return cargoWorkspaces.get(dir);
  };
  const links = trackedLinks(root);
  const isLink = (f) => { if (links.has(f)) return true; try { return fs.lstatSync(path.join(root, f)).isSymbolicLink(); } catch { return true; } };
  // The version feed, where it is a file of this commit: the checks that read it name it, and the checker's word
  // leaves it out, so recording a published version does not run every check again (gate/check-reads.mjs).
  const feed = checkerFeed(tracked, root, checkerDir);
  checks.push({ id: "app-rules", kind: "node", cmd: `${runner} scan ${repoName && SCAN_OPTION.repository.test(repoName) ? `--repository=${repoName} ` : ""}app-rules`, dir: ".", reads: ["."] });
  for (const [rule, rows] of [...byRule].sort(([a], [b]) => a.localeCompare(b))) {
    if (PER_FILE[rule]) {
      // The files the rule checks and the files that decide how (gate/check-reads.mjs), not the repository.
      checks.push({ id: rule, kind: checkKind(rule), cmd: `${runner} scan ${perFileKeyWord(rule, PER_FILE[rule], tracked, { root, checkerDir })}${rule}`, dir: ".", reads: perFileReads(rule, PER_FILE[rule], tracked, { root, checkerDir }), files: PER_FILE[rule] });
      continue;
    }
    const perRow = rows.length > 1 && rows.every((r) => r.id.includes(":"));
    // A type check reads its package, the workspace packages it declares and its install (gate/check-reads.mjs);
    // `scan` holds it to that on every run. Every other rule without a list of its files reads the repository.
    const readsOf = (r) => (rule === "tsc" ? tscReads(r, { root, tracked, lockRoots })
      : rule === "cargo-package-list" ? cargoPackageReads(r, { tracked, workspace: cargoWorkspaceOf, isLink })
      : READS_ARE_FILES.has(rule) && Array.isArray(r.files) && r.files.length ? [...new Set(r.files.map(posix))].sort() : ["."]);
    // A cargo-package-list row also depends on the names of the files in every crate of its workspace: one word.
    const wordOf = (r, reads) => (rule === "cargo-package-list" ? cargoLayoutWord(r, reads, cargoWorkspaceOf) : "");
    const check = (id, r) => { const reads = r ? readsOf(r) : ["."]; return { id, kind: checkKind(rule), cmd: `${runner} scan ${r ? wordOf(r, reads) : ""}${id}`, dir: ".", reads }; };
    if (perRow) for (const r of rows) checks.push(check(r.id, r));
    else checks.push(check(rule, rows.length === 1 ? rows[0] : null));
  }
  // A check that reads less than the repository names the feed too, unless its rule is shown not to open it.
  for (const c of checks) c.reads = feedReads(c.id.split(":")[0], c.reads, feed);
  // Class B and tests: one Cargo workspace per folder the rows run in. A test row is built in `b` with
  // --no-run and run in `tests` with the same words, so the test step compiles nothing.
  const workspaces = new Map();
  const ws = (dir, kind = "cargo") => {
    const place = posix(dir || ".");
    const key = `${place}:${kind}`;
    const id = place === "." ? (kind === "node" ? "node" : "root") : place.replace(/[^A-Za-z0-9._-]+/g, "-") + (kind === "node" ? "-node" : "");
    if (!workspaces.has(key)) workspaces.set(key, { id, kind, dir: place, reads: [place], b: [], build: [], tests: [] });
    return workspaces.get(key);
  };
  const words = (r) => {
    const env = Object.entries(r.env ?? {}).map(([k, v]) => `${k}=${/^[A-Za-z0-9@%+=:,./_-]*$/.test(v) ? v : `'${String(v).replace(/'/g, `'"'"'`)}'`}`);
    const quote = (a) => (/^[A-Za-z0-9@%+=:,./_-]+$/.test(a) ? a : `'${String(a).replace(/'/g, `'"'"'`)}'`);
    return [...env, r.tool, ...gateArgs(r.tool, r.args).map(quote)].join(" ");
  };
  const crateDirs = new Map(crateWorkspaces.crateWorkspaces(root).map((c) => [c.name, c.dir]));
  const declaredNoncompilingTests = planned.scans.filter((x) => x.class === "A" && x.kind === "test");
  for (const r of declaredNoncompilingTests) {
    // The planner's Class A declaration is an explicit no-compilation claim,
    // enforced by the Node workspace's runtime authority. It is not permission
    // for an opaque script to run while preflight is being accepted.
    ws(r.cwd, "node").tests.push(words(r));
    notes.push(`${r.id}: preserved as a noncompiling test after preflight; its declaration grants no native compiler authority`);
  }
  for (const r of planned.scans.filter((x) => x.class === "B")) {
    const w = ws(r.cwd, "cargo");
    if (r.tool === "cargo" && r.args[0] === "test" && r.args.includes("--no-run")) {
      w.b.push(words(r)); // a test row that only builds (an end-to-end crate's binaries) is a build step
    } else if (r.tool === "cargo" && r.args[0] === "test") {
      const dd = r.args.indexOf("--");
      const head = dd >= 0 ? r.args.slice(0, dd) : r.args;
      const tail = dd >= 0 ? r.args.slice(dd) : [];
      w.b.push(words({ ...r, args: [...head.filter((a) => a !== "--no-fail-fast"), "--no-run"] }));
      // `--no-run` builds no doctests, and rustdoc compiles them when they run: the test row names the targets
      // `--no-run` built, and the doctests are their own `b` row, so a failing doctest still fails the job
      // (orthic#36 proposal 85). A row that already names its targets is left as it is.
      const lib = libraryOf(root, r, crateDirs);
      if (head.some((a) => TARGET_SELECTORS.has(a))) {
        w.tests.push(words({ ...r, args: [...head, ...tail] }));
      } else {
        w.tests.push(words({ ...r, args: [...head, ...(lib.has ? ["--lib"] : []), "--bins", "--tests", ...tail] }));
        if (lib.doctests) w.b.push(words({ ...r, args: [...head, "--doc", ...tail] }));
      }
    } else if (r.kind === "test") {
      // Opaque package scripts may compile in-process or via a wrapper. They
      // remain declared compile-capable work; `pnpm` alone proves no language.
      w.b.push(words(r));
    } else {
      w.b.push(words(r));
    }
  }
  // The root Cargo workspace becomes one gate workspace per crate, so `gate run --workspace crate-<name>` builds
  // and tests one crate and a change reruns only the crates that read it (orthic#36 proposal 77).
  if (workspaces.has(".:cargo")) {
    const split = splitRootByCrate(root, workspaces.get(".:cargo"));
    workspaces.delete(".:cargo");
    for (const w of split) workspaces.set(`crate:${w.id}`, w);
  }
  // The rules and the tests need the repository's Node dependencies, which a commit does not carry: one setup
  // step installs them from the frozen lockfile, keyed on the lockfile and every manifest it covers.
  const setup = [];
  const rootOf = (f) => lockRoots.filter((r) => r === "." || f.startsWith(`${r}/`)).sort((a, b) => b.length - a.length)[0];
  for (const lockRoot of lockRoots) {
    const prefix = lockRoot === "." ? "" : `${lockRoot}/`;
    const own = ["pnpm-lock.yaml", "pnpm-workspace.yaml", ".npmrc", "package.json"].map((n) => `${prefix}${n}`);
    const reads = tracked.filter((f) => own.includes(f) || (f.endsWith("/package.json") && f.startsWith(prefix) && rootOf(f) === lockRoot));
    const dir = lockRoot === "." ? "" : ` --dir ${lockRoot}`;
    setup.push({ cmd: `pnpm${dir} install --frozen-lockfile --ignore-scripts --ignore-pnpmfile`, reads });
  }
  // A workspace's steps run in its own folder, so its setup installs the lock roots inside that folder, named
  // relative to it; the checks' setup (run at the repository root) installs every lock root.
  for (const w of workspaces.values()) {
    const inside = lockRoots.filter((r) => w.dir === "." || r === w.dir || r.startsWith(`${w.dir}/`));
    const own = inside.map((r) => {
      const rel = w.dir === "." ? r : path.posix.relative(w.dir, r) || ".";
      const step = setup[lockRoots.indexOf(r)];
      return { cmd: `pnpm${rel === "." ? "" : ` --dir ${rel}`} install --frozen-lockfile --ignore-scripts --ignore-pnpmfile`, reads: step.reads };
    });
    // A Tauri app's crate embeds its built front end (tauri.conf.json build.frontendDist); the old gate builds it
    // before the compile (the app's beforeBuildCommand). Here it is a setup step of the workspace, after the install.
    for (const conf of tracked.filter((f) => f.endsWith("/tauri.conf.json") && (w.dir === "." ? !lockRoots.some((r) => r !== "." && f.startsWith(`${r}/`)) : f.startsWith(`${w.dir}/`)))) {
      let build = null;
      try { build = JSON.parse(fs.readFileSync(path.join(root, conf), "utf8")).build ?? null; } catch { build = null; }
      if (!build?.beforeBuildCommand || !build.frontendDist || tracked.some((f) => f.startsWith(`${path.posix.normalize(path.posix.join(path.posix.dirname(conf), build.frontendDist))}/`))) continue;
      const appRoot = path.posix.dirname(path.posix.dirname(conf)); // the folder above src-tauri, where beforeBuildCommand runs
      const rel = w.dir === "." ? appRoot : path.posix.relative(w.dir, appRoot) || ".";
      own.push({ cmd: rel === "." ? build.beforeBuildCommand : `cd ${rel} && ${build.beforeBuildCommand}`, reads: [appRoot] });
    }
    if (own.length) w.setup = own;
  }
  const list = {
    env: ["RUSTDOCFLAGS"],
    setup,
    // In every check's key: the tools on the machine, and the checker's own code. A check that reads less than the
    // repository would otherwise keep its pass when the code that judges it changes (bogusyogi/orthic#36).
    fingerprints: [...new Set([...TOOL_FINGERPRINTS, checkerFingerprint(checkerDir, { without: feed === null ? [] : [VERSION_FEED] }), ...fingerprints])],
    checks,
    workspaces: [...workspaces.values()].filter((w) => w.b.length || w.build.length || w.tests.length || w.package?.length).map((w) => ({ ...w, build: w.build, tests: w.tests })),
  };
  if (platform === "win32") {
    const step = (x) => (typeof x === "string" ? windowsEnvWords(x) : { ...x, cmd: windowsEnvWords(x.cmd) });
    list.setup = list.setup.map(step);
    list.checks = list.checks.map(step);
    for (const w of list.workspaces) {
      for (const key of ["b", "build", "tests", "package"]) if (Array.isArray(w[key])) w[key] = w[key].map(step);
      if (w.setup) w.setup = w.setup.map(step);
    }
  }
  return { list, notes, rows: planned.scans.length };
}

// Written synchronously: the CLI exits right after, and an asynchronous write to a pipe is cut at 64 KiB.
export async function stepsCommand(argv, { cwd = process.cwd(), out = (l) => fs.writeSync(1, l), err = (l) => console.error(l) } = {}) {
  const value = (flag) => { const i = argv.indexOf(flag); return i >= 0 ? argv[i + 1] : undefined; };
  const host = value("--host");
  const root = path.resolve(cwd, value("--root") ?? ".");
  const runner = value("--runner") ?? "right-release";
  const fingerprints = argv.flatMap((a, i) => (a === "--fingerprint" ? [argv[i + 1]] : []));
  try {
    if (argv.includes("--verify") || argv.includes("--qualification-plan")) {
      const { qualificationCommand } = await import("./qualification-plan.mjs");
      out(JSON.stringify(qualificationCommand(argv, cwd), null, 2) + "\n");
      return 0;
    }
    const { list, notes } = generateSteps(root, { host, runner, fingerprints });
    for (const n of notes) err(`right-release steps: note: ${n}`);
    out(`${JSON.stringify(list, null, 2)}\n`);
    return 0;
  } catch (error) { err(error.message); return 2; }
}
