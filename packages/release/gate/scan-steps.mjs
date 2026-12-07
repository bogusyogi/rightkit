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
import { execFileSync } from "node:child_process";
import { planScans, runScans, scanFailures, scanDeferrals, scanToolPolicyFromPipeline } from "../deterministic-scans.mjs";

// The Class A rules today's planner can emit. `scan --list` prints these, and the generator refuses a planned
// Class A row whose rule is not here (gate/scan-steps.test.mjs holds the two in step).
export const CLASS_A_RULES = Object.freeze([
  "actionlint", "advisory-exceptions", "biome", "cargo-audit", "cargo-deny", "cargo-metadata", "cargo-package-list",
  "changelog-version", "dependency-freshness", "eslint", "feature-coverage", "generated-docs", "ghsa-audit",
  "gradle-lock", "json-parse", "license", "node-check", "ownership-catalog", "oxlint", "path-policy", "pnpm-audit",
  "pnpm-lockfile", "python-lock", "qa-runner-version", "rightkit-version-feed", "rustfmt", "secret-scan",
  "shellcheck", "signing-notary-readiness", "signing-receipt-in-snapshot", "suite-api", "swift-lock", "toml-parse",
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

export function plan(root, { files = null, platform = process.platform, includeTests = false } = {}) {
  return planScans({
    changed: files ?? trackedFiles(root), contentRoot: root, liveRoot: root, platform, includeTests,
    cargoCommand: ["cargo"], readBytes: (f) => fs.readFileSync(f),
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
  awaitedEnrolment ??= await import("../scan-tool-enrolment.mjs");
  awaitedRoots ??= await import("../managed-roots.mjs");
  const root = path.resolve(cwd);
  const planned = files.length ? plan(root, { files: files.map((f) => f.split(path.sep).join("/")) }) : memoPlan(root);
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
export function generateSteps(root, { host, runner = "right-release", fingerprints = [] } = {}) {
  const platform = HOSTS[host];
  if (!platform) throw new Error(`right-release steps: --host must be linux, darwin or win32 (got ${JSON.stringify(host)})`);
  const planned = plan(root, { platform, includeTests: true });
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
  for (const [rule, rows] of [...byRule].sort(([a], [b]) => a.localeCompare(b))) {
    if (PER_FILE[rule]) {
      checks.push({ id: rule, cmd: `${runner} scan ${rule}`, dir: ".", reads: ["."], files: PER_FILE[rule] });
      continue;
    }
    const perRow = rows.length > 1 && rows.every((r) => r.id.includes(":"));
    const readsOf = (r) => (READS_ARE_FILES.has(rule) && Array.isArray(r.files) && r.files.length ? [...new Set(r.files.map(posix))].sort() : ["."]);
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
  for (const r of planned.scans.filter((x) => x.class === "B")) {
    const w = ws(r.cwd);
    if (r.tool === "cargo" && r.args[0] === "test") {
      const dd = r.args.indexOf("--");
      const head = dd >= 0 ? r.args.slice(0, dd) : r.args;
      const tail = dd >= 0 ? r.args.slice(dd) : [];
      w.b.push(words({ ...r, args: [...head.filter((a) => a !== "--no-fail-fast"), "--no-run"] }));
      w.tests.push(words({ ...r, args: [...head, ...tail] }));
    } else if (r.kind === "test") {
      w.tests.push(words(r));
    } else {
      w.b.push(words(r));
    }
  }
  // The rules and the tests need the repository's Node dependencies, which a commit does not carry: one setup
  // step installs them from the frozen lockfile, keyed on the lockfile and every manifest it covers.
  const tracked = trackedFiles(root);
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
  for (const w of workspaces.values()) if (setup.length) w.setup = setup;
  const list = {
    env: ["RUSTDOCFLAGS"],
    setup,
    fingerprints: [...fingerprints],
    checks,
    workspaces: [...workspaces.values()].filter((w) => w.b.length).map((w) => ({ ...w, build: w.build, tests: w.tests })),
  };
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
    const { list, notes } = generateSteps(root, { host, runner, fingerprints });
    for (const n of notes) err(`right-release steps: note: ${n}`);
    out(`${JSON.stringify(list, null, 2)}\n`);
    return 0;
  } catch (error) { err(error.message); return 2; }
}
