#!/usr/bin/env node
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import { fileURLToPath, pathToFileURL } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { managedRuntimeClient, spawnCollect } from "./managed-cargo.mjs";
import { defaultSpawnAsync, planScans, runScans } from "./deterministic-scans.mjs";
import { createBrokerLive } from "./broker-admission.mjs";
import { pathDependencyDirs, readCargoPackage } from "./crate-graph.mjs";
import { deriveCrateLayers } from "./local-publish.mjs";
import { RUNTIME_BUDGET_CRATES } from "./runtime-budget-crates.mjs";
import { measureRuntimeCrate, bindRuntimeManifest } from "./local-runtime.mjs";
import { gateIdentity, gateScanResult, runGateBuild } from "./gate/gate-qualify.mjs";
import { crateRunsOn } from "./cross-targets.mjs";

export const REPOSITORY = "bogusyogi/rightkit";
export class QualifyError extends Error {
  constructor(message) { super(message); this.name = "QualifyError"; }
}
const refuse = (message) => { throw new QualifyError(message); };
const CI_DISPATCH_REFUSAL = "--with-ci raw GitHub dispatch is retired; use RustRight broker rightkit-dispatch publish workflow with request_id & expected_sha; run local qualification separately without --with-ci";

export const HOSTS = Object.freeze({
  win: Object.freeze({ key: "win", name: "windows", os: "win32", root: "D:/Claude/rightkit", scratch: "D:/scratch/rk-localq", reach: ["win"] }),
  mac: Object.freeze({ key: "mac", name: "macos", os: "darwin", root: "/Volumes/D/claude/rightkit", scratch: "/Volumes/D/scratch/rk-localq", reach: ["ssh", "mac"] }),
});
const CANONICAL_HOST = "mac";
const CRATE_NAME = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
const ID = /^[a-z0-9][a-z0-9-]{0,79}$/;
const SHA40 = /^[0-9a-f]{40}$/;
const SHA64 = /^[0-9a-f]{64}$/;
const SAFE_TOKEN = /^[A-Za-z0-9._:/\\,=@+-]+$/;
const HOST_TIMEOUT_MS = 4 * 60 * 60 * 1000;
const sha256 = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");
const tail = (text, lines = 40) => String(text ?? "").split(/\r?\n/).slice(-lines).join("\n");
const list = (text, what) => {
  const names = String(text ?? "").split(",").map((name) => name.trim()).filter(Boolean);
  for (const name of names) if (!CRATE_NAME.test(name)) refuse(`${what}: invalid crate name ${JSON.stringify(name)}`);
  return names;
};

export const GATE_CONFIG_FILE = ".rightkit-gate.json";
export const DEFAULT_QUALIFY_CONFIG = Object.freeze({
  repository: REPOSITORY,
  hosts: Object.freeze({ win: Object.freeze({ root: HOSTS.win.root }), mac: Object.freeze({ root: HOSTS.mac.root }) }),
  approvedArtifacts: "ci/approved-artifacts.json",
  promotionWorkflow: "publish-reviewed.yml",
});
const ORIGIN_URL = /^(?:https?:\/\/(?:[^@/\s]+@)?github\.com\/|ssh:\/\/git@github\.com(?:-[A-Za-z0-9._-]+)?(?::\d+)?\/|git@github\.com(?:-[A-Za-z0-9._-]+)?:)([A-Za-z0-9._-]+)\/([A-Za-z0-9._-]+?)(?:\.git)?\/?$/;
const REPOSITORY_SLUG = /^[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+$/;
const APPROVALS_PATH = /^[A-Za-z0-9._-]+(?:\/[A-Za-z0-9._-]+)*\.json$/;
const WORKFLOW_FILE = /^[A-Za-z0-9._-]+\.ya?ml$/;

export function repositoryFromOrigin(url) {
  const m = ORIGIN_URL.exec(String(url ?? "").trim());
  if (!m || m[1] === "." || m[1] === ".." || m[2] === "." || m[2] === "..") return null;
  const slug = `${m[1]}/${m[2]}`;
  return slug.toLowerCase() === REPOSITORY.toLowerCase() ? REPOSITORY : slug;
}

export function loadQualifyConfig({ root, git, readText = (file) => fs.readFileSync(file, "utf8"), exists = fs.existsSync }) {
  const origin = git(["remote", "get-url", "origin"], root);
  const repository = repositoryFromOrigin(origin);
  if (!repository) refuse(`cannot derive owner/name from \`git remote get-url origin\` (${origin === null || origin === undefined || origin === "" ? "no origin remote" : JSON.stringify(String(origin).replace(/\/\/[^@/\s]*@/, "//"))}); the repository must have a GitHub origin`);
  const own = repository === DEFAULT_QUALIFY_CONFIG.repository;
  const file = path.join(root, GATE_CONFIG_FILE);
  let doc = {};
  if (exists(file)) {
    try { doc = JSON.parse(String(readText(file)).replace(/^\uFEFF/, "")); } catch (error) { refuse(`${GATE_CONFIG_FILE} is not valid JSON: ${error.message}`); }
    if (!doc || typeof doc !== "object" || Array.isArray(doc)) refuse(`${GATE_CONFIG_FILE} must be a JSON object`);
    for (const key of Object.keys(doc)) if (!["hosts", "approvedArtifacts", "promotionWorkflow"].includes(key)) refuse(`${GATE_CONFIG_FILE}: unknown key ${JSON.stringify(key)} (known: hosts, approvedArtifacts, promotionWorkflow)`);
  } else if (!own) {
    refuse(`${repository} has no ${GATE_CONFIG_FILE} at its root and no built-in values (only ${DEFAULT_QUALIFY_CONFIG.repository} has); commit one: { "hosts": { "win": { "root": "<checkout on the Dell>" }, "mac": { "root": "<checkout on the Mac>" } }, "approvedArtifacts": "ci/approved-artifacts.json", "promotionWorkflow": "publish-reviewed.yml" }`);
  }
  const missing = (what) => refuse(`${GATE_CONFIG_FILE} does not set ${what}, and only ${DEFAULT_QUALIFY_CONFIG.repository} has a default for it`);
  const approvedArtifacts = doc.approvedArtifacts ?? (own ? DEFAULT_QUALIFY_CONFIG.approvedArtifacts : missing("approvedArtifacts"));
  if (typeof approvedArtifacts !== "string" || !APPROVALS_PATH.test(approvedArtifacts) || approvedArtifacts.split("/").includes("..")) refuse(`${GATE_CONFIG_FILE}: approvedArtifacts must be a plain repository-relative .json path`);
  const promotionWorkflow = doc.promotionWorkflow ?? (own ? DEFAULT_QUALIFY_CONFIG.promotionWorkflow : missing("promotionWorkflow"));
  if (typeof promotionWorkflow !== "string" || !WORKFLOW_FILE.test(promotionWorkflow)) refuse(`${GATE_CONFIG_FILE}: promotionWorkflow must be a workflow file name such as publish-reviewed.yml`);
  if (doc.hosts !== undefined && (!doc.hosts || typeof doc.hosts !== "object" || Array.isArray(doc.hosts))) refuse(`${GATE_CONFIG_FILE}: hosts must be an object keyed by win and mac`);
  const hosts = {};
  for (const key of Object.keys(doc.hosts ?? {})) if (!Object.hasOwn(HOSTS, key)) refuse(`${GATE_CONFIG_FILE}: unknown host ${JSON.stringify(key)} (win or mac)`);
  for (const key of Object.keys(HOSTS)) {
    const declared = doc.hosts?.[key];
    if (declared !== undefined) {
      if (!declared || typeof declared !== "object" || Array.isArray(declared) || typeof declared.root !== "string" || !SAFE_TOKEN.test(declared.root)) refuse(`${GATE_CONFIG_FILE}: hosts.${key}.root must be a plain checkout path`);
      hosts[key] = { root: declared.root };
    } else if (own) hosts[key] = { root: DEFAULT_QUALIFY_CONFIG.hosts[key].root };
  }
  return { repository, hosts, approvedArtifacts, promotionWorkflow };
}

export function hostRoot({ key, flags = {}, config }) {
  const root = flags[key] ?? config.hosts[key]?.root;
  if (typeof root !== "string" || !SAFE_TOKEN.test(root)) refuse(`no checkout root for the ${HOSTS[key].name} host: set hosts.${key}.root in ${GATE_CONFIG_FILE} or pass --${key}-root (needed because --hosts includes ${key})`);
  return root;
}

export function remoteScriptPath(root, file = fileURLToPath(import.meta.url)) {
  const rel = path.relative(root, file).split(path.sep).join("/");
  if (rel && !rel.startsWith("..") && !path.isAbsolute(rel)) return rel.includes("node_modules/") ? "node_modules/@rightkit/release/local-qualify.mjs" : rel;
  return /[\\/]node_modules[\\/]/.test(file) ? "node_modules/@rightkit/release/local-qualify.mjs" : "packages/release/local-qualify.mjs";
}

export const localHostKey = (platform = process.platform) => (platform === "win32" ? "win" : platform === "darwin" ? "mac" : refuse(`local qualification runs on the Dell (win32) or the Mac (darwin), not ${platform}`));
export const otherHostKey = (key) => (key === "win" ? "mac" : "win");

export function parseQualifyArgs(argv, platform = process.platform) {
  if (argv.includes("--with-ci")) refuse(CI_DISPATCH_REFUSAL);
  const [kind, ...rest] = argv;
  if (kind === "npm") refuse("npm has no local qualification: publish cargo --local --qualify-only is cargo only; qualify npm packages with publish.yml");
  if (kind !== "cargo") refuse("usage: right-release qualify cargo --crates <a,b> [--hosts win,mac] [--id <id>] [--allow-ignored-units <a,b>] [--jobs <n>] [--concurrency <n>] [--out <dir>] [--no-release]");
  const out = { kind, crates: [], hosts: ["win", "mac"], id: undefined, allowIgnoredUnits: [], jobs: undefined, concurrency: 2, runtimeRepeats: 3, waitIdleMin: 30, outRoot: undefined, roots: {}, release: true, withCi: false };
  for (let i = 0; i < rest.length; i += 1) {
    const arg = rest[i];
    if (arg === "--crates" || arg === "--crate") out.crates = list(rest[++i], arg);
    else if (arg === "--hosts") {
      out.hosts = String(rest[++i] ?? "").split(",").map((host) => host.trim()).filter(Boolean);
      if (!out.hosts.length || out.hosts.some((host) => !Object.hasOwn(HOSTS, host)) || new Set(out.hosts).size !== out.hosts.length) refuse("--hosts takes win, mac or win,mac");
    } else if (arg === "--id") out.id = rest[++i];
    else if (arg === "--allow-ignored-units") out.allowIgnoredUnits = list(rest[++i], arg);
    else if (arg === "--jobs") { out.jobs = Number(rest[++i]); if (!Number.isInteger(out.jobs) || out.jobs < 1 || out.jobs > 64) refuse("--jobs must be an integer from 1 to 64"); }
    else if (arg === "--concurrency") { out.concurrency = Number(rest[++i]); if (!Number.isInteger(out.concurrency) || out.concurrency < 1 || out.concurrency > 8) refuse("--concurrency must be an integer from 1 to 8"); }
    else if (arg === "--runtime-repeats") { out.runtimeRepeats = Number(rest[++i]); if (!Number.isInteger(out.runtimeRepeats) || out.runtimeRepeats < 3 || out.runtimeRepeats > 9) refuse("--runtime-repeats must be an integer from 3 to 9"); }
    else if (arg === "--wait-idle-min") { out.waitIdleMin = Number(rest[++i]); if (!Number.isInteger(out.waitIdleMin) || out.waitIdleMin < 0 || out.waitIdleMin > 240) refuse("--wait-idle-min must be an integer from 0 to 240"); }
    else if (arg === "--out") out.outRoot = rest[++i];
    else if (arg === "--win-root") out.roots.win = rest[++i];
    else if (arg === "--mac-root") out.roots.mac = rest[++i];
    else if (arg === "--no-release") out.release = false;
    else refuse(`unknown qualify option: ${arg}`);
  }
  if (!out.crates.length) refuse("qualify cargo requires --crates <a,b>");
  if (new Set(out.crates).size !== out.crates.length) refuse("--crates names a crate more than once");
  for (const name of out.allowIgnoredUnits) if (!out.crates.includes(name)) refuse(`--allow-ignored-units names ${name}, which is not in --crates`);
  if (out.id !== undefined && !ID.test(out.id)) refuse("--id must match [a-z0-9][a-z0-9-]{0,79}");
  for (const [key, value] of Object.entries(out.roots)) if (typeof value !== "string" || !SAFE_TOKEN.test(value)) refuse(`--${key}-root must be a plain path`);
  out.outRoot = out.outRoot ?? HOSTS[localHostKey(platform)].scratch;
  return out;
}

export function parseHostArgs(argv) {
  const out = { root: undefined, id: undefined, commit: undefined, crates: [], out: undefined, exclude: [], allowIgnoredUnits: [], jobs: undefined, concurrency: 2, runtimeRepeats: 3, waitIdleMin: 30, canonical: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--root") out.root = argv[++i];
    else if (arg === "--id") out.id = argv[++i];
    else if (arg === "--commit") out.commit = argv[++i];
    else if (arg === "--crates") out.crates = list(argv[++i], arg);
    else if (arg === "--out") out.out = argv[++i];
    else if (arg === "--exclude") out.exclude = list(argv[++i], arg);
    else if (arg === "--allow-ignored-units") out.allowIgnoredUnits = list(argv[++i], arg);
    else if (arg === "--jobs") out.jobs = Number(argv[++i]);
    else if (arg === "--concurrency") out.concurrency = Number(argv[++i]);
    else if (arg === "--runtime-repeats") out.runtimeRepeats = Number(argv[++i]);
    else if (arg === "--wait-idle-min") out.waitIdleMin = Number(argv[++i]);
    else if (arg === "--canonical") out.canonical = true;
    else if (arg === "--repository") { out.repository = argv[++i]; if (!REPOSITORY_SLUG.test(out.repository ?? "")) refuse("--repository must be owner/name"); }
    else refuse(`unknown host option: ${arg}`);
  }
  if (!out.root || !out.out || !ID.test(out.id ?? "") || !SHA40.test(out.commit ?? "") || !out.crates.length) refuse("host needs --root, --out, --id, --commit and --crates");
  if (out.jobs !== undefined && !(Number.isInteger(out.jobs) && out.jobs >= 1 && out.jobs <= 64)) refuse("--jobs must be an integer from 1 to 64");
  if (!Number.isInteger(out.concurrency) || out.concurrency < 1 || out.concurrency > 8) refuse("--concurrency must be an integer from 1 to 8");
  if (!Number.isInteger(out.runtimeRepeats) || out.runtimeRepeats < 3 || out.runtimeRepeats > 9) refuse("--runtime-repeats must be an integer from 3 to 9");
  if (!Number.isInteger(out.waitIdleMin) || out.waitIdleMin < 0 || out.waitIdleMin > 240) refuse("--wait-idle-min must be an integer from 0 to 240");
  return out;
}

export function hostArgs({ root, id, commit, crates, out, exclude = [], allowIgnoredUnits = [], jobs, concurrency, runtimeRepeats = 3, waitIdleMin = 30, canonical, repository }) {
  const args = ["host", "--root", root, "--id", id, "--commit", commit, "--crates", crates.join(","), "--out", out, "--concurrency", String(concurrency ?? 2), "--runtime-repeats", String(runtimeRepeats), "--wait-idle-min", String(waitIdleMin)];
  if (exclude.length) args.push("--exclude", exclude.join(","));
  if (allowIgnoredUnits.length) args.push("--allow-ignored-units", allowIgnoredUnits.join(","));
  if (jobs !== undefined) args.push("--jobs", String(jobs));
  if (canonical) args.push("--canonical");
  if (repository !== undefined) args.push("--repository", repository);
  return args;
}

export function remoteCommand({ root, args, node = "node", script = "packages/release/local-qualify.mjs" }) {
  const tokens = [node, `${root}/${script}`, ...args];
  for (const token of tokens) if (!SAFE_TOKEN.test(token)) refuse(`refusing to send ${JSON.stringify(token)} to a remote shell`);
  return tokens.join(" ");
}

export function reachArgs(fromKey, command) {
  const [bin, ...prefix] = HOSTS[otherHostKey(fromKey)].reach;
  return { command: bin, args: [...prefix, command] };
}

const defaultGit = (args, cwd) => {
  const result = spawnSync("git", args, { cwd, encoding: "utf8", windowsHide: true, maxBuffer: 64 * 1024 * 1024 });
  if (result.error || result.status !== 0) return null;
  return (result.stdout ?? "").trim();
};
const defaultReadJson = (file) => { try { return JSON.parse(fs.readFileSync(file, "utf8")); } catch { return null; } };

export function checkoutState({ git, root }) {
  const head = git(["rev-parse", "HEAD"], root);
  if (!SHA40.test(head ?? "")) refuse("cannot resolve HEAD");
  const tree = git(["rev-parse", "HEAD^{tree}"], root);
  if (!SHA40.test(tree ?? "")) refuse("cannot resolve the HEAD tree");
  const dirty = git(["status", "--porcelain"], root);
  if (dirty === null) refuse("cannot read git status");
  if (dirty !== "") refuse(`the checkout is not clean; commit or stash first (a qualified candidate is exactly HEAD):\n${dirty}`);
  const remote = String(git(["ls-remote", "origin", "refs/heads/main"], root) ?? "").split(/\s+/)[0];
  if (!SHA40.test(remote)) refuse("cannot read origin/main");
  if (remote !== head && (git(["cat-file", "-e", `${remote}^{commit}`], root) === null || git(["merge-base", "--is-ancestor", head, remote], root) === null)) refuse(`HEAD ${head.slice(0, 12)} is not pushed to origin/main (${remote.slice(0, 12)}); push it first (fetch if origin/main is ahead)`);
  return { head, tree };
}

export function planUnits({ root, crates, readJson = defaultReadJson, readPackage = readCargoPackage, dependsOn, runtimeCoverage = [], withCi = false }) {
  const gateConfig = readJson(path.join(root, "ci", "gate.config.json")) ?? {};
  const assetGated = (readJson(path.join(root, "ci", "asset-gated.json")) ?? {}).crates ?? {};
  const linux = readJson(path.join(root, "ci", "linux-required.json"));
  if (!linux || linux.schema !== 1 || !Array.isArray(linux.crates)) refuse("ci/linux-required.json is missing or malformed; the Linux requirement cannot be derived");
  const members = new Set(crates);
  const deps = dependsOn ?? ((name) => pathDependencyDirs(path.join(root, "crates", name)).map((dir) => path.basename(dir)).filter((dep) => members.has(dep) && dep !== name));
  const info = new Map(); const ciOnly = new Set();
  for (const name of crates) {
    const dir = `crates/${name}`;
    if (!fs.existsSync(path.join(root, dir))) refuse(`unit directory not found: ${dir}`);
    const pkg = readPackage(path.join(root, dir));
    if (pkg.name !== name) refuse(`Cargo.toml [package].name ${JSON.stringify(pkg.name)} differs from --crates entry ${name}`);
    if (typeof pkg.version !== "string" || !/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(pkg.version)) refuse(`${name}: version ${JSON.stringify(pkg.version)} is not a plain x.y.z release version`);
    if (linux.crates.includes(name)) {
      if (!withCi) refuse(`${name} requires a Linux receipt, which local qualification cannot produce; qualify it through RustRight broker rightkit-dispatch publish workflow (--with-ci is retired)`);
      ciOnly.add(name);
    }
    if (RUNTIME_BUDGET_CRATES.includes(name) && !runtimeCoverage.includes(name)) refuse(`${name} is a continuous runtime owner with no trusted runtime coverage (scripts/ci/runtime-qualify.mjs TRUSTED_COVERAGE), so there is no workload for any host to run (--with-ci does not help: publish.yml has no runtime workload either); pin its coverage first`);
    const hosts = gateConfig.rust?.[name]?.os;
    if (RUNTIME_BUDGET_CRATES.includes(name) && hosts && !(hosts.includes("windows") && hosts.includes("macos"))) refuse(`${name}: a runtime owner needs its runtime proof on both native hosts, but ci/gate.config.json restricts it to ${hosts.join(", ")}`);
    if (hosts && !hosts.includes("macos")) refuse(`${name}: ci/gate.config.json restricts it to ${hosts.join(", ")}; crates are packed on macOS`);
    info.set(name, { name, version: pkg.version, dir, excludedOn: hosts && !hosts.includes("windows") ? ["win"] : [] });
  }
  const order = deriveCrateLayers(crates, deps).flat();
  return {
    units: order.map((name) => info.get(name)), layers: deriveCrateLayers(crates, deps),
    allow: { hostExclusion: order.filter((name) => info.get(name).excludedOn.length), noTest: [], ignored: [], missingAssets: order.filter((name) => Object.hasOwn(assetGated, name)) },
    ciRequired: order.filter((name) => ciOnly.has(name)),
  };
}

export function candidateIdFor({ crates, version, head }) {
  const slug = crates.map((name) => name.replace(/^rightkit-/, "")).join("-").slice(0, 44).replace(/-+$/, "");
  const id = ["local", slug, crates.length === 1 && version ? version.replaceAll(".", "") : null, head.slice(0, 6)].filter(Boolean).join("-");
  if (!ID.test(id)) refuse(`derived candidate id ${id} is invalid; pass --id`);
  return id;
}

const walk = (dir) => fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => (entry.isDirectory() ? walk(path.join(dir, entry.name)) : [path.join(dir, entry.name)]));
const BUNDLE_MANIFEST = "bundle.manifest.json";
const SAFE_RELATIVE = /^[A-Za-z0-9][A-Za-z0-9._-]*(?:\/[A-Za-z0-9][A-Za-z0-9._-]*)*$/;

export function writeBundleManifest(dir) {
  const files = walk(dir).map((file) => path.relative(dir, file).split(path.sep).join("/")).filter((rel) => rel !== BUNDLE_MANIFEST).sort()
    .map((rel) => ({ path: rel, sha256: sha256(fs.readFileSync(path.join(dir, rel))) }));
  fs.writeFileSync(path.join(dir, BUNDLE_MANIFEST), `${JSON.stringify({ schema: 1, files }, null, 2)}\n`);
  return files;
}

export function verifyBundle(dir) {
  let manifest;
  try { manifest = JSON.parse(fs.readFileSync(path.join(dir, BUNDLE_MANIFEST), "utf8")); } catch { refuse(`${dir} has no readable ${BUNDLE_MANIFEST}`); }
  if (manifest?.schema !== 1 || !Array.isArray(manifest.files)) refuse(`${dir}: unknown bundle manifest`);
  const listed = new Set();
  for (const row of manifest.files) {
    if (!SAFE_RELATIVE.test(row?.path ?? "") || !SHA64.test(row.sha256 ?? "") || listed.has(row.path)) refuse(`${dir}: malformed bundle manifest row`);
    listed.add(row.path);
    let bytes;
    try { bytes = fs.readFileSync(path.join(dir, ...row.path.split("/"))); } catch { refuse(`${dir}: ${row.path} is missing`); }
    if (sha256(bytes) !== row.sha256) refuse(`${dir}: ${row.path} changed after the host wrote it`);
  }
  for (const file of walk(dir)) {
    const rel = path.relative(dir, file).split(path.sep).join("/");
    if (rel !== BUNDLE_MANIFEST && !listed.has(rel)) refuse(`${dir}: unlisted file ${rel}`);
  }
  return manifest;
}

export function exportBundle(dir) {
  const manifest = verifyBundle(dir);
  return JSON.stringify({ schema: 1, files: [...manifest.files.map((row) => ({ path: row.path, sha256: row.sha256, b64: fs.readFileSync(path.join(dir, ...row.path.split("/"))).toString("base64") })), { path: BUNDLE_MANIFEST, sha256: sha256(fs.readFileSync(path.join(dir, BUNDLE_MANIFEST))), b64: fs.readFileSync(path.join(dir, BUNDLE_MANIFEST)).toString("base64") }] });
}

export function importBundle(text, dest) {
  let doc;
  try { doc = JSON.parse(text); } catch { refuse("the remote export is not JSON"); }
  if (doc?.schema !== 1 || !Array.isArray(doc.files) || !doc.files.length) refuse("the remote export is empty or of an unknown schema");
  if (fs.existsSync(dest)) refuse(`bundle destination already exists: ${dest}`);
  const seen = new Set();
  for (const row of doc.files) {
    if (!SAFE_RELATIVE.test(row?.path ?? "") || seen.has(row.path) || !SHA64.test(row.sha256 ?? "") || typeof row.b64 !== "string") refuse("the remote export holds a malformed file row");
    seen.add(row.path);
    const bytes = Buffer.from(row.b64, "base64");
    if (sha256(bytes) !== row.sha256) refuse(`the remote export altered ${row.path} in transit`);
    const file = path.join(dest, ...row.path.split("/"));
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, bytes, { flag: "wx" });
  }
  verifyBundle(dest);
  return dest;
}

function brokerIdentity(deps) {
  const client = (deps.managedRuntimeClient ?? managedRuntimeClient)();
  if (!client) refuse("the RustRight client is not installed on this host; qualification runs only through the broker, never plain cargo");
  return { name: "rustright", client: String(client).replaceAll("\\", "/"), sha256: sha256((deps.readFile ?? fs.readFileSync)(client)) };
}

function detectCargoCommand(deps) {
  const which = (command) => {
    const result = (deps.run ?? spawnSync)((deps.platform ?? process.platform) === "win32" ? "where" : "which", [command], { encoding: "utf8", windowsHide: true });
    return result.status === 0 ? String(result.stdout).split(/\r?\n/).map((line) => line.trim()).filter(Boolean) : [];
  };
  if (which("rustright").length) return ["rustright", "cargo"];
  const first = which("cargo")[0];
  if (first) { try { if (fs.readFileSync(first, "utf8").includes("cargo-guard.mjs")) return ["cargo"]; } catch {  } }
  return refuse("neither `rustright` nor the managed cargo shim (cargo-guard.mjs) is first on PATH; plain cargo is never used");
}

const loadFromRoot = (root, file) => {
  const target = path.join(root, "scripts", "ci", file);
  if (!fs.existsSync(target)) refuse(`${root} has no scripts/ci/${file}; local qualification runs the repository's own CI scripts (the ones its promotion workflow runs), so a repository without them cannot qualify crates this way`);
  return import(pathToFileURL(target).href);
};
const cliOf = (root) => {
  for (const rel of [["packages", "release", "cli", "right-release.mjs"], ["node_modules", "@rightkit", "release", "cli", "right-release.mjs"]]) if (fs.existsSync(path.join(root, ...rel))) return path.join(root, ...rel);
  return path.join(root, "packages", "release", "cli", "right-release.mjs");
};

// R2.2 step 6: on a host where the RustRight gate is installed, the gate runs Class A, Class B and the tests for the
// commit, from the owner's signed step list; this reads its answer back into the same record. The list is generated
// again here, with the runner the owner list names, and must equal the owner list, so every row maps to what ran.
export async function gateScanRecord({ root, commit, crates, gate, deps, log, modules }) {
  const env = deps.env ?? process.env;
  if (!env.GATE_HOME) refuse("the RustRight gate is installed but GATE_HOME is not set; the owner step list cannot be found");
  // The gate reads an owner list in GATE_HOME when there is one, else (owner's ruling G10) gate.json in the commit.
  let ownerFile = path.join(env.GATE_HOME, "owner", `${path.basename(root)}.json`);
  let owner;
  if (fs.existsSync(ownerFile)) {
    try { owner = JSON.parse(fs.readFileSync(ownerFile, "utf8")); } catch (error) { refuse(`the owner step list ${ownerFile} cannot be read (${error.code ?? error.message})`); }
  } else {
    ownerFile = `gate.json at ${commit.slice(0, 12)}`;
    const text = (deps.git ?? defaultGit)(["show", `${commit}:gate.json`], root);
    try { owner = JSON.parse(String(text ?? "")); } catch { refuse(`no owner step list in ${env.GATE_HOME}/owner and no readable gate.json in commit ${commit.slice(0, 12)}; write it with right-release steps and commit it`); }
  }
  const appRules = (owner.checks ?? []).find((c) => c.id === "app-rules")?.cmd ?? "";
  const runner = appRules.replace(/^RK_REPOSITORY_NAME=\S+ /, "").replace(/ scan app-rules$/, "");
  if (!runner || runner === appRules) refuse(`the owner step list ${ownerFile} has no app-rules check to name its runner`);
  const { generateSteps } = await import("./gate/scan-steps.mjs");
  const generated = (deps.generateSteps ?? generateSteps)(root, { host: deps.platform ?? process.platform, runner, fingerprints: owner.fingerprints ?? [] });
  if (JSON.stringify(generated.list) !== JSON.stringify(owner)) refuse(`the owner step list ${ownerFile} is not this commit's step list (right-release steps writes a different one); regenerate it at ${commit.slice(0, 12)} and have it signed`);
  log(`[local-qualify] scans: through the RustRight gate ${gate.client} (${generated.carried.length} rows)`);
  const ran = (deps.runGateBuild ?? runGateBuild)({ gate: gate.client, repo: root, commit, to: "package", env });
  if (ran.error) refuse(`the RustRight gate did not answer for ${commit.slice(0, 12)}: ${ran.error}`);
  // Each crate's verified pack (`package:<crate>`, orthic#34 option B) is judged for that crate alone, in gatePackUnit:
  // a crate waiting on a dependency that is not yet on crates.io must not stop the qualification of that dependency.
  const isPack = (r) => r.class === "B" && r.id.startsWith("package:");
  const result = gateScanResult({ carried: generated.carried.filter((r) => !isPack(r)), reply: ran.reply, results: ran.results });
  const packs = gateScanResult({ carried: generated.carried.filter(isPack), reply: ran.reply, results: ran.results });
  const ids = new Set(generated.carried.filter((r) => !isPack(r)).map((r) => r.id));
  const planned = generated.planned.filter((r) => ids.has(r.id));
  const cargoLocks = Object.fromEntries([...crates].sort().map((name) => [name, { path: `crates/${name}/Cargo.lock`, sha256: sha256(fs.readFileSync(path.join(root, "crates", name, "Cargo.lock"))) }]));
  const record = modules.buildLocalScanRecord({ result, planned, sourceCommit: commit, headCommit: commit, cargoLocks, observedTools: modules.observeToolVersions(), units: crates, files: (deps.git ?? defaultGit)(["ls-files", "-z"], root).split("\0").filter(Boolean).length });
  PACKED_ROWS.set(record, new Map(packs.scans.map((s) => [s.id.slice("package:".length), s.status])));
  return record;
}

// The gate's verified-pack ending per crate, kept beside a scan record without entering it (the record is sealed as before).
const PACKED_ROWS = new WeakMap();

async function localScanRecord({ root, commit, crates, jobs, scratch, deps, log }) {
  const modules = await (deps.loadScanModules ?? ((workspace) => loadFromRoot(workspace, "scan-receipt.mjs")))(root);
  const gate = (deps.gateIdentity ?? gateIdentity)({ env: deps.env ?? process.env });
  if (gate) return gateScanRecord({ root, commit, crates, gate, deps, log, modules });
  const run = deps.run ?? spawnSync;
  const exportRoot = fs.mkdtempSync(path.join(scratch, "export-"));
  try {
    const tarFile = path.join(exportRoot, "head.tar");
    const archived = run("git", ["archive", "--format=tar", "--prefix=rightkit/", "-o", tarFile, commit], { cwd: root, encoding: "utf8", windowsHide: true });
    const extracted = archived.status === 0 ? run("tar", ["-xf", "head.tar"], { cwd: exportRoot, encoding: "utf8", windowsHide: true }) : archived;
    if (extracted.status !== 0) refuse(`cannot export ${commit.slice(0, 12)} for the content scans: ${String(extracted.stderr ?? "").trim()}`);
    const repo = path.join(exportRoot, "rightkit");
    const tracked = String((deps.git ?? defaultGit)(["ls-files", "-z"], root) ?? "").split("\0").filter(Boolean);
    const unitDirs = crates.map((name) => `crates/${name}/`);
    const files = tracked.filter((file) => (!file.startsWith("crates/") && !file.startsWith("packages/")) || unitDirs.some((dir) => file.startsWith(dir)));
    const crateFeatures = (deps.readJson ?? defaultReadJson)(path.join(repo, "ci", "gate.config.json"))?.rust ?? {};
    const hostCommand = detectCargoCommand(deps);
    const plan = (deps.planScans ?? planScans)({ changed: files, contentRoot: repo, liveRoot: root, includeTests: false, localCompile: true, cargoCommand: hostCommand, crateFeatures, readBytes: (file) => fs.readFileSync(file) });
    const observedTools = modules.observeToolVersions();
    log(`[local-qualify] scans: ${plan.scans.length} planned over ${files.length} files (class A, then class B through the broker)`);
    const client = managedRuntimeClient(deps.env ?? process.env, deps.platform ?? process.platform) ?? (hostCommand[0] === "rustright" ? "rustright" : null);
    const brokerLive = client ? createBrokerLive({ client, env: deps.env ?? process.env, spawn: defaultSpawnAsync, platform: deps.platform ?? process.platform }) : null;
    const result = await (deps.runScans ?? runScans)(plan, { classes: ["A", "B"], jobs: Math.max(1, Number(jobs ?? 4) || 4), brokerHost: true, ...(brokerLive ? { brokerLive } : {}), onResult: (row, progress) => log(`[local-qualify] scan [${progress.done}/${progress.total}] ${row.status.padEnd(7)} ${row.id}`) });
    const cargoLocks = Object.fromEntries([...crates].sort().map((name) => [name, { path: `crates/${name}/Cargo.lock`, sha256: sha256(fs.readFileSync(path.join(root, "crates", name, "Cargo.lock"))) }]));
    return modules.buildLocalScanRecord({ result, planned: plan.scans, sourceCommit: commit, headCommit: commit, cargoLocks, observedTools, units: crates, files: files.length });
  } finally { fs.rmSync(exportRoot, { recursive: true, force: true }); }
}

// R2.2 step 6, gate mode: the gate has built, linted and tested every crate of this commit (the scan record says so,
// row by row), and packed each crate with cargo's verify build in its package step (`package:<crate>`, orthic#34
// option B), which compiles the packed crate against crates.io. A unit is then packed here without compiling again
// (cargo package --locked --no-verify: no compiler runs, so nothing passes the stand-in). Cargo's pack of one commit
// is byte-identical each time, so these are the bytes the gate verified. Its evidence is the gate's own rows for that
// crate, never a count it did not see. A crate that does not build on this host (ci/gate.config.json platforms) is
// verified on its own hosts, as before.
export async function gatePackUnit({ root, commit, unit, bundle, file, scans, run = spawnSync, packed: packedRows = PACKED_ROWS.get(scans), runsHere }) {
  const rows = (scans.scans ?? []).filter((r) => r.class === "B" && r.id.split(":").includes(unit.name));
  if (!rows.length) return { status: 1, stdout: "", stderr: `no Class B row of the gate's record names ${unit.name}; it was not built through the gate` };
  const failed = rows.filter((r) => r.status !== "pass");
  if (failed.length) return { status: 1, stdout: "", stderr: `the gate did not pass ${failed.map((r) => r.id).join(", ")}` };
  let here = runsHere;
  if (here === undefined) {
    let features = {};
    try { features = JSON.parse(fs.readFileSync(path.join(root, "ci", "gate.config.json"), "utf8")).rust?.[unit.name] ?? {}; } catch { features = {}; }
    here = crateRunsOn(features, process.platform);
  }
  const verified = packedRows?.get(unit.name);
  if (here && verified !== "pass") return { status: 1, stdout: "", stderr: verified === undefined ? `the gate's step list has no verified pack of ${unit.name} (package:${unit.name}); regenerate it with right-release steps` : `the gate did not verify the pack of ${unit.name} (package:${unit.name}: ${verified}); cargo's verify build compiles the packed crate against crates.io, so a dependency it needs may not be published yet` };
  fs.mkdirSync(bundle, { recursive: true });
  const target = path.join(bundle, "target");
  const packed = run("cargo", ["package", "-p", unit.name, "--locked", "--no-verify"], { cwd: root, encoding: "utf8", windowsHide: true, maxBuffer: 64 * 1024 * 1024, env: { ...process.env, CARGO_TARGET_DIR: target } });
  if (packed.error || packed.status !== 0) return { status: packed.status ?? 1, stdout: packed.stdout ?? "", stderr: `${packed.stderr ?? ""}${packed.error ? packed.error.message : ""}` };
  fs.copyFileSync(path.join(target, "package", file), path.join(bundle, file));
  fs.rmSync(target, { recursive: true, force: true });
  const tests = rows.filter((r) => r.id.startsWith("test:"));
  const evidence = {
    schema: "rightkit.gate-unit-evidence/1", runner: "rustright-gate", name: unit.name, version: unit.version, commit,
    artifactSha256: sha256(fs.readFileSync(path.join(bundle, file))),
    runs: [{ commit, passed: tests.length, ignored: 0, skipped: 0, counts: "test rows the gate passed for this crate, not test cases", steps: [...rows.map((r) => r.id), ...(here ? [`package:${unit.name}`] : [])] }],
    verifiedPack: here ? `package:${unit.name}` : "not on this host: its own hosts verify it (ci/gate.config.json platforms)",
  };
  fs.writeFileSync(path.join(bundle, "gate.json"), `${JSON.stringify(evidence, null, 2)}\n`);
  return { status: 0, stdout: `packed ${file} from the gate's passed rows (${rows.length})`, stderr: "" };
}

function repositoryOf({ git, root }) {
  const repository = repositoryFromOrigin(git(["remote", "get-url", "origin"], root));
  return repository ?? refuse("cannot derive owner/name from the origin remote; pass --repository owner/name");
}

export async function qualifyHost(options, deps = {}) {
  const log = deps.log ?? ((line) => process.stdout.write(`${line}\n`));
  const { root, id, commit, crates, exclude = [], allowIgnoredUnits = [], jobs, concurrency = 2, canonical = false, runtimeRepeats = 3, waitIdleMin = 30 } = options;
  const out = path.resolve(options.out);
  const platform = deps.platform ?? process.platform;
  const hostKey = localHostKey(platform);
  const git = deps.git ?? defaultGit;
  const head = git(["rev-parse", "HEAD"], root);
  if (head !== commit) refuse(`${hostKey}: HEAD is ${String(head).slice(0, 12)}, not the candidate commit ${commit.slice(0, 12)}; bring this checkout to it first`);
  const tree = git(["rev-parse", "HEAD^{tree}"], root);
  const dirty = git(["status", "--porcelain"], root);
  if (!SHA40.test(tree ?? "") || dirty !== "") refuse(`${hostKey}: the checkout is not clean at ${commit.slice(0, 12)}${dirty ? `:\n${dirty}` : ""}`);
  // The runner that qualified: the RustRight gate where it is installed (step 6), else the old broker.
  const gateRunner = (deps.gateIdentity ?? gateIdentity)({ env: deps.env ?? process.env });
  const gateMode = Boolean(gateRunner);
  const broker = gateRunner ?? brokerIdentity(deps);
  if (fs.existsSync(out)) refuse(`host output already exists: ${out}`);
  fs.mkdirSync(out, { recursive: true });
  const readJson = deps.readJson ?? defaultReadJson;
  const unitInfo = crates.map((name) => { const pkg = (deps.readPackage ?? readCargoPackage)(path.join(root, "crates", name)); return { name, version: pkg.version }; });
  const archiveScan = await (deps.loadArchiveScan ?? ((workspace) => loadFromRoot(workspace, "archive-secret-scan.mjs")))(root);
  const scans = await localScanRecord({ root, commit, crates, jobs, scratch: out, deps: { ...deps, git, readJson }, log });
  if (scans.passed !== true) refuse(`${hostKey}: deterministic scans did not pass:\n  - ${scans.problems.join("\n  - ")}`);
  const run = deps.runAsync ?? ((command, args, options) => spawnCollect(command, args, options));
  const cli = cliOf(root);
  const rows = new Array(unitInfo.length);
  const queue = unitInfo.map((unit, index) => ({ unit, index }));
  const failures = [];
  const worker = async () => {
    while (!failures.length && queue.length) {
      const { unit, index } = queue.shift();
      const file = `${unit.name}-${unit.version}.crate`;
      try {
        if (exclude.includes(unit.name)) { rows[index] = { name: unit.name, version: unit.version, file, sha256: null, bytesVerified: false, status: "allowed-exclusion", executed: 0, ignored: 0, skipped: 0, steps: [] }; continue; }
        const bundle = path.join(out, unit.name);
        const argv = [cli, "publish", "cargo", "--crate", unit.name, "--local", "--qualify-only", "--bundle", bundle, "--workspace", root, ...(allowIgnoredUnits.includes(unit.name) ? ["--allow-ignored"] : []), ...(jobs === undefined ? [] : ["--jobs", String(jobs)])];
        log(`[local-qualify] ${hostKey}: qualify ${unit.name}@${unit.version}`);
        const result = gateMode
          ? await (deps.gatePackUnit ?? gatePackUnit)({ root, commit, unit, bundle, file, scans, run: deps.runSync ?? spawnSync })
          : await run(process.execPath, argv, { cwd: root, encoding: "utf8", windowsHide: true, maxBuffer: 512 * 1024 * 1024, timeout: HOST_TIMEOUT_MS, env: process.env });
        if (result.error || result.status !== 0) refuse(`${unit.name}: qualify-only failed (${result.error?.message ?? `exit ${result.status}`})\n${tail(`${result.stdout ?? ""}\n${result.stderr ?? ""}`)}`);
        const crateFile = path.join(bundle, file);
        const bytes = fs.readFileSync(crateFile);
        const evidence = JSON.parse(fs.readFileSync(path.join(bundle, "gate.json"), "utf8"));
        const sha = sha256(bytes);
        const row = evidence.runs?.[0];
        if (evidence.artifactSha256 !== sha || evidence.commit !== commit || evidence.name !== unit.name || evidence.version !== unit.version || evidence.runs?.length !== 1 || row?.commit !== commit) refuse(`${unit.name}: the gate evidence does not describe the bundled archive at ${commit.slice(0, 12)}`);
        const scanned = await archiveScan.scanArchiveForSecrets({ file: crateFile, registry: "cargo", name: unit.name, version: unit.version, scratchRoot: out });
        if (canonical) {
          const metadata = await (deps.uploadMetadata ?? uploadMetadataFor)({ root, run: deps.runSync ?? spawnSync, crateFile, name: unit.name, version: unit.version, deps });
          fs.writeFileSync(path.join(bundle, `${unit.name}-${unit.version}.upload.json`), `${JSON.stringify(metadata)}\n`);
        }
        const ignored = row.ignored ?? 0; const skipped = row.skipped ?? 0;
        rows[index] = { name: unit.name, version: unit.version, file, sha256: sha, bytesVerified: true, archiveScan: scanned, status: ignored > 0 || skipped > 0 ? "allowed-skips" : "pass", executed: row.passed, ignored, skipped, steps: row.steps ?? [], evidence };
      } catch (error) { failures.push(`${unit.name}: ${error.message}`); }
    }
  };
  await Promise.all(Array.from({ length: Math.min(concurrency, unitInfo.length) }, worker));
  if (failures.length) refuse(`${hostKey}: qualification failed:\n  - ${failures.join("\n  - ")}`);
  let runtime;
  const runtimeRows = rows.filter((row) => RUNTIME_BUDGET_CRATES.includes(row.name));
  if (runtimeRows.length && gateMode) refuse(`${hostKey}: ${runtimeRows.map((r) => r.name).join(", ")} need the runtime proof, which still runs through the old broker; qualify them on a host without the gate until it moves (R2.2 step 6, rightkit#2118)`);
  if (runtimeRows.length) {
    const excluded = runtimeRows.filter((row) => row.status === "allowed-exclusion").map((row) => row.name);
    if (excluded.length) refuse(`${hostKey}: ${excluded.join(", ")} ${excluded.length > 1 ? "are runtime owners" : "is a runtime owner"}; the runtime proof needs both native hosts, so it cannot be excluded from one`);
    runtime = { schema: 1, kind: "local-runtime", crates: {} };
    for (const row of runtimeRows) {
      try {
        runtime.crates[row.name] = await (deps.measureRuntime ?? measureRuntimeCrate)({ root, commit, crate: row.name, version: row.version, archiveSha256: row.sha256, candidateId: id, broker, cargoCommand: detectCargoCommand(deps), repository: options.repository ?? repositoryOf({ git, root }), scratch: path.join(path.dirname(out), `${path.basename(out)}-runtime-scratch`), repeats: runtimeRepeats, waitIdleMs: waitIdleMin * 60_000, log }, deps.runtime ?? {});
      } catch (error) { refuse(`${hostKey}: runtime proof for ${row.name} refused:\n  - ${String(error.message).split("\n").join("\n    ")}`); }
    }
  }
  const result = { schema: 1, kind: "local-host-result", host: HOSTS[hostKey].name, hostOs: platform, arch: deps.arch ?? process.arch, candidateId: id, commit, tree, broker, qualifiedAt: (deps.now ?? (() => new Date().toISOString()))(), scans, units: rows, ...(runtime ? { runtime } : {}) };
  fs.writeFileSync(path.join(out, "host-result.json"), `${JSON.stringify(result, null, 2)}\n`);
  writeBundleManifest(out);
  log(`[local-qualify] ${hostKey}: ${rows.length} unit(s) qualified; bundle ${out}`);
  return { out, result };
}

async function uploadMetadataFor({ root, run, crateFile, name, version, deps }) {
  const scratch = fs.mkdtempSync(path.join(path.dirname(path.dirname(crateFile)), "meta-"));
  try {
    const unpacked = run("tar", ["-xzf", path.basename(crateFile), "-C", scratch.replaceAll("\\", "/")], { cwd: path.dirname(crateFile), encoding: "utf8", windowsHide: true });
    if (unpacked.status !== 0) refuse(`cannot unpack ${path.basename(crateFile)}`);
    const inner = path.join(scratch, `${name}-${version}`);
    const metadata = await (deps.cargoMetadata ?? (async (manifest) => {
      const { runCargoReadOnly } = await import("./publish-cargo.mjs");
      const { runCargoSync } = await import("./managed-cargo.mjs");
      const result = await runCargoReadOnly(["metadata", "--format-version", "1", "--no-deps", "--manifest-path", manifest], { cwd: root, encoding: "utf8", maxBuffer: 512 * 1024 * 1024, windowsHide: true }, (_command, args, settings) => runCargoSync(args, settings), () => {});
      if (result.error || result.status !== 0) refuse(`cargo metadata failed for ${name}: ${tail(result.stderr)}`);
      return JSON.parse(result.stdout);
    }))(path.join(inner, "Cargo.toml"));
    const pkg = metadata.packages.find((item) => item.name === name && item.version === version);
    if (!pkg) refuse(`${path.basename(crateFile)}: packaged Cargo.toml does not describe ${name}@${version}`);
    const { buildCrateUploadMetadata } = await (deps.loadPublish ?? ((workspace) => loadFromRoot(workspace, "publish.mjs")))(root);
    return buildCrateUploadMetadata(pkg, pkg.readme ? fs.readFileSync(path.join(inner, pkg.readme), "utf8") : null);
  } finally { fs.rmSync(scratch, { recursive: true, force: true }); }
}

export function writeStoredZip(entries) {
  const locals = []; const central = []; let offset = 0;
  for (const { name, data } of entries) {
    if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,200}$/.test(name)) refuse(`unsafe ZIP entry name ${JSON.stringify(name)}`);
    const nameBytes = Buffer.from(name); const crc = zlib.crc32(data) >>> 0;
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0); local.writeUInt16LE(20, 4); local.writeUInt16LE(0, 6); local.writeUInt16LE(0, 8); local.writeUInt16LE(0, 10); local.writeUInt16LE(0x0021, 12);
    local.writeUInt32LE(crc, 14); local.writeUInt32LE(data.length, 18); local.writeUInt32LE(data.length, 22); local.writeUInt16LE(nameBytes.length, 26);
    const header = Buffer.alloc(46);
    header.writeUInt32LE(0x02014b50, 0); header.writeUInt16LE((3 << 8) | 20, 4); header.writeUInt16LE(20, 6); header.writeUInt16LE(0x0021, 14);
    header.writeUInt32LE(crc, 16); header.writeUInt32LE(data.length, 20); header.writeUInt32LE(data.length, 24); header.writeUInt16LE(nameBytes.length, 28);
    header.writeUInt32LE(((0o100644) << 16) >>> 0, 38); header.writeUInt32LE(offset, 42);
    locals.push(local, nameBytes, data); central.push(header, nameBytes);
    offset += local.length + nameBytes.length + data.length;
  }
  const directory = Buffer.concat(central); const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0); end.writeUInt16LE(entries.length, 8); end.writeUInt16LE(entries.length, 10); end.writeUInt32LE(directory.length, 12); end.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, directory, end]);
}

export function buildManifest({ id, commit, units, repository = REPOSITORY }) {
  return {
    schema: 1, registry: "crates", commit, repository, source: "local", candidateId: id,
    units: units.map(({ name, version, dir, crate, metadata }) => ({ name, version, dir, file: `${name}-${version}.crate`, size: crate.length, sha256: sha256(crate), metaFile: `${name}-${version}.upload.json`, metaSha256: sha256(metadata) })),
  };
}

export function buildReceipt({ result, candidateId, manifestSha256, allow }) {
  return {
    schema: 1, kind: "local-verify", host: result.host, hostOs: result.hostOs, arch: result.arch, registry: "crates", candidateId,
    commit: result.commit, tree: result.tree, manifestSha256, broker: result.broker, qualifiedAt: result.qualifiedAt,
    allowHostExclusion: [...allow.hostExclusion], allowNoTest: [...allow.noTest], allowIgnored: [...allow.ignored], allowMissingAssets: [...allow.missingAssets],
    scans: result.scans,
    units: result.units.map((row) => ({ ...row })),
    ...(result.runtime ? { runtime: bindRuntimeManifest(result.runtime, manifestSha256) } : {}),
  };
}

export function sealCandidate({ id, commit, tree, plan, bundles, readFile = fs.readFileSync, stage, repository = REPOSITORY }) {
  const results = {};
  for (const [key, dir] of Object.entries(bundles)) {
    const result = JSON.parse(readFile(path.join(dir, "host-result.json"), "utf8"));
    if (result.kind !== "local-host-result" || result.commit !== commit || result.tree !== tree || result.candidateId !== id || result.hostOs !== HOSTS[key].os || result.host !== HOSTS[key].name) refuse(`${key}: the host result is not for ${id} at ${commit.slice(0, 12)} on ${HOSTS[key].name}`);
    results[key] = result;
  }
  const canonical = bundles[CANONICAL_HOST];
  if (!canonical) refuse("the macOS host is the canonical packer; --hosts must include mac to cut a candidate");
  const units = plan.units.map((unit) => {
    const file = `${unit.name}-${unit.version}.crate`;
    const crate = readFile(path.join(canonical, unit.name, file));
    const metadata = readFile(path.join(canonical, unit.name, `${unit.name}-${unit.version}.upload.json`));
    for (const [key, result] of Object.entries(results)) {
      const row = result.units.find((item) => item.name === unit.name);
      if (!row) refuse(`${key}: no result for ${unit.name}`);
      if (row.status !== "allowed-exclusion" && row.sha256 !== sha256(crate)) refuse(`${unit.name}: ${key} packed ${String(row.sha256).slice(0, 12)} but the canonical macOS archive is ${sha256(crate).slice(0, 12)}; the hosts qualified different bytes, so no candidate is cut (use publish.yml for this unit)`);
    }
    return { name: unit.name, version: unit.version, dir: unit.dir, crate, metadata };
  });
  const allow = { ...plan.allow, ignored: plan.units.filter((unit) => Object.values(results).some((result) => (result.units.find((row) => row.name === unit.name)?.ignored ?? 0) > 0)).map((unit) => unit.name) };
  const manifest = buildManifest({ id, commit, units, repository });
  const manifestBytes = Buffer.from(`${JSON.stringify(manifest, null, 2)}\n`);
  const manifestSha256 = sha256(manifestBytes);
  const files = [{ name: "manifest.json", data: manifestBytes }, ...units.flatMap((unit) => [{ name: `${unit.name}-${unit.version}.crate`, data: unit.crate }, { name: `${unit.name}-${unit.version}.upload.json`, data: unit.metadata }])];
  const receipts = Object.fromEntries(Object.keys(results).map((key) => [HOSTS[key].name, Buffer.from(`${JSON.stringify(buildReceipt({ result: results[key], candidateId: id, manifestSha256, allow }), null, 2)}\n`)]));
  stage({ files, receipts, allow });
  return { manifest, manifestSha256, files, receipts, allow, units, zip: writeStoredZip(files) };
}

export function candidateDocument({ id, commit, units, allow, names, hashes, ci }) {
  const candidate = { id, source: "local", sourceSha: commit, registry: "crates", units: units.map((unit) => unit.name), allow, release: { tag: `candidate-${id}` }, assets: Object.fromEntries(Object.entries(names).map(([kind, name]) => [kind, { name, sha256: hashes[kind] }])), ...(ci ? { ci } : {}) };
  const artifacts = units.map((unit) => ({ registry: "crates", name: unit.name, version: unit.version, sha256: sha256(unit.crate), reviewer: null, reviewRef: null }));
  return { candidate, approval: { candidates: [candidate], artifacts } };
}

export const CI_WORKFLOW = "publish.yml";
export function ciDispatchArgs() { refuse(CI_DISPATCH_REFUSAL); }
export async function dispatchCi() { refuse(CI_DISPATCH_REFUSAL); }

export async function runQualify(argv, deps = {}) {
  if (argv.includes("--with-ci")) refuse(CI_DISPATCH_REFUSAL);
  const log = deps.log ?? ((line) => process.stdout.write(`${line}\n`));
  const platform = deps.platform ?? process.platform;
  const parsed = parseQualifyArgs(argv, platform);
  const here = localHostKey(platform);
  const root = deps.root ?? path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
  const git = deps.git ?? defaultGit;
  const { head, tree } = checkoutState({ git, root });
  const config = loadQualifyConfig({ root, git, readText: deps.readText, exists: deps.exists });
  const roots = Object.fromEntries(parsed.hosts.map((key) => [key, hostRoot({ key, flags: parsed.roots, config })]));
  const reviewed = await (deps.loadReviewed ?? ((workspace) => loadFromRoot(workspace, "reviewed-candidate.mjs")))(root);
  const plan = planUnits({ root, crates: parsed.crates, readJson: deps.readJson, readPackage: deps.readPackage, dependsOn: deps.dependsOn, runtimeCoverage: Object.keys(reviewed.RUNTIME_PROOF_WORKLOADS), withCi: parsed.withCi });
  const id = parsed.id ?? candidateIdFor({ crates: parsed.crates, version: plan.units[0].version, head });
  const outDir = path.join(parsed.outRoot, id);
  const exec = deps.exec ?? ((command, args, options) => spawnCollect(command, args, { encoding: "utf8", windowsHide: true, maxBuffer: 1024 * 1024 * 1024, timeout: HOST_TIMEOUT_MS, ...options }));
  const remoteNode = deps.remoteNode ?? process.env.RK_LOCALQ_REMOTE_NODE ?? "node";
  const script = deps.script ?? remoteScriptPath(root);
  log(`[qualify] ${id}: ${plan.units.map((unit) => `${unit.name}@${unit.version}`).join(", ")} at ${head.slice(0, 12)} on ${parsed.hosts.join(" + ")} (${config.repository})`);

  const runHost = async (key) => {
    const host = HOSTS[key];
    const hostOut = `${key === here ? outDir : `${host.scratch}/${id}`}/${key}`;
    const args = hostArgs({ root: roots[key], id, commit: head, crates: parsed.crates, out: hostOut, exclude: plan.units.filter((unit) => unit.excludedOn.includes(key)).map((unit) => unit.name), allowIgnoredUnits: parsed.allowIgnoredUnits, jobs: parsed.jobs, concurrency: parsed.concurrency, runtimeRepeats: parsed.runtimeRepeats, waitIdleMin: parsed.waitIdleMin, canonical: key === CANONICAL_HOST, ...(config.repository === REPOSITORY ? {} : { repository: config.repository }) });
    if (key === here) {
      const options = parseHostArgs(args.slice(1));
      const { out } = await (deps.qualifyHost ?? qualifyHost)({ ...options, root }, deps.host ?? {});
      return out;
    }
    const reach = reachArgs(here, remoteCommand({ root: roots[key], args, node: remoteNode, script }));
    const ran = await exec(reach.command, reach.args, {});
    if (ran.error || ran.status !== 0) refuse(`${key}: remote qualification failed (${ran.error?.message ?? `exit ${ran.status}`})\n${tail(`${ran.stdout ?? ""}\n${ran.stderr ?? ""}`)}`);
    const pull = reachArgs(here, remoteCommand({ root: roots[key], args: ["export", "--dir", hostOut], node: remoteNode, script }));
    const exported = await exec(pull.command, pull.args, {});
    if (exported.error || exported.status !== 0) refuse(`${key}: cannot pull the bundle (${exported.error?.message ?? `exit ${exported.status}`})\n${tail(exported.stderr)}`);
    return importBundle(exported.stdout, path.join(outDir, key));
  };
  const hostRuns = parsed.hosts.map(runHost);
  const labels = parsed.hosts;
  const settled = await Promise.allSettled(hostRuns);
  const failed = settled.map((row, index) => {
    if (row.status !== "rejected") return null;
    const message = String(row.reason?.message ?? row.reason);
    return message.startsWith(`${labels[index]}:`) ? message : `${labels[index]}: ${message}`;
  }).filter(Boolean);
  if (failed.length) refuse(`qualification failed:\n${failed.join("\n")}`);
  const bundles = Object.fromEntries(parsed.hosts.map((key, index) => [key, settled[index].value]));
  const ci = null;
  for (const dir of Object.values(bundles)) verifyBundle(dir);
  if (!(parsed.hosts.includes("win") && parsed.hosts.includes("mac"))) {
    log(`[qualify] ${id}: only ${parsed.hosts.join(", ")} ran; bundles are in ${outDir}. A candidate needs both hosts, so none is cut.`);
    return { id, outDir, bundles, candidate: null };
  }
  const upload = await (deps.loadUpload ?? ((workspace) => loadFromRoot(workspace, "upload.mjs")))(root);
  const assetsDir = path.join(outDir, "assets"); const stageDir = path.join(outDir, "stage");
  const stage = ({ files, receipts, allow }) => {
    fs.mkdirSync(path.join(stageDir, "packed"), { recursive: true });
    for (const { name, data } of files) fs.writeFileSync(path.join(stageDir, "packed", name), data, { flag: "wx" });
    for (const [host, data] of Object.entries(receipts)) { fs.mkdirSync(path.join(stageDir, "receipts", host), { recursive: true }); fs.writeFileSync(path.join(stageDir, "receipts", host, `receipt-${host}.json`), data, { flag: "wx" }); }
    const staged = upload.loadSealed({ packDir: path.join(stageDir, "packed"), registry: "crates", unitsText: plan.units.map((unit) => unit.name).join(" ") });
    const problems = [...staged.problems];
    if (staged.manifest) problems.push(...upload.checkLocalReceipts({ manifest: staged.manifest, manifestSha256: staged.manifestSha256, receiptsDir: path.join(stageDir, "receipts"), allow, candidate: { id }, ...(ci ? { linuxRequired: [] } : {}) }));
    if (problems.length) refuse(`the sealed candidate would be refused at promotion:\n  - ${problems.join("\n  - ")}`);
  };
  const sealed = sealCandidate({ id, commit: head, tree, plan, bundles, stage, repository: config.repository });
  fs.mkdirSync(assetsDir, { recursive: true });
  const names = { packed: reviewed.localAssetName(id, "packed"), windows: reviewed.localAssetName(id, "windows"), macos: reviewed.localAssetName(id, "macos") };
  const contents = { packed: sealed.zip, windows: sealed.receipts.windows, macos: sealed.receipts.macos };
  const hashes = {};
  for (const [kind, name] of Object.entries(names)) { fs.writeFileSync(path.join(assetsDir, name), contents[kind], { flag: "wx" }); hashes[kind] = sha256(contents[kind]); }
  const document = candidateDocument({ id, commit: head, units: sealed.units, allow: sealed.allow, names, hashes, ci });
  reviewed.validateCandidate(structuredClone(document.candidate));
  fs.writeFileSync(path.join(outDir, "candidate.json"), `${JSON.stringify(document, null, 2)}\n`, { flag: "wx" });
  if (parsed.release) {
    const tag = document.candidate.release.tag;
    const created = (deps.spawn ?? spawnSync)("gh", ["release", "create", tag, "--repo", config.repository, "--prerelease", "--target", head, "--title", `Local qualification ${id}`, "--notes", `Locally qualified candidate ${id} at ${head}. Not a release; promoted only by ${config.promotionWorkflow} after its pins are committed.`, ...Object.values(names).map((name) => path.join(assetsDir, name))], { encoding: "utf8", windowsHide: true });
    if (created.error || created.status !== 0) refuse(`gh release create failed: ${tail(`${created.stdout ?? ""}\n${created.stderr ?? ""}`)}`);
    const view = (deps.spawn ?? spawnSync)("gh", ["api", `repos/${config.repository}/releases/tags/${tag}`], { encoding: "utf8", windowsHide: true });
    let release; try { release = JSON.parse(view.stdout); } catch { refuse("cannot read the created prerelease back"); }
    const have = new Map((release.assets ?? []).map((asset) => [asset.name, asset.size]));
    if (release.prerelease !== true || Object.values(names).some((name) => have.get(name) !== fs.statSync(path.join(assetsDir, name)).size) || have.size !== Object.keys(names).length) refuse(`the prerelease ${tag} does not hold exactly the three assets`);
    log(`[qualify] prerelease ${tag} created and read back`);
  }
  log(`[qualify] candidate ${id} sealed. Add this to ${config.approvedArtifacts} (a reviewer sets reviewer and reviewRef, adds the two publish.test.mjs lines, commits; ${config.promotionWorkflow} then promotes it; nothing was written for you):`);
  log(JSON.stringify(document, null, 2));
  if (ci) log(`[qualify] ci: run ${ci.runId} is pinned in the candidate; promotion admits it as clean-room proof when it lands (${plan.ciRequired?.length ? `its success is REQUIRED for ${plan.ciRequired.join(", ")}` : "pending proceeds on the local bytes, a failure needs allow.ciFailure"}). Watch it: gh run watch ${ci.runId} -R ${config.repository}`);
  return { id, outDir, bundles, candidate: document.candidate, document };
}

const realOrSelf = (file) => { try { return fs.realpathSync(file); } catch { return path.resolve(file); } };
if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) {
  const [first, ...rest] = process.argv.slice(2);
  const fail = (error) => { process.stderr.write(`right-release qualify: ${error.message}\n`); process.exitCode = 1; };
  try {
    if (first === "host") await qualifyHost(parseHostArgs(rest));
    else if (first === "export") { const dir = rest[0] === "--dir" ? rest[1] : undefined; if (!dir || rest.length !== 2) refuse("usage: local-qualify.mjs export --dir <bundle>"); process.stdout.write(exportBundle(path.resolve(dir))); }
    else await runQualify(process.argv.slice(2));
  } catch (error) { fail(error); }
}
