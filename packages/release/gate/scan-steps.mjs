// R2.2 cut step 1 (docs/audits/2026-12-06-release-gate-R2.2/05-ORDER-OF-WORK.md, 03-RIGHTKIT-EXTRACTION.md
// section 3.2): `right-release scan` runs one rule of today's planner on the folder it is started in, and
// `right-release steps` prints the step list the RustRight gate runs for one host. Both read the same planner
// (deterministic-scans.mjs planScans), so a rule cannot exist without being in the step list and no rule is
// added or changed here.
//
//   right-release scan --list                  the Class A rule ids, one per line
//   right-release scan <id> [files...]         exit 0 pass, 1 findings, 2 could not run
//   right-release steps --host <h> [--root <dir>] [--runner "<command>"] [--fingerprint <text>]...
//
// A scan id is a rule id (`node-check`) or one row of it (`changelog-version:rightkit-adapt`). With files,
// only those files are planned (the gate's per-file checks pass the files that changed); with none, every
// tracked file is.

import fs from "node:fs";
import os from "node:os";
import crypto from "node:crypto";
import path from "node:path";
import { execFileSync, spawnSync } from "node:child_process";
import { planScans, runScans, scanFailures, scanDeferrals, scanToolPolicyFromPipeline } from "../deterministic-scans.mjs";
import * as legacyMain from "./legacy-main.mjs";
import * as appCheck from "../app-check.mjs";
import * as lockGraph from "../lock-graph.mjs";
import * as crateWorkspaces from "../crate-workspaces.mjs";
import { repositoryName } from "../consumer-input-contracts.mjs";
import { crateRunsOn } from "../cross-targets.mjs";

// The Class A rules today's planner can emit. `scan --list` prints these, and the generator refuses a planned
// Class A row whose rule is not here (gate/scan-steps.test.mjs holds the two in step).
// `app-rules` is the app check of `right-release check` (app-check.mjs RULES at the release tier), which the old
// gate runs with its Class A; it is one check of its own here.
export const CLASS_A_RULES = Object.freeze([
  "actionlint", "app-rules", "advisory-exceptions", "biome", "cargo-audit", "cargo-deny", "cargo-metadata", "cargo-package-list",
  "changelog-version", "dependency-freshness", "eslint", "feature-coverage", "generated-docs", "ghsa-audit",
  "gradle-lock", "json-parse", "license", "node-check", "ownership-catalog", "oxlint", "path-policy", "pnpm-audit",
  "pnpm-lockfile", "python-lock", "qa-runner-version", "rightkit-version-feed", "rustfmt", "secret-scan",
  "shellcheck", "signing-notary-readiness", "signing-receipt-in-snapshot", "suite-api", "swift-lock", "test", "toml-parse",
  "tsc", "yaml-parse",
]);

// Rules the gate runs per file: the gate hands the command the files that changed, and keeps a pass per file.
const PER_FILE = Object.freeze({
  "rustfmt": ["*.rs"],
  "node-check": ["*.mjs", "*.js", "*.cjs"],
  "json-parse": ["*.json"],
  "toml-parse": ["*.toml"],
  "yaml-parse": ["*.yml", "*.yaml"],
});

// Rules whose planned row lists every file it reads (`files`), so the row's reads can be that list.
const READS_ARE_FILES = new Set(["changelog-version", "ownership-catalog", "rightkit-version-feed", "signing-receipt-in-snapshot", "swift-lock"]);

// App rules that read the history between the trunk and the commit.
export const HISTORY_RULES = Object.freeze(["commit-citations", "lint-waiver-added"]);

const ruleOf = (id) => String(id).split(":")[0];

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

// The planner's inputs, as the old gate's whole-commit check builds them (gate/legacy-main.mjs main): the
// Cargo workspaces and their units (with the gate config's fixtures left out), the npm units and pnpm roots,
// ci/gate.config.json's feature sets, the end-to-end crates, each lock, the crates' reverse dependents and
// vendored inputs, and ci/shards.json's solo list. Without them the planner would see other units and
// other feature sets than the gate it replaces (T57).
export function planContext(root, { files = trackedFiles(root), platform = process.platform } = {}) {
  const legacy = legacyMain;
  const read = (f) => fs.readFileSync(path.isAbsolute(f) ? f : path.join(root, f), "utf8");
  const exists = (f) => fs.existsSync(path.isAbsolute(f) ? f : path.join(root, f));
  const tracked = (name) => files.filter((f) => f === name || f.endsWith(`/${name}`));
  let fixtures = [];
  try { const f = JSON.parse(read("ci/gate.config.json")).fixtures; if (Array.isArray(f)) fixtures = f.filter((d) => typeof d === "string"); } catch { /* none */ }
  const spawn = (cmd, args, opts = {}) => spawnSync(cmd, args, { cwd: root, encoding: "utf8", maxBuffer: 1 << 30, windowsHide: true, ...opts });
  const npmUnits = legacy.discoverNpmUnits({ root, tracked, readFile: read, exists });
  const npmRoots = legacy.discoverPnpmRoots({ root, tracked, exists });
  const rust = memoJson(root, `rust-${platform}`, () => legacy.discoverRustWorkspaces({ root, spawn, cargoCommand: ["cargo"], tracked, fixtures, readFile: read }));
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
    externalInputs = legacy.vendorOwners(crateUnits, (u) => read(path.join(u.dir, "Cargo.toml")));
  }
  let shardSolo = [];
  try { const solo = JSON.parse(read("ci/shards.json")).solo; if (Array.isArray(solo)) shardSolo = solo.filter((n) => typeof n === "string"); } catch { /* none */ }
  return { rustUnits: rust.units, npmUnits, npmRoots, crateFeatures, packageFeatures, swiftPackages, e2eCrateDirs, rustLocks, crateDependents, externalInputs, shardSolo, skipped: rust.skipped, platform };
}

export function plan(root, { files = null, platform = process.platform, includeTests = false, context = null } = {}) {
  const all = trackedFiles(root);
  const ctx = context ?? planContext(root, { files: all, platform });
  return planScans({
    changed: files ?? all, contentRoot: root, liveRoot: root, trustedRoot: root, platform, includeTests,
    tier: "release", quietTests: "ci", cargoCommand: ["cargo"], cargoDir: ".", localCompile: true, classBBatching: true,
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

export async function scanCommand(argv, { cwd = process.cwd(), out = (l) => console.log(l), err = (l) => console.error(l) } = {}) {
  if (argv[0] === "--list") { for (const id of CLASS_A_RULES) out(id); return 0; }
  const [id, ...files] = argv;
  if (!id || id.startsWith("-")) { err("usage: right-release scan --list | right-release scan <id> [files...]"); return 2; }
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
    const r = appCheck.runAppCheck({ repo, mode: "commit", commit: "HEAD", tier, rules });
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
  const rows = planned.scans.filter((s) => s.class === "A" && (s.id === id || (ruleOf(s.id) === id && !id.includes(":"))));
  if (!rows.length) { out(`scan ${id}: nothing to check`); return 0; }
  const deferred = rows.filter((s) => s.deferred);
  if (deferred.length) { for (const s of deferred) err(`scan ${s.id}: could not run: ${s.deferred}`); return 2; }
  const result = await runScans({ ...planned, scans: rows }, { classes: ["A"], toolPolicy: toolPolicy(root, process.platform), trackedFiles: trackedFiles(root) });
  for (const line of scanDeferrals(result)) err(line);
  const failures = scanFailures(result);
  for (const line of failures) err(`FAIL ${line}`);
  const ran = new Map(result.scans.map((r) => [r.id, r.status]));
  const notRun = rows.filter((s) => ran.get(s.id) !== "pass" && ran.get(s.id) !== "fail");
  if (failures.length || rows.some((s) => ran.get(s.id) === "fail")) return 1;
  if (notRun.length) { for (const s of notRun) err(`scan ${s.id}: could not run (${ran.get(s.id) ?? "no result"})`); return 2; }
  out(`scan ${id}: ${rows.length} row(s) pass`);
  return 0;
}

const HOSTS = { linux: "linux", darwin: "darwin", win32: "win32", windows: "win32", macos: "darwin" };

// The step list for one host, in the shape of RustRight's qualification gate (qualification-gate/src/config.go):
// `checks` (Class A, one per rule or per row) and `workspaces` with `b`, `build`, `package` and `tests`.
export function generateSteps(root, { host, runner = "right-release", fingerprints = [], includeApps = false, skipCrates = [] } = {}) {
  const platform = HOSTS[host];
  if (!platform) throw new Error(`right-release steps: --host must be linux, darwin or win32 (got ${JSON.stringify(host)})`);
  const tracked = trackedFiles(root);
  const context = planContext(root, { files: tracked, platform });
  const planned = plan(root, { platform, includeTests: true, context });
  const notes = [];
  const checks = [];
  const byRule = new Map();
  for (const s of planned.scans.filter((x) => x.class === "A")) {
    const rule = ruleOf(s.id);
    if (!CLASS_A_RULES.includes(rule)) throw new Error(`right-release steps: the planner emitted Class A row ${s.id}, whose rule is not in CLASS_A_RULES`);
    if (s.deferred) { notes.push(`${s.id}: not in the step list: ${s.deferred}`); continue; }
    if (!byRule.has(rule)) byRule.set(rule, []);
    byRule.get(rule).push(s);
  }
  const posix = (p) => String(p).split(path.sep).join("/");
  const repoName = repositoryName(root);
  // Narrow reads let one commit reuse another commit's Class A result for a row whose inputs did not change. A row the
  // repository's own CLI runs also reads that CLI and the CI configuration it plans from, so a rule's code change reruns it.
  const runnerReads = /(^|\s)(node\s+)?packages\/release\//.test(runner) ? ["ci", "package.json", "packages/release"].filter((f) => tracked.some((t) => t === f || t.startsWith(`${f}/`))) : [];
  // `cargo package -p <crate> --list --locked` reads the crate's own folder, every manifest and lock the resolve loads,
  // and the toolchain and Cargo configuration; nothing else in the repository changes its answer.
  const cargoInputs = tracked.filter((f) => /(^|\/)Cargo\.(toml|lock)$/.test(f) || /^(rust-toolchain(\.toml)?|\.cargo\/config(\.toml)?)$/.test(f)).map(posix);
  const crateDirs = new Map((context.rustUnits ?? []).map((u) => [u.name, u.dir]));
  const nestedAppDirs = new Set(tracked.filter((f) => f.endsWith("/right-release.config.json")).map((f) => path.posix.dirname(f)));
  checks.push({ id: "app-rules", cmd: `${repoName ? `RK_REPOSITORY_NAME=${repoName} ` : ""}${runner} scan app-rules`, dir: ".", reads: ["."] });
  for (const [rule, rows] of [...byRule].sort(([a], [b]) => a.localeCompare(b))) {
    if (PER_FILE[rule]) {
      checks.push({ id: rule, cmd: `${runner} scan ${rule}`, dir: ".", reads: ["."], files: PER_FILE[rule] });
      continue;
    }
    const perRow = rows.length > 1 && rows.every((r) => r.id.includes(":"));
    const readsOf = (r) => {
      if (READS_ARE_FILES.has(rule) && Array.isArray(r.files) && r.files.length) return [...new Set([...r.files.map(posix), ...runnerReads])].sort();
      const dir = rule === "cargo-package-list" ? crateDirs.get(r.id.slice(rule.length + 1)) : null;
      return dir ? [...new Set([posix(dir), ...cargoInputs, ...runnerReads])].sort() : ["."];
    };
    if (perRow) for (const r of rows) checks.push({ id: r.id, cmd: `${runner} scan ${r.id}`, dir: ".", reads: readsOf(r) });
    else checks.push({ id: rule, cmd: `${runner} scan ${rule}`, dir: ".", reads: rows.length === 1 ? readsOf(rows[0]) : ["."] });
  }
  // Class B and tests: one Cargo workspace per folder the rows run in. A test row is built in `b` with
  // --no-run and run in `tests` with the same words, so the test step compiles nothing.
  const workspaces = new Map();
  const ws = (dir) => {
    const key = posix(dir || ".");
    if (!workspaces.has(key)) workspaces.set(key, { id: key === "." ? "root" : key.replace(/[^A-Za-z0-9._-]+/g, "-"), dir: key, reads: [key], b: [], build: [], tests: [] });
    return workspaces.get(key);
  };
  const words = (r) => {
    const env = Object.entries(r.env ?? {}).map(([k, v]) => `${k}=${/^[A-Za-z0-9@%+=:,./_-]*$/.test(v) ? v : `'${String(v).replace(/'/g, `'"'"'`)}'`}`);
    const quote = (a) => (/^[A-Za-z0-9@%+=:,./_-]+$/.test(a) ? a : `'${String(a).replace(/'/g, `'"'"'`)}'`);
    return [...env, r.tool, ...r.args.map(quote)].join(" ");
  };
  const rowSteps = [];
  for (const r of planned.scans.filter((x) => x.class === "B")) {
    // A row the root workspace runs inside a nested app (`pnpm --dir desktop-app-template run test`) belongs to that
    // app's own release, like the app's workspace (below): its test calls the app's own tools.
    const at = r.args.indexOf("--dir");
    const inApp = at >= 0 && typeof r.args[at + 1] === "string" ? posix(r.args[at + 1]).replace(/\/+$/, "") : null;
    if (inApp && !includeApps && [...nestedAppDirs].some((d) => inApp === d || inApp.startsWith(`${d}/`))) { notes.push(`${r.id}: runs in the nested app ${inApp}; its own release runs it (--include-apps to list it)`); continue; }
    const w = ws(r.cwd);
    // Which steps carry this row, so a reader of the gate's job results (step 6, qualify) can name each row's ending.
    const carried = { id: r.id, class: "B", workspace: w.id, cmds: [] };
    rowSteps.push(carried);
    const put = (list, cmd) => { list.push(cmd); carried.cmds.push(cmd); };
    if (r.tool === "cargo" && r.args[0] === "test" && r.args.includes("--no-run")) {
      put(w.b, words(r)); // a test row that only builds (an end-to-end crate's binaries) is a build step
    } else if (r.tool === "cargo" && r.args[0] === "test") {
      const dd = r.args.indexOf("--");
      const head = dd >= 0 ? r.args.slice(0, dd) : r.args;
      const tail = dd >= 0 ? r.args.slice(dd) : [];
      put(w.b, words({ ...r, args: [...head.filter((a) => a !== "--no-fail-fast"), "--no-run"] }));
      put(w.tests, words({ ...r, args: [...head, ...tail] }));
    } else if (r.kind === "test") {
      put(w.tests, words(r));
    } else {
      put(w.b, words(r));
    }
  }
  // The rules and the tests need the repository's Node dependencies, which a commit does not carry: one setup
  // step installs them from the frozen lockfile, keyed on the lockfile and every manifest it covers.
  const setup = [];
  // One install per pnpm lock root (RightKit has four: the root, e2e-app, desktop-app-template, sync-worker).
  const lockRoots = tracked.filter((f) => f === "pnpm-lock.yaml" || f.endsWith("/pnpm-lock.yaml")).map((f) => path.posix.dirname(f)).sort();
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
  // A nested app (a folder below the root with its own right-release.config.json, as RightKit's e2e-app and
  // desktop-app-template are) is its own release: its compile goes through its own door with its own step list
  // (checkpoint 5 takes the reference app through rightkit-gate). The repository's list keeps its Class A rows
  // and leaves its workspaces out unless asked (--include-apps), as RightKit's own CI never compiled them.
  for (const [key, w] of [...workspaces]) {
    const app = w.dir !== "." && [...nestedAppDirs].some((d) => w.dir === d || w.dir.startsWith(`${d}/`));
    if (app && !includeApps) { notes.push(`workspace ${w.dir}: a nested app; its compile is its own release (--include-apps to list it)`); workspaces.delete(key); }
  }
  // A crate named with --skip-crate (a unit red on main in both gates, with its issue) is left out of the Class B
  // and test steps, and said; never used to make a list pass in place of a fix.
  for (const name of skipCrates) {
    const named = new RegExp(`(^| )-p ${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}( |$)`);
    for (const w of workspaces.values()) {
      const before = w.b.length + w.tests.length;
      w.b = w.b.filter((c) => !named.test(c)); w.tests = w.tests.filter((c) => !named.test(c));
      if (before !== w.b.length + w.tests.length) notes.push(`crate ${name}: ${before - w.b.length - w.tests.length} step(s) left out (--skip-crate)`);
    }
  }
  // Step 6 (orthic#34, option B): each publishable crate of the root workspace is packed with cargo's verify build
  // (`cargo package --locked -p <crate>`) as a package step of that workspace. The verify build compiles the packed
  // crate against crates.io, which catches a crate whose path dependencies changed under their published versions.
  // Its reads are the crate's own folder, every path dependency's folder (transitively) and the root's Cargo and
  // toolchain files, so a gate that keys a step on its own reads reruns only the crates whose inputs changed. Steps
  // are in dependency order: the gate runs no step after a failed one, so a crate that waits on an unpublished
  // dependency stops only what comes after it, and qualification publishes in the same order. A crate that does not
  // build on this host (ci/gate.config.json platforms) is verified on its own hosts.
  const rootWorkspace = workspaces.get(".");
  if (rootWorkspace) {
    const graph = crateWorkspaces.pathDependencies(root);
    const dirOf = new Map(crateWorkspaces.crateWorkspaces(root).map((w) => [w.name, posix(w.dir)]));
    const rootInputs = tracked.filter((f) => /^(Cargo\.(toml|lock)|rust-toolchain(\.toml)?|\.cargo\/config(\.toml)?)$/.test(f)).map(posix);
    const closure = (name) => {
      const seen = new Set(); const queue = [...(graph.get(name) ?? [])];
      while (queue.length) { const n = queue.shift(); if (!seen.has(n)) { seen.add(n); queue.push(...(graph.get(n) ?? [])); } }
      return seen;
    };
    const units = (context.rustUnits ?? []).filter((u) => u.publish && u.cargoDir === "." && !skipCrates.includes(u.name) && crateRunsOn(context.crateFeatures?.[u.name] ?? {}, platform));
    const byName = new Map(units.map((u) => [u.name, u]));
    const ordered = []; const placed = new Set();
    const place = (name, path = new Set()) => {
      if (placed.has(name) || !byName.has(name)) return;
      if (path.has(name)) throw new Error(`right-release steps: the path dependencies of ${name} form a cycle`);
      path.add(name);
      for (const dep of [...(graph.get(name) ?? [])].sort()) place(dep, path);
      path.delete(name); placed.add(name); ordered.push(byName.get(name));
    };
    for (const name of [...byName.keys()].sort()) place(name);
    for (const u of ordered) {
      const reads = [...new Set([posix(u.dir), ...[...closure(u.name)].map((d) => dirOf.get(d)).filter(Boolean), ...rootInputs])].sort();
      const cmd = `cargo package --locked -p ${u.name}`;
      (rootWorkspace.package ??= []).push({ cmd, reads });
      rowSteps.push({ id: `package:${u.name}`, class: "B", workspace: rootWorkspace.id, cmds: [cmd] });
    }
  }
  // Step 5 (--to package): an app is packaged by its own release command inside the gate's job, after its build and
  // tests: `right-release build --platform mac|win` in the folder with the app's right-release.config.json. Only the
  // hosts that package (macOS, Windows) get the step; a nested app gets it only with --include-apps, like its build.
  const PACKAGE_PLATFORM = { darwin: "mac", win32: "win" };
  if (PACKAGE_PLATFORM[platform]) {
    const appDirs = [...(tracked.includes("right-release.config.json") ? ["."] : []), ...(includeApps ? [...nestedAppDirs] : [])];
    for (const dir of appDirs) {
      const w = workspaces.get(dir);
      if (!w || !w.b.length) { notes.push(`app ${dir}: no Class B steps, so no package step (the gate packages only what it built)`); continue; }
      w.package = [`${runner} build --platform ${PACKAGE_PLATFORM[platform]}`, ...(w.package ?? [])];
    }
  }
  const list = {
    env: ["RUSTDOCFLAGS"],
    setup,
    fingerprints: [...fingerprints],
    checks,
    workspaces: [...workspaces.values()].filter((w) => w.b.length).map((w) => ({ ...w, build: w.build, tests: w.tests })),
  };
  // A Class A row is carried by the check of its own id, or by its rule's one check.
  for (const r of planned.scans.filter((x) => x.class === "A" && !x.deferred)) {
    const id = checks.some((c) => c.id === r.id) ? r.id : ruleOf(r.id);
    rowSteps.push({ id: r.id, class: "A", check: id });
  }
  const kept = new Set(list.workspaces.map((w) => w.id));
  // A Class B row left out (a nested app, --skip-crate) is not carried; a reader finds it missing, never passed.
  const stepsOf = new Map(list.workspaces.map((w) => [w.id, new Set([...w.b, ...w.tests, ...(w.package ?? []).map((step) => (typeof step === "string" ? step : step.cmd))])]));
  const carriedRows = rowSteps.filter((r) => r.class === "A" || (kept.has(r.workspace) && r.cmds.every((c) => stepsOf.get(r.workspace).has(c))));
  return { list, notes, rows: planned.scans.length, carried: carriedRows, planned: planned.scans };
}

// Written synchronously: the CLI exits right after, and an asynchronous write to a pipe is cut at 64 KiB.
export async function stepsCommand(argv, { cwd = process.cwd(), out = (l) => fs.writeSync(1, l), err = (l) => console.error(l) } = {}) {
  const value = (flag) => { const i = argv.indexOf(flag); return i >= 0 ? argv[i + 1] : undefined; };
  const host = value("--host");
  const root = path.resolve(cwd, value("--root") ?? ".");
  const runner = value("--runner") ?? "right-release";
  const fingerprints = argv.flatMap((a, i) => (a === "--fingerprint" ? [argv[i + 1]] : []));
  try {
    const skipCrates = argv.flatMap((a, i) => (a === "--skip-crate" ? [argv[i + 1]] : []));
    const { list, notes } = generateSteps(root, { host, runner, fingerprints, includeApps: argv.includes("--include-apps"), skipCrates });
    for (const n of notes) err(`right-release steps: note: ${n}`);
    out(`${JSON.stringify(list, null, 2)}\n`);
    return 0;
  } catch (error) { err(error.message); return 2; }
}
