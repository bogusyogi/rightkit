#!/usr/bin/env node
import fs from "node:fs";
import { createHash, randomUUID } from "node:crypto";
import { openClassAHistory, openClassBHistory } from "../class-a-cache-history.mjs";
import { mainOnlyProblem, qaReceiptFileProblem, compileRowKeyPart, classAConcurrency, expectedStageLine, overrunEvents, journeyReceiptEntries, journeyBinariesProblem, gateLockFileEnv } from "../step1c.mjs";
import { loadTomlParse, rethrowIfTomlLoadError } from "../toml-parser.mjs";
import { scanEnforcement, scanSnapshotEnforcement, EN_RULES } from "../enforcement.mjs";
const cacheRestartNote = (o) => ({ store, reason, storeAside }) => (o.out ?? console.log)(`rightkit-gate: cache restarted: ${store} could not be used (${reason}); ${storeAside ? `the old one is kept at ${storeAside}` : "there was no old store to keep"}; every row is checked once more and stored here`);
import { writeFileAtomic } from "../atomic-write.mjs";
import { envNamed, gateRunsRoot, resolveManagedRoots } from "../managed-roots.mjs";
import { resolveBrokerClient, spawnBrokerClient } from "../broker-client.mjs";
import os from "node:os";
import path from "node:path";
import { hostTarget } from "../cross-targets.mjs";
import { FOREIGN_PRE_COMMIT, retireHooksIn } from "../hook-retirement.mjs";
import { fileURLToPath } from "node:url";
import { installIdentity, installStateBytes } from "../dependency-identity.mjs";
import { pnpmVersionAnswer } from "../snapshot-dependency-reuse.mjs";
import { BIOME_CONFIG_FILES, CHECKER_IDENTITY, OXLINT_CONFIG_FILES, ESLINT_CONFIG_FILES, LOCAL_CLASS_B_JOBS, WORKSPACE_RUST_FILE, ancestorConfigChanged, ancestorDirsOf, canonicalJson, defaultSpawn, defaultSpawnAsync, rememberReads, judgeUnitList, blockedUnitsOf, digestScanSet, fileScanCache, findRustfmt, metadataArgs, planScans, planUnitListScans, publisherRequirementScan, runScans, sidecarBoundCrate, scanToolPolicyFromPipeline, scanDeferrals, scanFailures, seamRunState } from "../deterministic-scans.mjs";
import { codeClosure } from "../code-closure.mjs";
import { changedLockNames, parseLock, reach } from "../lock-graph.mjs";
import { resolveExecutor } from "../gate-executor.mjs";
const gateResolveExecutor = (args) => resolveExecutor({ ...args, gateWrappers: true });
function brokerToolchainOf(o, executor) {
  if (o.spawn !== defaultSpawn || executor?.kind !== "broker" || !Array.isArray(executor.cargo) || executor.cargo.length < 2) return null;
  let answer = null;
  try { const launcher = resolveOnPath(executor.cargo[0], { env: o.env, platform: o.platform }); answer = launcher ? brokerToolchain({ launcher }) : null; } catch { answer = null; }
  return answer?.ok ? answer : null;
}
// The toolchain the broker runs, as one string (the registered rustc and cargo versions with their sha256 prefixes), or null when the host configuration does not name one.
// Class B unit keys use this instead of the text of rust-toolchain(.toml) (bogusyogi/rightkit#2088); the forecast and the validated lookup share buildCacheDigest, so both read it the same way.
export const resolvedToolchainKey = (bt) => (bt?.ok === true && typeof bt.rustc?.version === "string" && typeof bt.cargo?.version === "string" ? `${bt.rustc.version}|${bt.cargo.version}` : null);
import { ALL_UNITS_ERRORS, ALL_UNITS_EXCEPTIONS_FILE, BROKER_EXCEPTIONS_FILE, BROKER_EXCEPTION_ERRORS, CARGO_WORKSPACE_LIST_FILE, CARGO_WORKSPACE_LIST_KEY, RIGHTKIT_IDENTITY_FILE, authorizeAllUnits, authorizeNoBroker, checkCargoWorkspaceList, describeAllUnitsException, describeBrokerException, isRightKitIdentity, unitsOfSelector } from "../broker-exception.mjs";
import { SIGNING_REFUSAL_CODES, suiteSigningRefusals } from "../suite-signing-policy.mjs";
import { gitListRustFiles } from "../signing-files.mjs";
import { nativeHelpersFromConfig } from "../native-helpers.mjs";
import { buildCoverageReport, limitedEvidenceOf, seconds, writeCoverageReport } from "../gate-coverage.mjs";
import { renderViews, renderViewsOf } from "../render-views.mjs";
import { LINUX_BROKER_ROUTE, NO_BROKER_ENV, directCargoPath, directPlatform, managedRuntimeClient, realCargoOf, runCargoSync } from "../managed-cargo.mjs";
import { createBrokerLive, wireStatus } from "../broker-admission.mjs";
import { qaAppAlreadyRunningProblems, qaKeychainSshReadinessOutcome, shouldRunPackageAdmission } from "../f7-class-a-checks.mjs";
import { requestSigningAgent } from "../signing-agent-client.mjs";
import { detectMacSigningSession } from "../macos-signing-session.mjs";
import { requireMacGuiSession } from "../signing-agent-install.mjs";
import { bindingOf, builtBinsOfRun, compileOutputsRecord, compileReuseProblem, compileStageReuse, endRun, readReceipt, RECEIPT_SCHEMA, receiptKey, sameBinding, sameSource, sealedFor, stagesTo, startRun, STAGES, STAGE_SOURCES, writeReceipt } from "../gate-stages.mjs";
import { spawn as spawnBackground, spawnSync as spawnInherit } from "../background-process.mjs";
let stampChildLines = false;
const STAMP_RELAY = fileURLToPath(new URL("../stamp-relay.mjs", import.meta.url));
const inheritLaunch = (cmd, a, opts) => (stampChildLines
  ? spawnInherit(process.execPath, [STAMP_RELAY, cmd, ...a], { ...opts, stdio: "inherit" })
  : spawnInherit(cmd, a, { ...opts, stdio: "inherit" }));
import { readDiskPolicy, scratchRoots } from "../disk-policy.mjs";
import { buildDirectReceipt, directVerdict, resolveTargetDirectory, verifyDirectReceipt, writeDirectDiagnostics } from "../direct-receipt.mjs";
import { platformDirOf } from "../platform-dir.mjs";
import { buildInventory, classifyUnitResults, dependencyFirstOrder, selectAffectedAcrossInventories, classifyUnitRows, unitListReport } from "../affected-units.mjs";
import { BUILD_CONTROL_PROTOCOL, HANDSHAKE_PROBE_ID, RUNTIME_MANIFEST_FILE, brokerControlTarget, parseRuntimeIdentity, runtimeManifestPathOf } from "../seam-broker.mjs";
import { snapshotReclaimJudge } from "../seam-broker.mjs";
import net from "node:net";
import { installSpawnLedger } from "../spawn-ledger.mjs";
import { rememberedVersion, resolveOnPath } from "../tool-version-memo.mjs";
import { brokerToolchain } from "../broker-toolchain.mjs";
import { SNAPSHOT_PROOF_COUNTS, snapshotProofLine } from "../snapshot.mjs";
import { contentStore, installProbeMemo } from "../probe-memo.mjs";
import { discoveryRun, sealedRepoInfo, setTreeListingStore } from "../snapshot-git.mjs";
import { processIdentity, snapshotLockBody, verdictFileName } from "../gate-seam.mjs";
import { closeDeadRuns, endOf, openRunRecord, recordsRun } from "../run-record.mjs";

const PRIVATE_SCOPED_COMPILE = Symbol("private scoped compile");
const CLASS_A_HISTORY = Symbol("Class A cache history");
const UNIT_LIST_UNION = Symbol("unit list union");
const ROW_DIGEST_MEMO = new Map();
const ROW_DIGEST_STATS = { hits: 0, misses: 0, ms: 0 };
const ZERO = /^0+$/;
const SAFE_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const posix = (p) => String(p).replaceAll("\\", "/");
const text = (r) => String(r?.stdout ?? "");
const failed = (r) => !r || Boolean(r.error) || r.status !== 0;
const why = (r) => String(r?.error?.message ?? r?.stderr ?? "").trim().split(/\r?\n/).slice(-3).join(" | ");

export const PARTIAL_EXIT = 3;
export const PLATFORMS = Object.freeze(["mac", "win", "ios", "android"]);
export const MOBILE_PLATFORMS = Object.freeze(new Set(["ios", "android"]));
const CLASS_B_KEY_SCHEMA = "rightkit.class-b-key/3";
const RULE_VERDICT_SCHEMA = "rightkit.rule-verdict/1";
export function ruleVerdictCache({ checkout, spawn }) {
  try {
    const common = spawn("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"], { cwd: checkout });
    if (failed(common) || !text(common).trim()) return null;
    const dir = path.join(text(common).trim(), "rightkit-gate-cache", "rule-verdicts");
    const file = (k) => path.join(dir, `${k}.json`);
    return {
      key: (parts) => createHash("sha256").update(canonicalJson({ schema: RULE_VERDICT_SCHEMA, node: process.version, platform: `${process.platform}-${process.arch}`, ...parts })).digest("hex"),
      passed: (k, { needRules = false } = {}) => { try { const r = JSON.parse(fs.readFileSync(file(k), "utf8")); return r?.status === "pass" && (!needRules || (Number.isInteger(r.rules) && r.rules > 0)) ? r : null; } catch { return null; } },
      pass: (k, rules = null) => { try { const r = JSON.parse(fs.readFileSync(file(k), "utf8")); if (r?.status === "pass" && (Number.isInteger(r.rules) || !Number.isInteger(rules))) return; } catch {  } try { fs.mkdirSync(dir, { recursive: true }); const tmp = `${file(k)}.${process.pid}.tmp`; fs.writeFileSync(tmp, JSON.stringify({ schema: RULE_VERDICT_SCHEMA, status: "pass", ...(Number.isInteger(rules) ? { rules } : {}), at: new Date().toISOString() })); fs.renameSync(tmp, file(k)); } catch {  } },
    };
  } catch { return null; }
}
const isNonCodePackageFile = (rel) => /(?:^|\/)(?:package\.json|CHANGELOG\.md|rightkit-versions\.json)$|\.md$|\.test\.(?:mjs|cjs|js)$/i.test(rel);
const gatePackageMemo = new Map();
function gatePackageIdentity(gatePackage = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..")) {
  if (!gatePackageMemo.has(gatePackage)) {
    const h = createHash("sha256");
    const walk = (d) => fs.readdirSync(d, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1)).forEach((e) => { if (e.name === "node_modules" || e.name.startsWith(".")) return; const p = path.join(d, e.name); const rel = path.relative(gatePackage, p).split(path.sep).join("/"); if (e.isDirectory()) walk(p); else if (e.isFile() && !isNonCodePackageFile(rel)) { h.update(rel); h.update("\0"); h.update(fs.readFileSync(p)); } });
    walk(gatePackage);
    gatePackageMemo.set(gatePackage, h.digest("hex"));
  }
  return gatePackageMemo.get(gatePackage);
}
export function brokerTimesOf(row, readFile = fs.readFileSync) {
  const file = row?.snapshotEvidence?.receiptPath;
  if (typeof file !== "string" || !file) return null;
  try {
    const doc = JSON.parse(readFile(file, "utf8"));
    const d = doc?.provenance?.payload && typeof doc.provenance.payload === "object" ? { ...doc, ...doc.provenance.payload } : doc;
    const num = (v) => (Number.isFinite(Number(v)) && v !== null && v !== undefined ? Number(v) : null);
    const times = { queueMs: num(d.queueMs), runMs: num(d.runMs), rebuilt: num(d.attribution?.rebuilt?.count) };
    return times.queueMs === null && times.runMs === null ? null : times;
  } catch { return null; }
}
const brokerTimesText = (row) => {
  if (row?.cached) return "";
  const t = brokerTimesOf(row);
  if (!t) return "";
  const s = (ms) => (ms === null ? "?" : `${Math.round(ms / 1000)}s`);
  return ` [broker: queued ${s(t.queueMs)}, ran ${s(t.runMs)}${t.rebuilt === null ? "" : `, rebuilt ${t.rebuilt} unit(s)`}]`;
};
const closureGateMemo = new Map();
function closureIdentityFor(gatePackage, schema, entryFiles, dataFiles = []) {
  const pkg = gatePackage ?? path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  const key = `${schema}\0${pkg}`;
  if (closureGateMemo.has(key)) return closureGateMemo.get(key);
  const absEntries = entryFiles.map((f) => path.join(pkg, f));
  let digest;
  if (absEntries.every((f) => fs.existsSync(f))) {
    const h = createHash("sha256");
    h.update(`${schema}\0`);
    for (const { name, text } of codeClosure(absEntries, pkg)) {
      if (isNonCodePackageFile(name)) continue;
      h.update(name); h.update("\0"); h.update(text); h.update("\0");
    }
    for (const rel of dataFiles) {
      const f = path.join(pkg, rel);
      try { h.update(rel); h.update("\0"); h.update(fs.readFileSync(f)); h.update("\0"); } catch {  }
    }
    digest = h.digest("hex");
  } else {
    digest = gatePackageIdentity(pkg);
  }
  closureGateMemo.set(key, digest);
  return digest;
}
export function sidecarGateIdentity() {
  return "rightkit.sidecar-stage/2";
}
export function appRuleGateIdentity(gatePackage = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..")) {
  return closureIdentityFor(gatePackage, "rightkit.app-rule-gate/2", [], ["consumer-contracts.json", "ownership-mandatory-set.json", "templates/cargo-profiles.toml"]);
}
export function formatMissTag(row) {
  const miss = row?.cacheMiss;
  if (!miss) return `[miss: ${row?.cacheKeyError ? "key-error" : "uncacheable"}]`;
  if (miss.kind === "new") return "[miss: new]";
  if (miss.kind === "unchanged") return "[miss: unchanged]";
  const why = miss.why ?? {};
  const parts = [];
  if (why.tool) parts.push("toolVersion");
  if (why.command) parts.push("command");
  if (Array.isArray(why.env) && why.env.length) parts.push(`env(${why.env.slice(0, 4).join(",")})`);
  if (why.inheritedEnv === true) parts.push("inheritedEnv");
  else if (Array.isArray(why.inheritedEnv) && why.inheritedEnv.length) parts.push(`inheritedEnv(${why.inheritedEnv.slice(0, 4).join(",")})`);
  if (why.inputsChanged > 0) parts.push(`inputs(${(why.inputs ?? []).slice(0, 4).join(",")})`);
  return `[miss: ${parts.join(", ") || "changed"}]`;
}
const CLASS_A_KEY_SCHEMA = "rightkit.class-a-key/3";
function classAEnvironmentBound(scan) { return scan.executes === true || scan.tool === "pnpm"; }
const CLASS_B_JUDGE_FILES = Object.freeze({
  seam: ["gate-seam.mjs", "seam-broker.mjs", "cargo-target-shim.mjs", "cargo-ledger.mjs"],
  direct: ["cargo-target-shim.mjs", "snapshot-metadata.mjs", "cargo-ledger.mjs", "gate-seam.mjs"],
});
export const CLASS_B_JUDGE_SCHEMA = Object.freeze({ seam: "seam/1", direct: "direct/1" });
export const classBJudgeFiles = () => CLASS_B_JUDGE_FILES;
const classBKeyIdentityMemo2 = new Map();
function classBKeyIdentity(route = "direct") {
  if (!classBKeyIdentityMemo2.has(route)) {
    const h = createHash("sha256");
    h.update(CLASS_B_KEY_SCHEMA);
    h.update(`\0route:${route}\0`);
    h.update(`\0judge:${CLASS_B_JUDGE_SCHEMA[route]}\0`);
    classBKeyIdentityMemo2.set(route, h.digest("hex").slice(0, 24));
  }
  return classBKeyIdentityMemo2.get(route);
}
let gateCodeIdentityMemo = null;
function gateCodeIdentity() {
  if (gateCodeIdentityMemo === null) {
    const h = createHash("sha256");
    h.update(CHECKER_IDENTITY ?? `unidentified-${process.pid}-${Date.now()}`);
    h.update("\0");
    h.update(fs.readFileSync(fileURLToPath(import.meta.url)));
    for (const f of ["cargo-target-shim.mjs", "seam-broker.mjs", "gate-seam.mjs", "snapshot-metadata.mjs", "cargo-ledger.mjs", "gate-stages.mjs"]) { h.update(`\0${f}\0`); h.update(fs.readFileSync(new URL(`../${f}`, import.meta.url))); }
    gateCodeIdentityMemo = h.digest("hex").slice(0, 24);
  }
  return gateCodeIdentityMemo;
}

function directCargoBinOf(o) {
  const pk = o.platform === "win32" ? (Object.keys(o.env).find((k) => k.toUpperCase() === "PATH") ?? "Path") : "PATH";
  const d = directCargoPath({ env: { ...o.env, PATH: o.env[pk] }, exists: o.exists, platform: o.platform, gateWrappers: true });
  const names = o.platform === "win32" ? ["cargo.exe"] : ["cargo"];
  for (const dir of String(d.path ?? "").split(o.platform === "win32" ? ";" : ":").filter(Boolean)) for (const n of names) { const c = path.join(dir, n); if (o.exists(c)) return c; }
  return null;
}

const REMOVED_GATE_STAGES = new Set(["dev", "qualify", "test", "render", "release"]);
function removedStageRefusalMessage(stage) {
  return `rightkit-gate: --to ${stage} is no longer supported at the gate door: the gate ends at check -> compile -> package. Install, QA, dev, render, and publish/upload run outside the gate via right-release without holding any snapshot lock or invoking the broker.`;
}
function recordStageOutcome(receipt, stage, entry) {
  if (!entry.ok && receipt.stages[stage]?.ok === true) {
    receipt.stages[stage] = { ...receipt.stages[stage], lastFailure: entry };
    return;
  }
  receipt.stages[stage] = entry;
}

const USAGE = `usage: rightkit-gate --to check|compile|package [--platform mac|win|ios|android] [--receipt-in <file>] [--receipt-out <file>] | rightkit-gate --to check|compile|package --unit npm:@rightkit/<name>|cargo:rightkit-<name> [--receipt-out <file>] | rightkit-gate --to tool --unit cargo:rightkit-qa|cargo:rightkit-credentials [--no-broker <exception-id>] [--receipt-out <file>] [--commit <rev>] (builds the unit's release binary from the commit and enrols it: cargo:rightkit-qa as the managed rightkit-qa runner, cargo:rightkit-credentials as the managed OS credential provider updater signing runs; Mac and Windows) | rightkit-gate --to check|compile|package --changed [--base <ref>] [--receipt-dir <absolute dir>] | rightkit-gate --to check|compile|package --units-file <json {"units":[<selector>,...]} written for this run> [--receipt-dir <absolute dir>] | rightkit-gate --to check|compile|package --all-units-exception <id> (RightKit only: its unit is named on every run, or every unit by Adrian's entry in ci/all-units-exceptions.json of the commit) | rightkit-gate --to check|compile|package [--unit <selector>] --no-broker <exception-id> (Mac and Dell only; Adrian's recorded exception in .rightkit/broker-exceptions.json of the commit) | rightkit-gate --to check|compile|package --route [--platform mac|win|ios|android] [--commit <rev>] | rightkit-gate stage --platform mac|win [--tier patch|update] | rightkit-gate [--base <ref>] [--plan] | rightkit-gate install-hook | rightkit-gate env-digest | rightkit-gate snapshot [--commit <rev>] [--verify [--env <sha256>]] [--json] | rightkit-gate live-scans --repo <root> | rightkit-gate clippy [<cargo clippy args>] | rightkit-gate env-digest [--snapshot <dir> --commit <sha>] | rightkit-gate check [--repo <dir>] [--commit <rev> | --worktree] [--rule-tier compile|release] [--only <rule,...>] [--list] [--print-baseline] [--baseline <file>] | rightkit-gate check --commit <sha> --full-a --snapshot <dir> | --version`;
const STAGE_NATIVE_HOST = Object.freeze({ mac: "darwin", ios: "darwin", win: "win32" });

export function parseWorkspaceGlobs(source) {
  const out = []; let inPackages = false;
  for (const raw of String(source).split(/\r?\n/)) {
    const line = raw.replace(/\s+#.*$/, "");
    const flow = /^packages\s*:\s*\[(.*)\]\s*$/.exec(line);
    if (flow) { for (const item of flow[1].split(",")) { const v = item.trim().replace(/^["']|["']$/g, ""); if (v) out.push(v); } inPackages = false; continue; }
    if (/^packages\s*:/.test(line)) { inPackages = true; continue; }
    if (/^[^\s#-]/.test(line)) { inPackages = false; continue; }
    if (!inPackages) continue;
    const m = /^\s*-\s*(?:"([^"]*)"|'([^']*)'|(\S+))\s*$/.exec(line);
    if (m) out.push(m[1] ?? m[2] ?? m[3]);
  }
  return out;
}

export function globToRegExp(glob) {
  const g = posix(glob).replace(/^\.\//, "").replace(/\/+$/, "");
  let re = "";
  for (let i = 0; i < g.length;) {
    if (g.startsWith("**/", i)) { re += "(?:.+/)?"; i += 3; }
    else if (g.startsWith("**", i)) { re += ".*"; i += 2; }
    else if (g[i] === "*") { re += "[^/]*"; i += 1; }
    else { re += g[i].replace(/[.+?^${}()|[\]\\]/g, "\\$&"); i += 1; }
  }
  return new RegExp(`^${re}$`);
}

const unitName = (pkgName, dir) => {
  const n = String(pkgName ?? "").replace(/^@/, "").replace(/\//g, "-");
  return SAFE_NAME.test(n) ? n : dir === "." ? "root" : dir.replace(/\//g, "-");
};

const PNPM_ROOT_MAX_DEPTH = 6;
const PNPM_ROOT_MAX_COUNT = 64;

const trackedNamed = (tracked, name) => tracked(name).map(posix).filter((p) => path.posix.basename(p) === name);

export function discoverPnpmRoots({ root, tracked, exists }) {
  const manifestDirs = new Set(trackedNamed(tracked, "package.json").map((p) => path.posix.dirname(p)));
  const roots = new Set();
  if (exists(path.join(root, "pnpm-workspace.yaml")) || exists(path.join(root, "package.json"))) roots.add(".");
  for (const file of [...trackedNamed(tracked, "pnpm-lock.yaml"), ...trackedNamed(tracked, "pnpm-workspace.yaml")]) {
    const dir = path.posix.dirname(file);
    const parts = dir.split("/");
    if (dir === "." || parts.includes("node_modules") || parts.length > PNPM_ROOT_MAX_DEPTH || !manifestDirs.has(dir)) continue;
    roots.add(dir);
  }
  if (roots.size > PNPM_ROOT_MAX_COUNT) throw new Error(`${roots.size} pnpm roots (the gate covers at most ${PNPM_ROOT_MAX_COUNT}, and covering some would hide the rest)`);
  return [...roots].sort();
}

export function discoverNpmUnits({ root, tracked, readFile, exists }) {
  const roots = discoverPnpmRoots({ root, tracked, exists });
  const manifestDirs = [...new Set(trackedNamed(tracked, "package.json").map((p) => path.posix.dirname(p)))];
  const within = (rootDir, dir) => (rootDir === "." ? dir : dir === rootDir ? "." : dir.startsWith(`${rootDir}/`) ? dir.slice(rootDir.length + 1) : null);
  const joined = (rootDir, rel) => (rootDir === "." ? rel : rel === "." ? rootDir : `${rootDir}/${rel}`);
  const ownerOf = (dir) => roots.reduce((best, r) => (within(r, dir) !== null && (best === null || r.length > best.length) ? r : best), null);
  const found = new Map();
  for (const rootDir of roots) {
    let dirs;
    const workspaceFile = path.join(root, joined(rootDir, "pnpm-workspace.yaml"));
    if (exists(workspaceFile)) {
      const globs = parseWorkspaceGlobs(readFile(workspaceFile));
      const inc = globs.filter((g) => !g.startsWith("!")).map(globToRegExp);
      const exc = globs.filter((g) => g.startsWith("!")).map((g) => globToRegExp(g.slice(1)));
      const positive = globs.filter((g) => !g.startsWith("!"));
      const rootDeclared = positive.length === 0 || positive.some((g) => g === "." || g === "./");
      dirs = manifestDirs.map((d) => within(rootDir, d)).filter((rel) => rel !== null && (rel === "." ? rootDeclared : inc.some((r) => r.test(rel))) && !exc.some((r) => r.test(rel))).map((rel) => joined(rootDir, rel));
    } else dirs = exists(path.join(root, joined(rootDir, "package.json"))) ? [rootDir] : [];
    for (const dir of dirs) if (ownerOf(dir) === rootDir) found.set(dir, rootDir);
  }
  const rows = [...found.keys()].sort().map((dir) => {
    let manifest;
    try { manifest = JSON.parse(readFile(path.join(root, dir, "package.json")).replace(/^﻿/, "")); } catch (e) { throw new Error(`${dir}/package.json: ${e.message}`); }
    const rootDir = found.get(dir);
    return { dir, root: rootDir, name: rootDir === "." ? unitName(manifest.name, dir) : dir.replace(/\//g, "-") };
  });
  const count = new Map();
  for (const r of rows) count.set(r.name, (count.get(r.name) ?? 0) + 1);
  const named = rows.map((r) => ({ ...r, name: count.get(r.name) > 1 && r.root === "." ? unitName("", r.dir === "." ? "root" : r.dir) : r.name }));
  const taken = new Set();
  for (const r of named) {
    if (taken.has(r.name)) throw new Error(`two npm units are named ${r.name} (${r.dir}); rename one of the packages`);
    taken.add(r.name);
  }
  return named.map((r) => ({ name: r.name, dir: r.dir, ...(r.root === "." ? {} : { root: r.root }) }));
}

const dirOfManifest = (m) => path.posix.dirname(m);
const byDepthThenName = (a, b) => dirOfManifest(a).split("/").length - dirOfManifest(b).split("/").length || (a < b ? -1 : 1);

function workspaceMetadata({ root, spawn, cargoCommand, dir, realpath }) {
  const r = spawn(cargoCommand[0], [...cargoCommand.slice(1), ...metadataArgs()], { cwd: path.join(root, dir) });
  if (failed(r)) throw new Error(`cargo metadata failed: ${why(r) || `exit ${r?.status}`}${dir === "." ? "" : ` (in ${dir})`}`);
  let meta;
  try { meta = JSON.parse(text(r)); } catch (e) { throw new Error(`cargo metadata output is not JSON: ${e.message}${dir === "." ? "" : ` (in ${dir})`}`); }
  const real = (p) => { try { return realpath(p); } catch { return path.resolve(p); } };
  const rootReal = real(root);
  const rel = (abs) => posix(path.relative(rootReal, real(abs))) || ".";
  const cargoDir = rel(meta.workspace_root);
  if (cargoDir === ".." || cargoDir.startsWith("../")) throw new Error(`the Cargo workspace root ${meta.workspace_root} is outside the repository`);
  const members = (meta.packages ?? []).map((p) => {
    const pkgDir = rel(path.dirname(p.manifest_path));
    if (pkgDir === ".." || pkgDir.startsWith("../")) throw new Error(`workspace member ${p.name} lives outside the repository (${pkgDir})`);
    const kinds = (t) => (Array.isArray(t.kind) ? t.kind : []);
    const bins = (p.targets ?? []).filter((t) => kinds(t).includes("bin") && !(t["required-features"] ?? t.required_features ?? []).length).map((t) => t.name).sort();
    const testLinksBins = (p.targets ?? []).some((t) => kinds(t).includes("test") && t.test !== false && !(t["required-features"] ?? t.required_features ?? []).length);
    return { name: p.name, dir: pkgDir, manifest: pkgDir === "." ? "Cargo.toml" : `${pkgDir}/Cargo.toml`, publish: !(Array.isArray(p.publish) && p.publish.length === 0), bins, testLinksBins };
  }).sort((a, b) => (a.name < b.name ? -1 : 1));
  return { cargoDir, members };
}

export function gateTmpRoot({ env = process.env, platform = process.platform, exists = fs.existsSync, policy = null } = {}) {
  try {
    const roots = scratchRoots(policy ?? readDiskPolicy(), { platform, env });
    const found = roots.find((root) => exists(root));
    if (found) return found;
  } catch {  }
  return os.tmpdir();
}

export const PNPM_PROBE_TIMEOUT_MS = 60_000;
export const PNPM_PIN_REFUSAL = "RK_PNPM_VERSION_MISMATCH";
export const TOOL_CACHE_DIRS = new Set([".vite", ".vite-temp", ".vitest-cache", ".cache"]);
export { installStateBytes };
export const INSTALL_STATE_NOT_COVERED = new Set([".pnpm-task-run-state-v1"]);
const nodeModulesDirs = (root, files) => [...new Set(files.filter((f) => /(^|\/)package\.json$/.test(f)).map((f) => path.join(path.dirname(path.join(root, f)), "node_modules")))].sort();
function isLink(p) { try { return fs.lstatSync(p).isSymbolicLink(); } catch { return false; } }

export function orphanedPnpmStores({ root, files }) {
  const ws = path.join(root, "pnpm-workspace.yaml");
  if (!fs.existsSync(ws) || !fs.existsSync(path.join(root, "node_modules", ".pnpm"))) return [];
  const globs = parseWorkspaceGlobs(fs.readFileSync(ws, "utf8"));
  const include = globs.filter((g) => !g.startsWith("!")).map(globToRegExp);
  const exclude = globs.filter((g) => g.startsWith("!")).map((g) => globToRegExp(g.slice(1)));
  return nodeModulesDirs(root, files).filter((nm) => {
    const pkg = path.dirname(nm); const rel = path.relative(root, pkg).split(path.sep).join("/");
    if (!rel || !include.some((re) => re.test(rel)) || exclude.some((re) => re.test(rel))) return false;
    return fs.existsSync(path.join(nm, ".pnpm")) && !fs.existsSync(path.join(pkg, "pnpm-lock.yaml"));
  }).map((nm) => path.relative(root, path.join(nm, ".pnpm")).split(path.sep).join("/"));
}

export const CACHE_NON_CODE = [/(^|\/)node_modules\/\.vite\/vitest\/([0-9a-f]{40}\/)?results\.json$/];
export function toolCacheManifest({ root, files }) {
  const out = new Map();
  const walk = (dir) => {
    let entries; try { entries = fs.readdirSync(dir, { withFileTypes: true }); } catch (error) { if (error?.code === "ENOENT") return; throw new Error(`cannot list the tool cache ${path.relative(root, dir)} (${error?.code ?? error?.message})`); }
    for (const e of entries) {
      const p = path.join(dir, e.name); const rel = path.relative(root, p).split(path.sep).join("/");
      if (e.isDirectory()) walk(p);
      else if (e.isSymbolicLink()) out.set(rel, `link:${fs.readlinkSync(p)}`);
      else if (e.isFile()) { try { out.set(rel, createHash("sha256").update(fs.readFileSync(p)).digest("hex")); } catch (error) { if (error?.code !== "ENOENT") throw new Error(`cannot read the tool cache file ${rel} (${error?.code ?? error?.message})`); } }
    }
  };
  for (const d of nodeModulesDirs(root, files)) for (const name of TOOL_CACHE_DIRS) walk(path.join(d, name));
  return out;
}
export function toolCacheDrift(before, after) {
  const changed = []; const added = [];
  for (const [p, h] of before) if (!CACHE_NON_CODE.some((re) => re.test(p)) && after.get(p) !== h) changed.push(p);
  for (const p of after.keys()) if (!before.has(p)) added.push(p);
  return { changed: changed.sort(), added: added.sort() };
}

export function installedDependencyDigest({ root, files, includeCaches = true }) {
  void includeCaches;
  return installIdentity(root, nodeModulesDirs(root, files));
}

export function classAEnvironmentDigest({ root, files, spawn = defaultSpawn, includeCaches = true, gatePackage = path.resolve(path.dirname(fileURLToPath(import.meta.url)), ".."), onRowEnvironment }) {
  const fileDigest = (f, { optional = false } = {}) => { try { return createHash("sha256").update(fs.readFileSync(f)).digest("hex"); } catch (error) { if (optional && (error?.code === "ENOENT" || error?.code === "ENOTDIR")) return "absent"; throw new Error(`cannot read ${f} for the class A environment (${error?.code ?? error?.message})`); } };
  const gatePkg = gatePackage;
  const walkGate = (dir) => fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.name === "node_modules" || e.name.startsWith(".") ? [] : e.isDirectory() ? walkGate(path.join(dir, e.name)) : [path.join(dir, e.name)]));
  const releaseOnly = (rel) => /\.(?:mjs|cjs|js|ts)$/.test(rel) || /\.md$/i.test(rel) || /(^|\/)(?:package\.json|rightkit-versions\.json)$/.test(rel) || /\.test\.(?:mjs|js)$/.test(rel);
  const gateFiles = [`class-a-key-schema:${CLASS_A_KEY_SCHEMA}`, ...walkGate(gatePkg).sort().map((f) => path.relative(gatePkg, f)).filter((rel) => !releaseOnly(rel)).map((rel) => `${rel}:${fileDigest(path.join(gatePkg, rel))}`)];
  const pnpmVersion = pnpmVersionAnswer({ cwd: root, env: process.env, remember: spawn === defaultSpawn, run: () => {
    const r = spawn("pnpm", ["--version"], { cwd: root, boundedMs: PNPM_PROBE_TIMEOUT_MS });
    if (r?.timedOut) throw new Error(`cannot identify pnpm for the class A environment (pnpm --version timed out after ${PNPM_PROBE_TIMEOUT_MS} ms; run it once in ${root} so pnpm can switch to the packageManager version)`);
    if (failed(r) || !text(r).trim()) throw new Error(`cannot identify pnpm for the class A environment (${r?.error ? `could not run pnpm: ${r.error.code ?? r.error.message}` : why(r)})`);
    return text(r).trim();
  } });
  const installState =files.filter((f) => /(^|\/)package\.json$/.test(f)).map((f) => path.join(path.dirname(path.join(root, f)), "node_modules", ".modules.yaml")).map((m) => { let d; try { d = createHash("sha256").update(installStateBytes(".modules.yaml", fs.readFileSync(m))).digest("hex"); } catch (error) { d = fileDigest(m, { optional: true }); } return `${path.relative(root, m)}:${d}`; });
  const installed = installedDependencyDigest({ root, files, includeCaches });
  const bind = (gateInputs) => createHash("sha256").update([`node ${process.version}`, `pnpm ${pnpmVersion}`, `platform ${process.platform}-${process.arch}`, ...gateInputs, ...installState, `installed ${installed}`].join("\n")).digest("hex");
  // A row that runs pnpm or repository code reads none of these: cargo-deny's default policy, and the acceptance and admission pins only the
  // gate's own acceptance code reads. Binding them made a gate build that changed only its acceptance pins miss pnpm-lockfile and pnpm-audit
  // on an unchanged commit (Dell 2026-12-02, Pulse 802352a85, candidates ef9dc49c -> 0f20b5d9; SSOT fix-list item 13, AA21).
  const notReadByRows = /^(?:deny-default\.toml|app-acceptance\.json|contract-nn\.json):/;
  if (onRowEnvironment) onRowEnvironment(bind(gateFiles.filter((entry) => !notReadByRows.test(entry))));
  return bind(gateFiles);
}

export function pnpmPinOf(packageJsonText) {
  let pm; try { pm = JSON.parse(packageJsonText)?.packageManager; } catch { return null; }
  const m = typeof pm === "string" ? /^pnpm@(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)(?:\+.*)?$/.exec(pm.trim()) : null;
  return m ? m[1] : null;
}

export function pnpmPinProblem({ root, files, spawn = defaultSpawn, readFile = (f) => fs.readFileSync(f, "utf8"), neutralCwd = os.tmpdir(), fixtures = [], platform = process.platform }) {
  const fixtureDirs = fixtures.map((d) => String(d).replace(/\\/g, "/").replace(/\/+$/, "")).filter(Boolean);
  const underFixture = (f) => fixtureDirs.some((d) => f === d || f.startsWith(`${d}/`));
  const pins = new Map();
  for (const f of files.filter((x) => /(^|\/)package\.json$/.test(x) && !underFixture(x))) {
    let pin = null; try { pin = pnpmPinOf(readFile(path.join(root, f))); } catch { pin = null; }
    if (pin) pins.set(f, pin);
  }
  if (!pins.size) return null;
  let r = null;
  const onPath = pnpmVersionAnswer({ cwd: neutralCwd, env: process.env, remember: spawn === defaultSpawn, run: () => { r = spawn("pnpm", ["--version"], { cwd: neutralCwd, boundedMs: PNPM_PROBE_TIMEOUT_MS }); return failed(r) ? "" : text(r).trim(); } }) ?? "";
  const fix = (pin) => `install the pinned pnpm as the pnpm on PATH (for example \`pnpm self-update ${pin}\`), or make the repository's own pin resolvable (corepack enable, network access to the pnpm release), and run again`;
  const bad = [...pins].filter(([, pin]) => pin !== onPath);
  if (!bad.length) return null;
  if (platform !== "win32") {
    const probed = new Map(); const unresolved = [];
    for (const [file, pin] of bad) {
      if (!probed.has(pin)) {
        const dir = path.join(root, path.dirname(file));
        const pr = spawn("pnpm", ["--version"], { cwd: dir, boundedMs: PNPM_PROBE_TIMEOUT_MS });
        probed.set(pin, failed(pr) ? null : text(pr).trim());
      }
      if (probed.get(pin) !== pin) unresolved.push([file, pin]);
    }
    if (!unresolved.length) return null;
    const [file, pin] = unresolved[0];
    const got = probed.get(pin);
    return { code: PNPM_PIN_REFUSAL, message: `${PNPM_PIN_REFUSAL}: ${file} pins packageManager pnpm@${pin} and the pnpm on PATH is ${onPath || "unreadable"}; running pnpm inside ${path.dirname(file)} to resolve the pin ${got ? `printed ${got}` : "failed"}${unresolved.length > 1 ? ` (${unresolved.length} package.json files differ)` : ""}; ${fix(pin)}` };
  }
  if (!onPath) { const [, pin] = bad[0]; return { code: PNPM_PIN_REFUSAL, message: `${PNPM_PIN_REFUSAL}: cannot read the version of the pnpm on PATH (${r?.error ? r.error.code ?? r.error.message : why(r)}); ${fix(pin)}` }; }
  const [file, pin] = bad[0];
  return { code: PNPM_PIN_REFUSAL, message: `${PNPM_PIN_REFUSAL}: the pnpm on PATH is ${onPath} but ${file} pins packageManager pnpm@${pin}${bad.length > 1 ? ` (${bad.length} package.json files differ)` : ""}; a different pnpm relaunches the pinned one through a shell, which class A refuses (RK_CLASS_A_COMPILE_LAUNCH); ${fix(pin)}` };
}

export function pathspecBatches(paths, limit = 8000) {
  const batches = []; let current = []; let size = 0;
  for (const p of paths) {
    if (current.length && size + p.length + 1 > limit) { batches.push(current); current = []; size = 0; }
    current.push(p); size += p.length + 1;
  }
  if (current.length) batches.push(current);
  return batches;
}

export function discoverRustUnits({ root, spawn, cargoCommand, tracked, readFile, realpath = fs.realpathSync }) {
  const manifests = tracked("Cargo.toml");
  if (!manifests.length) return { present: false, units: [], cargoDir: ".", uncovered: [] };
  const roots = [];
  for (const m of [...manifests].sort(byDepthThenName)) {
    const d = dirOfManifest(m);
    if (!roots.some((r) => r === "." || d === r || d.startsWith(`${r}/`))) roots.push(d);
  }
  if (roots.length > 1) throw new Error(`more than one Cargo workspace (${roots.join(", ")}); discoverRustUnits covers one, so none is partly covered (rightkit-gate uses discoverRustWorkspaces)`);
  const { cargoDir, members } = workspaceMetadata({ root, spawn, cargoCommand, dir: roots[0], realpath });
  const units = members.map(({ name, dir, publish }) => ({ name, dir, publish }));
  const covered = new Set(members.map((m) => m.manifest));
  const uncovered = manifests.filter((m) => !covered.has(m) && /^\s*\[package\]/m.test(readFile(path.join(root, m))));
  return { present: true, units, cargoDir, uncovered };
}

export const rustUnitName = (cargoDir, crate) => (cargoDir === "." || cargoDir === `crates/${crate}` ? crate : `${cargoDir}:${crate}`);

export function vendorOwners(units, readManifest) {
  const owners = {};
  for (const u of units) {
    let manifest = null;
    try { manifest = readManifest(u); } catch { manifest = null; }
    for (const m of String(manifest ?? "").matchAll(/["'](?:\.\.\/)+vendor\/([A-Za-z0-9_.@+-]+)\/?["']/g)) {
      const list = (owners[`vendor/${m[1]}`] ??= []);
      if (!list.includes(u.name)) list.push(u.name);
    }
  }
  return owners;
}

export function manifestTables(text) {
  const tables = new Map(); let current = "preamble"; let body = [];
  const flush = () => { tables.set(current, (tables.get(current) ?? "") + body.join("\n").trim()); body = []; };
  for (const line of String(text ?? "").replace(/\r\n/g, "\n").split("\n")) {
    const header = /^\s*\[\[?([^\]]+)\]\]?\s*(#.*)?$/.exec(line);
    if (header) { flush(); current = header[1].trim(); continue; }
    body.push(line);
  }
  flush();
  return tables;
}

export function tomlValue(tables, table, key) {
  const esc = (x) => x.replace(/[.*+?^${}()|[\]\\-]/g, "\\$&");
  const own = tables.get(table) ?? "";
  const inTable = new RegExp(`^[ \\t]*${esc(key)}[ \\t]*=[ \\t]*`, "m").exec(own);
  if (inTable) return own.slice(inTable.index + inTable[0].length);
  const root = tables.get("preamble") ?? "";
  const dotted = new RegExp(`^[ \\t]*${esc(table)}\\.${esc(key)}[ \\t]*=[ \\t]*`, "m").exec(root);
  return dotted ? root.slice(dotted.index + dotted[0].length) : null;
}

export const hasTomlTable = (tables, name) => tables.has(name) || [...tables.keys()].some((k) => k.startsWith(`${name}.`)) || new RegExp(`^[ \\t]*${name.replace(/\W/g, "\\$&")}\\.`, "m").test(tables.get("preamble") ?? "");

export function tomlString(value) {
  const m = /^(?:"((?:[^"\\\n]|\\.)*)"|'([^'\n]*)')/.exec(String(value ?? ""));
  return m ? (m[1] !== undefined ? m[1].replace(/\\(.)/g, "$1") : m[2]) : null;
}

export function tomlStrings(value) {
  const s = String(value ?? "");
  if (s[0] !== "[") return [];
  const out = [];
  for (let i = 1; i < s.length;) {
    const c = s[i];
    if (c === "]") break;
    if (c === "#") { while (i < s.length && s[i] !== "\n") i += 1; continue; }
    if (c === '"' || c === "'") {
      let j = i + 1; let v = "";
      while (j < s.length && s[j] !== c && s[j] !== "\n") { if (c === '"' && s[j] === "\\" && j + 1 < s.length) { v += s[j + 1]; j += 2; } else { v += s[j]; j += 1; } }
      out.push(v); i = j + 1; continue;
    }
    i += 1;
  }
  return out;
}

export function workspaceExcludes(readFile, root, cargoDir) {
  let text;
  try { text = readFile(path.join(root, cargoDir === "." ? "Cargo.toml" : `${cargoDir}/Cargo.toml`)); } catch { return []; }
  return tomlStrings(tomlValue(manifestTables(text), "workspace", "exclude")).map((d) => posix(d).replace(/\/+$/, "")).map((d) => (cargoDir === "." ? d : `${cargoDir}/${d}`));
}

const LOCK_REFLECTED_TABLE = /^patch\..+$/;
const WORKSPACE_MEMBERSHIP_KEYS = /^\s*(members|exclude|default-members)\s*=\s*\[[\s\S]*?\]\s*(#.*)?$/gm;
const versionNeutral = (t) => String(t ?? "").replace(/(\bversion\s*=\s*)"[^"]*"/g, '$1"*"').replace(/^(\s*[\w.-]+\s*=\s*)"[^"]*"/gm, '$1"*"');

export function manifestChangeIsLockReflected(before, after) {
  if (typeof before !== "string" || typeof after !== "string" || before === after) return false;
  const a = manifestTables(before); const b = manifestTables(after);
  const text = (t) => String(t ?? "").split("\n").filter((l) => !/^\s*(#.*)?$/.test(l)).join("\n");
  const strip = (t) => text(t).replace(WORKSPACE_MEMBERSHIP_KEYS, "").trim();
  for (const name of new Set([...a.keys(), ...b.keys()])) {
    if (text(a.get(name)) === text(b.get(name))) continue;
    if (LOCK_REFLECTED_TABLE.test(name)) continue;
    if (name === "workspace" && strip(a.get(name)) === strip(b.get(name))) continue;
    if (name === "workspace.dependencies" && versionNeutral(text(a.get(name))) === versionNeutral(text(b.get(name)))) continue;
    return false;
  }
  return true;
}

export function discoverRustWorkspaces({ root, spawn, cargoCommand, tracked, untracked = () => [], realpath = fs.realpathSync, fixtures = [], readFile = (f) => fs.readFileSync(f, "utf8"), metadata = null }) {
  const manifests = tracked("Cargo.toml");
  const trackedSet = new Set(manifests);
  const locks = new Set(tracked("Cargo.lock"));
  const skipped = [];
  for (const m of untracked()) if (!trackedSet.has(m)) skipped.push({ manifest: m, why: "untracked (not committed, so not part of the gated commit)" });
  if (!manifests.length) return { present: false, workspaces: [], units: [], cargoDir: ".", skipped };
  const fixtureDirs = fixtures.map((d) => posix(String(d)).replace(/\/+$/, "")).filter(Boolean);
  const underFixture = (dir) => fixtureDirs.find((f) => dir === f || dir.startsWith(`${f}/`));
  const workspaces = []; const covered = new Set();
  for (const m of [...manifests].sort(byDepthThenName)) {
    if (covered.has(m)) continue;
    const dir = dirOfManifest(m);
    const parent = workspaces.find((w) => w.cargoDir === "." || dir === w.cargoDir || dir.startsWith(`${w.cargoDir}/`));
    const fixture = underFixture(dir);
    if (fixture) { skipped.push({ manifest: m, why: `under the fixture directory ${fixture} (ci/gate.config.json fixtures); gated through the consumer rows of the crate it exercises` }); continue; }
    if (parent) {
      const excluded = workspaceExcludes(readFile, root, parent.cargoDir).find((x) => dir === x || dir.startsWith(`${x}/`));
      if (excluded) { skipped.push({ manifest: m, why: `excluded from the Cargo workspace ${parent.cargoDir} by its manifest (${excluded}); it compiles only inside that workspace's lock closure, which gates it` }); continue; }
      if (!locks.has(`${dir}/Cargo.lock`)) { skipped.push({ manifest: m, why: `below the Cargo workspace ${parent.cargoDir} with no committed Cargo.lock, so its build is not reproducible; gated through the consumer rows of the crate it exercises` }); continue; }
    }
    let found;
    try { found = metadata ? metadata(dir) : workspaceMetadata({ root, spawn, cargoCommand, dir, realpath }); } catch (e) {
      if (!parent) throw e;
      skipped.push({ manifest: m, why: `below the Cargo workspace ${parent.cargoDir} but not one of its members, and cargo refuses it on its own (${String(e.message).replace(/^cargo metadata failed: /, "").replace(/ \(in [^)]*\)$/, "")})` });
      continue;
    }
    if (workspaces.some((w) => w.cargoDir === found.cargoDir)) { covered.add(m); continue; }
    const units = [];
    covered.add(found.cargoDir === "." ? "Cargo.toml" : `${found.cargoDir}/Cargo.toml`);
    for (const member of found.members) {
      covered.add(member.manifest);
      if (!trackedSet.has(member.manifest)) { skipped.push({ manifest: member.manifest, why: "a workspace member that is untracked or ignored, so it is not part of the gated commit" }); continue; }
      units.push({ name: rustUnitName(found.cargoDir, member.name), crate: member.name, dir: member.dir, publish: member.publish, cargoDir: found.cargoDir, bins: member.bins ?? [], testLinksBins: member.testLinksBins === true });
    }
    workspaces.push({ cargoDir: found.cargoDir, units });
  }
  workspaces.sort((a, b) => (a.cargoDir === "." ? -1 : b.cargoDir === "." ? 1 : a.cargoDir < b.cargoDir ? -1 : 1));
  const units = workspaces.flatMap((w) => w.units);
  const names = new Map();
  for (const u of units) { if (names.has(u.name)) throw new Error(`two Cargo workspaces both define the unit ${u.name}`); names.set(u.name, true); }
  return { present: true, workspaces, units, cargoDir: workspaces[0]?.cargoDir ?? ".", skipped };
}

export function parsePushLines(stdin) {
  const lines = []; const malformed = [];
  String(stdin ?? "").split("\n").forEach((raw, index) => {
    const line = raw.replace(/\r$/, "");
    if (line === "") return;
    const f = line.split(" ");
    if (f.length !== 4 || f.some((x) => x === "")) { malformed.push({ number: index + 1, line }); return; }
    lines.push({ localRef: f[0], localSha: f[1], remoteRef: f[2], remoteSha: f[3] });
  });
  return { lines, malformed };
}

export function lockScope({ changed, cargoDir = ".", unitNames, showBase, readLock, readManifest = null }) {
  if (ancestorConfigChanged(cargoDir, changed)) return null;
  const rel = (f) => (cargoDir === "." ? f : f.startsWith(`${cargoDir}/`) ? f.slice(cargoDir.length + 1) : null);
  const wide = changed.map((f) => [f, rel(f)]).filter(([, r]) => r !== null && WORKSPACE_RUST_FILE.test(r));
  if (!wide.length || wide.some(([, r]) => r !== "Cargo.lock" && r !== "Cargo.toml" && !r.startsWith("vendor/"))) return null;
  const inWs = (f) => (cargoDir === "." ? f : `${cargoDir}/${f}`);
  if (wide.some(([, r]) => r === "Cargo.toml")) {
    if (typeof readManifest !== "function") return null;
    let after;
    try { after = readManifest(); } catch { return null; }
    if (!manifestChangeIsLockReflected(showBase(inWs("Cargo.toml")), after)) return null;
  }
  const before = showBase(inWs("Cargo.lock"));
  if (before === null) return null;
  let nextText;
  try { nextText = readLock(); } catch { return null; }
  const next = parseLock(nextText);
  const touched = changedLockNames(parseLock(before), next);
  for (const [, r] of wide) if (r.startsWith("vendor/")) touched.add(r.split("/")[1]);
  const memo = new Map(); const scope = new Set();
  for (const [name] of next) {
    if (!unitNames.has(name)) continue;
    if (touched.has(name) || [...touched].some((t) => reach(next, name, memo).has(t))) scope.add(name);
  }
  return scope;
}

const SHARED_RUST_INPUTS = ["Cargo.lock", "Cargo.toml", "rust-toolchain", "rust-toolchain.toml", ".cargo", "deny.toml", "clippy.toml", ".clippy.toml", "rustfmt.toml", ".rustfmt.toml", "vendor"];
const GATE_CONFIG = "ci/gate.config.json";
export function cargoManifestsOfWorkspace({ dir, all, readBlob }) {
  const parseToml = loadTomlParse();
  const isManifest = (f) => /(^|\/)Cargo\.toml$/.test(f);
  const present = new Set(all.filter(isManifest));
  const every = [...present].sort();
  const isTable = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
  const docOf = (f) => { try { const t = readBlob(f); return typeof t === "string" ? parseToml(t) : null; } catch (e) { rethrowIfTomlLoadError(e); return null; } };
  const inRepo = (p) => { const n = path.posix.normalize(p); return n.startsWith("..") ? null : n === "." ? "" : n; };
  const join = (base, rel) => inRepo(path.posix.join(base === "." ? "" : base, rel));
  const dirs = dir === "." ? ["."] : dir.split("/").map((_, i, parts) => parts.slice(0, i + 1).join("/")).concat(".");
  for (const d of dirs) for (const name of [".cargo/config.toml", ".cargo/config"]) {
    const p = d === "." ? name : `${d}/${name}`;
    if (!all.includes(p)) continue;
    const doc = docOf(p);
    if (doc === null || doc.paths !== undefined || doc.patch !== undefined) return every;
  }
  const out = new Set([...present].filter((f) => dir === "." || f.startsWith(`${dir}/`))); const queue = [...out];
  const add = (m) => { if (m !== null && present.has(m) && !out.has(m)) { out.add(m); queue.push(m); } };
  const rootOf = (m, doc) => {
    const base = path.posix.dirname(m);
    if (isTable(doc.workspace)) return m;
    if (isTable(doc.package) && doc.package.workspace !== undefined) return typeof doc.package.workspace === "string" ? join(base, `${doc.package.workspace}/Cargo.toml`) : undefined;
    for (let d = base; d !== "." && d !== ""; d = path.posix.dirname(d)) {
      const up = path.posix.dirname(d) === "." ? "Cargo.toml" : `${path.posix.dirname(d)}/Cargo.toml`;
      if (!present.has(up)) continue;
      const parent = docOf(up); if (parent === null) return undefined;
      if (isTable(parent.workspace)) return up;
    }
    return null;
  };
  while (queue.length) {
    const m = queue.pop(); const doc = docOf(m);
    if (doc === null) return every;
    const base = path.posix.dirname(m);
    const tables = [doc.dependencies, doc["dev-dependencies"], doc["build-dependencies"], doc.dev_dependencies, doc.build_dependencies, doc.replace,
      ...(isTable(doc.target) ? Object.values(doc.target).flatMap((t) => (isTable(t) ? [t.dependencies, t["dev-dependencies"], t["build-dependencies"], t.dev_dependencies, t.build_dependencies] : [null])) : []),
      ...(isTable(doc.workspace) ? [doc.workspace.dependencies] : []),
      ...(isTable(doc.patch) ? Object.values(doc.patch) : doc.patch === undefined ? [] : [null])];
    let inherits = false;
    for (const t of tables) {
      if (t === undefined) continue;
      if (!isTable(t)) return every;
      for (const spec of Object.values(t)) {
        if (!isTable(spec)) continue;
        if (spec.path !== undefined) { if (typeof spec.path !== "string" || spec.path.includes("\\")) return every; add(join(base, `${spec.path}/Cargo.toml`)); }
        if (spec.workspace === true) inherits = true;
      }
    }
    const inheritsAnywhere = (v, depth = 0) => isTable(v) && depth < 8 && (v.workspace === true || Object.entries(v).some(([k, x]) => !(depth === 0 && k === "workspace") && inheritsAnywhere(x, depth + 1)));
    if (inherits || inheritsAnywhere(doc)) {
      const root = rootOf(m, doc);
      if (root === undefined || root === null) return every;
      add(root);
    }
    if (m === (dir === "." ? "Cargo.toml" : `${dir}/Cargo.toml`) && isTable(doc.workspace) && Array.isArray(doc.workspace.members) && doc.workspace.members.some((x) => typeof x !== "string" || join(base, x) === null || (dir !== "." && !`${join(base, x)}/`.startsWith(`${dir}/`)))) return every;
  }
  return [...out].sort();
}

const ANCESTOR_RUST_INPUTS = [".cargo", "rust-toolchain", "rust-toolchain.toml", "clippy.toml", ".clippy.toml", "rustfmt.toml", ".rustfmt.toml", "deny.toml"];

export function rustUnitOfScanId(id, known = null) {
  const parts = String(id).replace(/@[^@:]+$/, "").split(":");
  let rest;
  if (["clippy", "check", "check-features", "check-dependent", "doc"].includes(parts[0])) rest = parts.slice(1);
  else if (parts[0] === "test" && (parts[1] === "rust" || parts[1] === "rust-serial")) rest = parts.slice(2);
  else if (parts[0] === "publisher" && parts[1] === "cargo" && /^\d+$/.test(parts[parts.length - 1] ?? "")) rest = parts.slice(2, -1);
  else return null;
  if (!(known instanceof Set)) return rest[0] ?? null;
  for (let take = rest.length; take >= 1; take -= 1) { const name = rest.slice(0, take).join(":"); if (known.has(name)) return name; }
  return null;
}

const COMPILE_SCAN_PREFIXES = new Set(["clippy", "check", "check-features", "check-dependent", "doc"]);
const INCLUDE_MACRO = /\binclude(?:_str|_bytes)?\s*!\s*\(/g;
const STRING_BODY = String.raw`((?:[^"\\\n]|\\.)*)`;
const INCLUDE_LITERAL = new RegExp(String.raw`^\s*"` + STRING_BODY + String.raw`"\s*[,)]`);
const INCLUDE_MANIFEST = new RegExp(String.raw`^\s*concat!\s*\(\s*env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,\s*"` + STRING_BODY + String.raw`"\s*\)\s*[,)]`);
const INCLUDE_OUT_DIR = /^\s*concat!\s*\(\s*env!\s*\(\s*"OUT_DIR"\s*\)/;
const PARENT_PATH = /(?:[\w@.-]+[\\/])*\.\.(?:[\\/][\w@.-]*)+/g;
const BUILD_READS_FILES = /\b(?:fs::(?:read|read_to_string|read_dir|metadata|File)|File::open|OpenOptions|read_to_string|read_dir|walkdir|glob)\b/;
const BUILD_LEAVES_CRATE = /\.(?:parent|ancestors|pop)\s*\(|CARGO_WORKSPACE_DIR|workspace_root|current_dir/;
const RERUN_LITERAL = /cargo::?rerun-if-changed=([^"\\{}\n]+)/g;
const PATH_ATTRIBUTE = new RegExp(String.raw`#\s*!?\s*\[\s*path\s*=\s*"` + STRING_BODY + String.raw`"\s*\]`, "g");
const MOD_DECLARATION = /(?:^|[;{}\s\]])(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;/g;
export const EXTERNAL_INPUT_FILE_LIMIT = 10_000;

const within = (dir, p) => dir === "." || p === dir || p.startsWith(`${dir}/`);

const TEST_LEAVES_CRATE = /CARGO_WORKSPACE_DIR|workspace_root|(?<![A-Za-z0-9_])current_dir\s*\(|(?<![=!]=\s{0,4})(?<!\b(?:starts_with|ends_with|contains|strip_prefix|strip_suffix)\s{0,2}\(\s{0,4})"\.\.(?:[\\/]{1,2}\.\.)*(?:[\\/]{1,2})?"|CARGO_MANIFEST_DIR[^;\n]{0,120}\.(?:parent|ancestors)\s*\(/;

export function externalInputs({ dir, files, readBlob, exists, includeRuntimePaths = true, libOnly = false }) {
  const paths = new Set(); let unresolved = null; let leavesCrate = null;
  const stop = (why) => { unresolved ??= why; };
  const consider = (from, bases, rel) => {
    const raw = String(rel).replaceAll("\\", "/").replace(/^\/+/, "");
    if (!raw || /^[A-Za-z]:/.test(raw)) return;
    let escapes = 0;
    for (const base of bases) {
      const resolved = path.posix.normalize(path.posix.join(base, raw)).replace(/\/+$/, "");
      if (resolved === ".." || resolved.startsWith("../")) { escapes += 1; continue; }
      if (within(dir, resolved) || paths.has(resolved)) continue;
      if (resolved === "." || dir.startsWith(`${resolved}/`)) continue;
      if (exists(resolved)) { paths.add(resolved); if (resolved.endsWith(".rs")) enqueue(resolved, { external: true }); }
    }
    if (escapes === bases.length) stop(`${from}: ${JSON.stringify(rel)} leaves the repository`);
  };
  const seen = new Set(); const queue = [];
  const enqueue = (file, options = {}) => {
    if (seen.has(file)) return;
    if (seen.size >= EXTERNAL_INPUT_FILE_LIMIT) { stop(`more than ${EXTERNAL_INPUT_FILE_LIMIT} source files are reachable`); return; }
    seen.add(file); queue.push([file, options]);
  };
  const scan = (file, { build = false, external = false } = {}) => {
    let text;
    try { text = readBlob(file); } catch (e) { stop(`${file}: unreadable (${e.message})`); return; }
    if (typeof text !== "string") { stop(`${file}: unreadable`); return; }
    const fileDir = path.posix.dirname(file);
    for (const m of text.matchAll(INCLUDE_MACRO)) {
      const rest = text.slice(m.index + m[0].length, m.index + m[0].length + 600);
      let hit;
      if ((hit = INCLUDE_LITERAL.exec(rest))) consider(file, [fileDir], hit[1]);
      else if ((hit = INCLUDE_MANIFEST.exec(rest))) consider(file, [dir], hit[1]);
      else if (INCLUDE_OUT_DIR.test(rest)) continue;
      else stop(`${file}: include macro with a computed path`);
    }
    if (includeRuntimePaths || build) for (const m of text.matchAll(PARENT_PATH)) {
      consider(file, [fileDir, dir], m[0]);
    }
    for (const m of text.matchAll(PATH_ATTRIBUTE)) consider(file, [fileDir, dir], m[1]);
    if (external) {
      const base = path.posix.basename(file); const stem = base.slice(0, -3);
      const home = ["mod.rs", "lib.rs", "main.rs"].includes(base) ? fileDir : path.posix.join(fileDir, stem);
      for (const m of text.matchAll(MOD_DECLARATION)) for (const candidate of [`${m[1]}.rs`, `${m[1]}/mod.rs`]) consider(file, [home], candidate);
    }
    if (build && BUILD_READS_FILES.test(text)) {
      for (const m of text.matchAll(RERUN_LITERAL)) consider(file, [dir], m[1].trim());
      if (BUILD_LEAVES_CRATE.test(text)) stop(`${file}: a build script that reads files and navigates out of its crate`);
    }
    if (includeRuntimePaths && !build && !external && leavesCrate === null) {
      const at = text.indexOf("#[cfg(test)]");
      const testText = /(^|\/)(?:tests|benches)\//.test(file) ? text : at >= 0 ? text.slice(at) : "";
      if (testText && TEST_LEAVES_CRATE.test(testText.replace(/\/\/[^\n]*/g, ""))) leavesCrate = file;
    }
  };
  const relOf = (f) => (dir === "." ? f : path.posix.relative(dir, f));
  const nonLib = libOnly && files.some((f) => relOf(f) === "src/lib.rs") ? /^(?:src\/main\.rs|src\/bin\/|tests\/|benches\/|examples\/)/ : null;
  for (const file of files) if (file.endsWith(".rs") && !(nonLib && nonLib.test(relOf(file)))) enqueue(file, { build: path.posix.basename(file) === "build.rs" && path.posix.dirname(file) === dir });
  while (queue.length) { const [file, options] = queue.pop(); scan(file, options); }
  return { paths: [...paths].sort(), unresolved, leavesCrate };
}

export function manifestCompileProjection(text, { usedWorkspaceDeps = null } = {}) {
  const out = {};
  const strip = (t) => String(t ?? "").split("\n").filter((l) => !/^\s*(#.*)?$/.test(l)).join("\n");
  const used = usedWorkspaceDeps instanceof Set ? usedWorkspaceDeps : null;
  for (const [name, body] of manifestTables(text)) {
    if (/^patch\./.test(name)) continue;
    let kept = (name === "workspace" ? strip(body).replace(WORKSPACE_MEMBERSHIP_KEYS, "") : strip(body)).trim();
    if (used) {
      const sub = /^workspace\.dependencies\.(.+)$/.exec(name);
      if (sub) { if (!used.has(sub[1].trim().replace(/^["']|["']$/g, ""))) continue; }
      else if (name === "workspace.dependencies") {
        const lines = kept.split("\n");
        const keyOf = (l) => /^\s*(?:"([^"]+)"|'([^']+)'|([A-Za-z0-9_-]+))\s*(?:\.[A-Za-z0-9_-]+\s*)*=/.exec(l);
        if (lines.every((l) => keyOf(l))) kept = lines.filter((l) => { const m = keyOf(l); return used.has(m[1] ?? m[2] ?? m[3]); }).join("\n").trim();
      }
    }
    if (kept) out[name] = kept;
  }
  return out;
}

export function workspaceDependencyNames(text) {
  const names = new Set();
  for (const [name, body] of manifestTables(text)) {
    const table = /(?:^|\.)(?:dev-|build-)?dependencies$/.test(name);
    const own = /(?:^|\.)(?:dev-|build-)?dependencies\.(?:"([^"]+)"|'([^']+)'|([A-Za-z0-9_-]+))$/.exec(name);
    if (own) { if (/^\s*workspace\s*=\s*true\b/m.test(body)) names.add(own[1] ?? own[2] ?? own[3]); continue; }
    if (!table) continue;
    for (const line of String(body).split("\n")) {
      const m = /^\s*(?:"([^"]+)"|'([^']+)'|([A-Za-z0-9_-]+))\s*(?:\.\s*workspace\s*=\s*true\b|=\s*\{[^}]*\bworkspace\s*=\s*true\b)/.exec(line);
      if (m) names.add(m[1] ?? m[2] ?? m[3]);
    }
  }
  return names;
}

const plainRelative = (p) => typeof p === "string" && p !== "" && !path.posix.isAbsolute(p) && !/^[A-Za-z]:/.test(p) && !p.includes("\\") && path.posix.normalize(p) === p && p !== "." && p !== ".." && !p.startsWith("../");

const SHARED_NPM_INPUTS = ["package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml", ".npmrc", "tsconfig.json", "tsconfig.base.json", "eslint.config.js", "eslint.config.mjs", ".eslintrc.json", "biome.json", "vitest.config.ts", "vitest.config.mjs", "vitest.workspace.ts"];
const LINT_CONFIG_NAMES = [...ESLINT_CONFIG_FILES, ...BIOME_CONFIG_FILES];

function shardSoloOf(o, repo) {
  try {
    const solo = JSON.parse(o.readFile(path.join(repo, "ci", "shards.json"))).solo;
    return Array.isArray(solo) ? solo.filter((n) => typeof n === "string") : [];
  } catch { return []; }
}

export function buildCacheDigest({ objectId, headTree, rustUnits = [], npmUnits = [], cargoDir = ".", rustLock = null, rustLocks = null, crateFeatures = {}, listFiles = null, readBlob = null, today = () => new Date().toISOString().slice(0, 10), onKeyError = null, shellcheckRoot = null, shellcheckEnv = process.env, onUncacheable = null, toolchainKey = null }) {
  const memo = new Map(); const reachMemos = new Map(); const externalMemo = new Map();
  const idOf = (p) => { if (!memo.has(p)) memo.set(p, p === "." ? headTree : objectId(p)); return memo.get(p); };
  const npmByUnit = new Map(npmUnits.map((u) => [u.name, u]));
  const npmManifestMemo = new Map();
  const npmManifest = (u) => {
    if (!npmManifestMemo.has(u.dir)) {
      let m = null;
      try { m = JSON.parse(String(readBlob(u.dir === "." ? "package.json" : `${u.dir}/package.json`)).replace(/^﻿/, "")); } catch { m = null; }
      npmManifestMemo.set(u.dir, m);
    }
    return npmManifestMemo.get(u.dir);
  };
  let npmByPkgName = null;
  const npmClosure = (unit) => {
    if (npmByPkgName === null) { npmByPkgName = new Map(); for (const u of npmUnits) { const m = npmManifest(u); if (m?.name) npmByPkgName.set(`${u.root ?? "."}\0${m.name}`, u); } }
    const seen = new Map([[unit.name, unit]]); const stack = [unit]; let unresolved = false;
    while (stack.length) {
      const u = stack.pop(); const m = npmManifest(u);
      if (!m) { unresolved = true; continue; }
      for (const section of ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"]) {
        for (const [name, spec] of Object.entries(m[section] ?? {})) {
          const dep = npmByPkgName.get(`${u.root ?? "."}\0${name}`);
          if (!dep) { if (/^(workspace:|link:|file:)/.test(String(spec))) unresolved = true; continue; }
          if (!seen.has(dep.name)) { seen.set(dep.name, dep); stack.push(dep); }
        }
      }
    }
    return { members: [...seen.values()].sort((a, b) => (a.name < b.name ? -1 : 1)), unresolved };
  };
  const sharedNpmInputs = (members) => {
    const required = new Set(SHARED_NPM_INPUTS); const optional = new Set();
    for (const m of members) {
      if ((m.root ?? ".") !== ".") for (const p of SHARED_NPM_INPUTS) required.add(inWs(m.root, p));
      for (const dir of ancestorDirsOf(m.dir)) if (dir !== m.dir) for (const f of LINT_CONFIG_NAMES) optional.add(inWs(dir, f));
    }
    const nested = [...required].filter((p) => !SHARED_NPM_INPUTS.includes(p)).sort();
    const extra = [...optional].filter((p) => !required.has(p)).sort();
    return [...SHARED_NPM_INPUTS, ...nested].map((p) => [p, idOf(p)]).concat(extra.map((p) => [p, idOf(p)]).filter(([, id]) => id !== null && id !== undefined));
  };
  const wsOf = (u) => u.cargoDir ?? cargoDir;
  const crateOf = (u) => u.crate ?? u.name;
  const lockFor = (ws) => (rustLocks?.[ws] instanceof Map ? rustLocks[ws] : ws === cargoDir && rustLock instanceof Map ? rustLock : null);
  const inWs = (ws, f) => (ws === "." ? f : `${ws}/${f}`);
  const byName = new Map(rustUnits.map((u) => [u.name, u]));
  const known = new Set(byName.keys());
  const byCrate = new Map(rustUnits.map((u) => [`${wsOf(u)}\0${crateOf(u)}`, u]));
  const siblingByCrate = new Map(rustUnits.filter((u) => wsOf(u) === `crates/${crateOf(u)}`).map((u) => [crateOf(u), u]));
  const whole = () => canonicalJson({ kind: "tree", tree: headTree });
  const externalOf = (member, libOnly = false) => {
    const memoKey = `${member.dir}\0${libOnly ? "lib" : "all"}`;
    if (!externalMemo.has(memoKey)) {
      externalMemo.set(memoKey, externalInputs({ dir: member.dir, files: listFiles(member.dir), readBlob, libOnly, exists: (p) => { const id = idOf(p); return id !== null && id !== undefined; } }));
    }
    return externalMemo.get(memoKey);
  };
  const liveScan = (id) => /^(cargo-deny|cargo-audit|pnpm-audit|pnpm-lockfile|advisory-exceptions|signing-notary-readiness|broker-admission-probe)(:|$)/.test(id);
  const ADVISORY_SCAN = /^(cargo-deny|cargo-audit|pnpm-audit|pnpm-lockfile|ghsa-audit|advisory-exceptions)(:|$)/;
  let defaultDenyId;
  const advisoryKey = (scan) => {
    if (typeof listFiles !== "function") return null;
    const dir = typeof scan.cwd === "string" && scan.cwd !== "" ? scan.cwd : ".";
    const idsOf = (paths) => [...new Set(paths)].sort().map((p) => [p, idOf(p) ?? null]);
    const all = listFiles(".");
    if (/^pnpm-(audit|lockfile)(:|$)/.test(scan.id)) {
      const lock = inWs(dir, "pnpm-lock.yaml");
      if (idOf(lock) === null || idOf(lock) === undefined) return null;
      const manifests = all.filter((f) => /(^|\/)package\.json$/.test(f) && (dir === "." || f === inWs(dir, "package.json") || f.startsWith(`${dir}/`)));
      return canonicalJson({ kind: "pnpm-audit", id: scan.id, day: today(), inputs: idsOf([lock, inWs(dir, "pnpm-workspace.yaml"), inWs(dir, ".npmrc"), ".npmrc", ...manifests]) });
    }
    if (scan.internal === "ghsa-audit") {
      if (typeof scan.lockFile !== "string" || idOf(scan.lockFile) === null || idOf(scan.lockFile) === undefined) return null;
      return canonicalJson({ kind: "ghsa-audit", id: scan.id, day: today(), inputs: idsOf([scan.lockFile]) });
    }
    if (scan.internal === "advisory-exceptions") {
      const at = typeof scan.dir === "string" && scan.dir !== "" ? scan.dir : ".";
      const files = [inWs(at, "deny.toml"), inWs(at, ".cargo/audit.toml"), inWs(at, "Cargo.lock"), "ci/advisory-exceptions.json"];
      if (typeof scan.exceptionsFile === "string") files.push(inWs(at, scan.exceptionsFile));
      return canonicalJson({ kind: "advisory-exceptions", id: scan.id, day: today(), inputs: idsOf(files) });
    }
    const lock = inWs(dir, "Cargo.lock");
    if (idOf(lock) === null || idOf(lock) === undefined) return null;
    const ancestors = ancestorDirsOf(dir);
    const config = [dir, ...ancestors].flatMap((d) => [".cargo", "deny.toml", "audit.toml", "rust-toolchain", "rust-toolchain.toml"].map((f) => inWs(d, f)));
    const manifests = cargoManifestsOfWorkspace({ dir, all, readBlob });
    const kind = scan.id.startsWith("cargo-deny") ? "cargo-deny" : "cargo-audit";
    const inputs = idsOf([lock, ...manifests, ...config]);
    if (kind === "cargo-deny") {
      const policy = inWs(dir, "deny.toml");
      if (!all.includes(policy)) {
        if (idOf(policy) != null) throw new Error(policy + ": expected a policy file");
        defaultDenyId ??= createHash("sha256").update(fs.readFileSync(new URL("../deny-default.toml", import.meta.url))).digest("hex");
        inputs.push(["@rightkit/release/deny-default.toml", defaultDenyId]);
      } else {
        const contents = readBlob?.(policy);
        if (typeof contents !== "string") throw new Error(policy + ": cannot read the workspace policy");
        inputs.push(["workspace deny policy bytes", createHash("sha256").update(contents).digest("hex")]);
      }
    }
    return canonicalJson({ kind, id: scan.id, day: today(), pin: scan.advisoryPin ?? null, inputs });
  };
  const boundShellcheckFiles = (scan) => {
    const [format, sources, ...entries] = scan.args ?? [];
    if (scan.root !== "content" || scan.cwd || format !== "--format=gcc" || sources !== "--external-sources" || !entries.length)
      throw new Error("unsupported ShellCheck command");
    const env = Object.fromEntries(Object.entries({ ...shellcheckEnv, ...scan.env }).map(([k, v]) => [k.toUpperCase(), v]));
    if (String(env.SHELLCHECK_OPTS ?? "").trim()) throw new Error("SHELLCHECK_OPTS can add inputs outside the planned command");
    const root = fs.realpathSync.native(shellcheckRoot);
    const tracked = new Set(listFiles("."));
    const inputs = new Set();
    const present = (file) => {
      try { fs.lstatSync(file); return true; }
      catch (error) { if (error.code === "ENOENT" || error.code === "ENOTDIR") return false; throw error; }
    };
    const readInput = (relative) => {
      if (!plainRelative(relative) || relative.startsWith("-") || !tracked.has(relative) || idOf(relative) == null)
        throw new Error(relative + ": ShellCheck input is outside the tracked file set");
      const file = path.join(root, relative);
      if (!fs.lstatSync(file).isFile() || path.relative(file, fs.realpathSync.native(file)))
        throw new Error(relative + ": ShellCheck input is a link or special file");
      const content = readBlob(relative);
      if (typeof content !== "string") throw new Error(relative + ": unreadable ShellCheck input");
      inputs.add(relative);
      return content.split(/\r\n|[\r\n]/).map((line) => line.trim());
    };
    const safeDirective = /^(?:(?:disable|enable|shell|extended-analysis|external-sources|source-path|check|override)=[\w,-]+[ \t]*)+$/;
    const checkedRc = new Set();
    let checkedHostRc = false;
    const checkHostRc = () => {
      if (checkedHostRc) return;
      const candidates = [];
      for (let dir = root; path.dirname(dir) !== dir;) {
        dir = path.dirname(dir);
        candidates.push(path.join(dir, ".shellcheckrc"), path.join(dir, "shellcheckrc"));
      }
      for (const home of new Set([env.HOME, env.USERPROFILE, os.homedir()].filter(Boolean))) {
        candidates.push(path.resolve(root, home, ".shellcheckrc"), path.resolve(root, home, ".config", "shellcheckrc"));
        if (process.platform === "win32") candidates.push(path.resolve(root, home, "AppData", "Roaming", "shellcheckrc"));
      }
      if (env.APPDATA) candidates.push(path.resolve(root, env.APPDATA, "shellcheckrc"));
      if (env.XDG_CONFIG_HOME) candidates.push(path.resolve(root, env.XDG_CONFIG_HOME, "shellcheckrc"));
      const external = candidates.find(present);
      if (external) throw new Error(external + ": ShellCheck configuration comes from outside tracked content");
      checkedHostRc = true;
    };
    for (const entry of entries) {
      if (!plainRelative(entry)) throw new Error("unsupported ShellCheck entry path");
      const candidates = ancestorDirsOf(path.posix.dirname(entry)).reverse().flatMap((d) => [inWs(d, ".shellcheckrc"), inWs(d, "shellcheckrc")]);
      const rc = candidates.find((f) => tracked.has(f) || present(path.join(root, f)));
      if (!rc) checkHostRc();
      else if (!checkedRc.has(rc)) {
        for (const [i, line] of readInput(rc).entries()) {
          if (line && !line.startsWith("#") && !safeDirective.test(line)) throw new Error(rc + ":" + (i + 1) + ": unsupported ShellCheck configuration");
        }
        checkedRc.add(rc);
      }
    }
    const sourceCommand = /(?:^|[;&|(][ \t]*|\bthen[ \t]+|\bdo[ \t]+|\belse[ \t]+)(?:source|\.)[ \t]+([^\s;&|]+)/g;
    const unquote = (token) => (token.startsWith('"') && token.endsWith('"')) || (token.startsWith("'") && token.endsWith("'")) ? token.slice(1, -1) : token;
    const queue = [...entries]; const visited = new Set(queue);
    const followSource = (file, i, rawToken) => {
      const literal = unquote(rawToken);
      if (literal === "/dev/null") return;
      if (!literal || /[$`\\*?[]/.test(literal) || literal.startsWith("-") || path.posix.isAbsolute(literal)) return;
      const fromFile = path.posix.normalize(path.posix.join(path.posix.dirname(file), literal));
      const fromRoot = path.posix.normalize(literal);
      const relative = [fromFile, fromRoot].find((candidate) => plainRelative(candidate) && !candidate.split("/").includes("..") && tracked.has(candidate));
      if (!relative) return;
      if (!visited.has(relative)) { visited.add(relative); queue.push(relative); }
    };
    for (const file of queue) {
      for (const [i, line] of readInput(file).entries()) {
        if (!line) continue;
        if (line.startsWith("#")) {
          const annotation = /^#[ \t\u00a0]*shellcheck(?:[ \t\u00a0]+(.*))?$/.exec(line);
          if (annotation) {
            for (const token of (annotation[1] ?? "").split(/\s+#/)[0].split(/[ \t]+/).filter(Boolean)) {
              if (token.startsWith("source=")) followSource(file, i, token.slice("source=".length));
              else if (!safeDirective.test(token)) throw new Error(file + ":" + (i + 1) + ": ShellCheck read set is unproven");
            }
          }
          continue;
        }
        for (const match of line.matchAll(sourceCommand)) followSource(file, i, match[1]);
      }
    }
    for (const file of tracked) if (/\.(?:sh|bash)$/.test(file) || /(?:^|\/)\.?shellcheckrc$/.test(file)) readInput(file);
    return [...inputs];
  };
  const fileList = (scan) => {
    if (scan.id === "shellcheck" && shellcheckRoot) return boundShellcheckFiles(scan);
    if (Array.isArray(scan.files) && scan.files.length) return scan.files;
    const args = Array.isArray(scan.args) ? scan.args : [];
    if (/^rustfmt:/.test(scan.id)) {
      const rs = args.filter((x) => /\.rs$/.test(x));
      const configs = new Set(); for (const f of rs) for (const d of ancestorDirsOf(path.posix.dirname(f))) for (const c of ["rustfmt.toml", ".rustfmt.toml"]) configs.add(inWs(d, c));
      return [...rs, ...configs];
    }
    if (/^cargo-metadata(:|$)/.test(scan.id) && typeof listFiles === "function") {
      const ws = typeof scan.cwd === "string" && scan.cwd !== "" ? scan.cwd : ".";
      const cargoFile = (f) => /(^|\/)(Cargo\.toml|Cargo\.lock|rust-toolchain|rust-toolchain\.toml)$/.test(f) || /(^|\/)\.cargo\//.test(f);
      const own = listFiles(ws).filter(cargoFile);
      const above = ancestorDirsOf(ws).flatMap((d) => ["Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml", ".cargo/config", ".cargo/config.toml"].map((f) => inWs(d, f)));
      return [...own, ...above];
    }
    if (scan.internal === "feature-coverage" && Array.isArray(scan.crates)) return [...scan.crates.map((c) => c.manifest).filter((m) => typeof m === "string"), "ci/gate.config.json"];
    if (/^oxlint:/.test(scan.id) && typeof listFiles === "function" && typeof scan.cwd === "string" && scan.cwd !== "") {
      return [...listFiles(scan.cwd), ...ancestorDirsOf(scan.cwd).flatMap((d) => OXLINT_CONFIG_FILES.map((f) => inWs(d, f)))];
    }
    if (/^node-check:/.test(scan.id)) { const f = scan.id.slice("node-check:".length); return [f, ...ancestorDirsOf(path.posix.dirname(f)).map((d) => inWs(d, "package.json"))]; }
    if (scan.internal === "secret-scan" && Array.isArray(scan.dirs) && typeof listFiles === "function") return [...new Set(scan.dirs.flatMap((d) => listFiles(d)))];
    { const m = /^(?:gradle-lock|python-lock):(.+)$/.exec(scan.id); if (m && typeof listFiles === "function") return listFiles(m[1]); }
    if (scan.id === "shellcheck") return [...args.filter((x) => /\.(sh|bash)$/.test(x)), ".shellcheckrc"];
    if (scan.id === "actionlint") return [...args.filter((x) => /\.ya?ml$/.test(x)), ".github/actionlint.yaml"];
    return null;
  };
  const npmScanKey = (scan) => {
    if (typeof readBlob !== "function") return undefined;
    const npmMatch = /^(test:npm|tsc|eslint|biome):(.+)$/.exec(scan.id);
    if (!npmMatch || !npmByUnit.has(npmMatch[2])) return undefined;
    const { members, unresolved } = npmClosure(npmByUnit.get(npmMatch[2]));
    if (unresolved) return undefined;
    return canonicalJson({ kind: "npm", id: scan.id, members: members.map((m) => [m.name, m.dir, idOf(m.dir)]), shared: sharedNpmInputs(members) });
  };
  const unitKeyMemo = new Map();
  return (scan) => {
    if (scan.class === "A") {
      if (liveScan(scan.id) && !ADVISORY_SCAN.test(scan.id)) return null;
      try {
        if (ADVISORY_SCAN.test(scan.id)) return advisoryKey(scan);
        let files;
        if (scan.id === "shellcheck" && shellcheckRoot) {
          try { files = fileList(scan); }
          catch (error) { onUncacheable?.(scan, error.message); return null; }
        } else files = fileList(scan);
        const nodeType = (p) => { if (!/^node-check:/.test(scan.id) || !/(^|\/)package\.json$/.test(p) || typeof readBlob !== "function") return null; try { const v = JSON.parse(String(readBlob(p))); return `type:${v?.type ?? "commonjs"}`; } catch { return null; } };
        if (files) return canonicalJson({ kind: "files", id: scan.id, files: [...new Set(files)].sort().map((p) => [p, nodeType(p) ?? idOf(p)]) });
        if (/^cargo-package-list:/.test(scan.id)) {
          const unit = scan.id.slice("cargo-package-list:".length);
          const head = byName.get(unit);
          const ws = head ? wsOf(head) : null; const lock = ws === null ? null : lockFor(ws);
          if (!head || !lock || typeof readBlob !== "function") return whole();
          const manifestPath = inWs(ws, "Cargo.toml");
          let manifest;
          try { manifest = manifestCompileProjection(readBlob(manifestPath)); } catch { manifest = ["raw", manifestPath, idOf(manifestPath)]; }
          return canonicalJson({ kind: "package-list", unit, dir: [head.dir, idOf(head.dir)], manifest, lock: [[crateOf(head), lock.get(crateOf(head))?.signatures ?? []]] });
        }
        return npmScanKey(scan) ?? whole();
      } catch (error) { onKeyError?.(scan, error); return null; }
    }
    if (scan.class !== "B") return null;
    try {
      if (/^(?:clippy|check|doc|test):batch:/.test(String(scan.id)) && Array.isArray(scan.batch?.units) && scan.batch.units.length && scan.batch.units.every((n) => known.has(n))) {
        const keys = scan.batch.units.map((n) => rustUnitKey(n, scan));
        return keys.includes(undefined) ? whole() : canonicalJson({ kind: "rust-batch", id: scan.id, units: scan.batch.units.map((n, i) => [n, keys[i]]) });
      }
      if (/^publisher-batch:/.test(String(scan.id)) && Array.isArray(scan.args)) {
        const names = scan.args.flatMap((a, i) => (a === "-p" && typeof scan.args[i + 1] === "string" ? [scan.args[i + 1]] : []));
        if (names.length && names.every((n) => known.has(n))) {
          const keys = names.map((n) => rustUnitKey(n, scan));
          if (!keys.includes(undefined)) return canonicalJson({ kind: "rust-batch", id: scan.id, units: names.map((n, i) => [n, keys[i]]) });
        }
      }
      const unit = rustUnitOfScanId(scan.id, known);
      const debug = process.env.RK_GATE_KEY_DEBUG && new RegExp(process.env.RK_GATE_KEY_DEBUG).test(scan.id);
      if (!unit) {
        if (debug) process.stderr.write(`key-debug ${scan.id}: no Rust unit (known ${known.size})\n`);
        return npmScanKey(scan) ?? whole();
      }
      const keyed = rustUnitKey(unit, scan);
      if (debug) process.stderr.write(`key-debug ${scan.id}: unit ${unit}, publisherPhase ${scan.publisherPhase}, ${keyed === undefined ? "falls back to the whole tree" : "crate key"}\n`);
      return keyed === undefined ? whole() : keyed;
    } catch (error) { onKeyError?.(scan, error); return null; }
  };
  function rustUnitKey(unit, scan) {
    const memoKey = `${unit}\0${/^test:(?:rust(?:-serial)?|batch):/.test(scan.id) || scan.publisherPhase === "test" ? "test" : "compile"}${Array.isArray(scan.args) && scan.args.includes("--lib") ? "\0lib" : ""}`;
    if (unitKeyMemo.has(memoKey)) return unitKeyMemo.get(memoKey);
    const keyed = rustUnitKeyOf(unit, scan);
    unitKeyMemo.set(memoKey, keyed);
    return keyed;
  }
  function rustUnitKeyOf(unit, scan) {
      const head = byName.get(unit);
      const ws = wsOf(head); const lock = lockFor(ws);
      if (!lock || typeof listFiles !== "function" || typeof readBlob !== "function") return undefined;
      const testScan = /^test:(?:rust(?:-serial)?|batch):/.test(scan.id) || scan.publisherPhase === "test";
      const ownConfig = crateFeatures?.[unit] ?? crateFeatures?.[crateOf(head)] ?? null;
      let testInputs = []; let declaredInputs = false;
      if (testScan) {
        const declared = ownConfig?.testInputs;
        if (declared !== undefined) {
          if (!Array.isArray(declared) || declared.length === 0 || !declared.every(plainRelative)) return undefined;
          testInputs = [...new Set(declared)].sort(); declaredInputs = true;
        }
      } else if (!COMPILE_SCAN_PREFIXES.has(String(scan.id).split(":")[0]) && scan.publisherPhase !== "compile") return undefined;
      if (!reachMemos.has(ws)) reachMemos.set(ws, new Map());
      const reached = [...reach(lock, crateOf(head), reachMemos.get(ws))];
      const closure = [...new Set([head, ...reached.map((n) => byCrate.get(`${ws}\0${n}`) ?? siblingByCrate.get(n)).filter(Boolean)])].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
      const extra = new Set(testInputs);
      for (const member of closure) {
        // Cargo builds only the lib of a dependency, and a --lib scan of the head builds only its lib: a file only src/main.rs, src/bin, tests, benches or examples read is no input of those rows.
        const found = externalOf(member, !testScan && (member !== head || (Array.isArray(scan.args) && scan.args.includes("--lib"))));
        if (found.unresolved) return undefined;
        if (testScan && !declaredInputs && found.leavesCrate && member === head) return undefined;
        for (const p of found.paths) extra.add(p);
      }
      const dirs = ancestorDirsOf(ws);
      const ancestors = dirs.filter((dir) => dir !== ws);
      const lockNames = [crateOf(head), ...reached].sort();
      const lockEntries = lockNames.map((n) => [n, lock.get(n)?.signatures ?? []]);
      const vendored = lockNames.map((n) => `vendor/${n}`).filter((p) => idOf(p) !== null && idOf(p) !== undefined).map((p) => [p, idOf(p)]);
      const manifestPath = inWs(ws, "Cargo.toml");
      let manifest;
      try {
        let usedWorkspaceDeps = new Set();
        try { for (const m of closure) for (const n of workspaceDependencyNames(readBlob(m.dir === "." ? "Cargo.toml" : `${m.dir}/Cargo.toml`))) usedWorkspaceDeps.add(n); } catch { usedWorkspaceDeps = null; }
        manifest = manifestCompileProjection(readBlob(manifestPath), { usedWorkspaceDeps });
      } catch { manifest = ["raw", manifestPath, idOf(manifestPath)]; }
      const cargoConfig = dirs.flatMap((dir) => {
        const cfg = inWs(dir, ".cargo");
        if (idOf(cfg) === null || idOf(cfg) === undefined) return [];
        try { return listFiles(cfg).filter((f) => !f.endsWith("/audit.toml")).sort().map((f) => [f, idOf(f)]); } catch { return [[cfg, idOf(cfg)]]; }
      });
      // A resolved toolchain identity replaces the rust-toolchain file text: two commits that differ only in that file but run the same toolchain share a key.
      const toolchainFile = (p) => p === "rust-toolchain" || p === "rust-toolchain.toml";
      const toolFiles = [...SHARED_RUST_INPUTS.filter((p) => !["Cargo.lock", "Cargo.toml", ".cargo", "deny.toml", "vendor"].includes(p) && !(toolchainKey && toolchainFile(p))).map((p) => inWs(ws, p)),
        ...ancestors.flatMap((dir) => ANCESTOR_RUST_INPUTS.filter((p) => ![".cargo", "deny.toml"].includes(p) && !(toolchainKey && toolchainFile(p))).map((p) => inWs(dir, p)))];
      return canonicalJson({
        kind: testScan ? "rust-test" : "rust", unit, cargoDir: ws, ...(toolchainKey ? { toolchain: toolchainKey } : {}),
        members: closure.map((m) => [m.name, m.dir, idOf(m.dir)]),
        lock: lockEntries, manifest, cargoConfig, vendored, config: ownConfig,
        shared: [...new Set(toolFiles)].sort().map((p) => [p, idOf(p)]),
        external: [...extra].sort().map((p) => [p, idOf(p)]),
      });
  }
}

export const QUIET_LEASE_TTL_MS = 30 * 60 * 1000;
export const QUIET_LEASE_WAIT_DRAIN_MS = 2 * 60 * 1000;

export function quietLeaseLane(o, { tag = "rightkit-gate:", reason = "rightkit-gate-quiet-tests", ttlMs: baseTtlMs = QUIET_LEASE_TTL_MS, waitDrainMs = QUIET_LEASE_WAIT_DRAIN_MS, pid = process.pid, executor = null } = {}) {
  const linuxRoute = executor?.route === LINUX_BROKER_ROUTE && executor.kind === "broker" ? executor : null;
  const which = (cmd) => {
    const r = o.spawn(o.platform === "win32" ? "where" : "which", [cmd]);
    return failed(r) ? null : (text(r).split(/\r?\n/).map((l) => l.trim()).find(Boolean) ?? null);
  };
  const clientCall = (client, args) => {
    const platform = o.platform ?? process.platform;
    if (linuxRoute) return spawnBrokerClient(o.spawn, linuxRoute.client, args, { env: { ...o.env, ...linuxRoute.env } }, { platform, readFile: o.readFile });
    return spawnBrokerClient(o.spawn, platform === "win32" ? client : "rustright", args, {}, { platform, readFile: o.readFile });
  };
  return {
    acquire: async (want = {}) => {
      const ttlMs = Number.isFinite(want.ttlMs) && want.ttlMs > baseTtlMs ? want.ttlMs : baseTtlMs;
      if (o.brokerException) { o.out(`${tag} note: ${o.brokerException.note} (${o.brokerException.exceptionId}); quiet test scans run without a broker lease`); return null; }
      if (directPlatform(o.platform ?? process.platform) && !linuxRoute) { o.out(`${tag} note: direct host (no broker on ${o.platform ?? process.platform}); quiet test scans run without a broker lease`); return null; }
      const client = linuxRoute ? linuxRoute.client : which("rustright");
      if (!client) { o.out(`${tag} note: no rustright on PATH; quiet test scans run without a broker lease`); return null; }
      const started = Date.now();
      const r = clientCall(client, ["quiet", "acquire", "--ttl-ms", String(ttlMs), "--reason", reason, "--wait-drain-ms", String(waitDrainMs), "--holder-pid", String(pid), "--json"]);
      if (failed(r)) { o.out(`${tag} note: broker quiet lease refused (${(why(r) || `exit ${r?.status}`).slice(0, 200)}); quiet test scans run without a lease`); return null; }
      let id = null;
      try { const j = JSON.parse(text(r)); id = j?.granted === false ? null : (j?.id ?? j?.lease?.id ?? null); } catch { id = null; }
      if (typeof id !== "string" || !id) { o.out(`${tag} note: broker quiet lease answer has no lease id (${text(r).trim().slice(0, 200)}); quiet test scans run without a lease`); return null; }
      o.out(`${tag} broker quiet lease ${id} held (ttl ${Math.round(ttlMs / 60000)} min; waited ${Math.round((Date.now() - started) / 1000)} s for the broker to drain)`);
      return { id, env: { RUSTRIGHT_QUIET_LEASE: id }, at: Date.now() };
    },
    release: async (id) => {
      const r = clientCall(linuxRoute ? linuxRoute.client : (which("rustright") ?? "rustright"), ["quiet", "release", String(id)]);
      if (failed(r)) o.out(`${tag} note: broker quiet lease ${id} release failed (${(why(r) || `exit ${r?.status}`).slice(0, 200)}); it expires on its own`);
      else o.out(`${tag} broker quiet lease ${id} released`);
    },
  };
}



async function installHook(o, root) {
  const git = (...a) => o.spawn("git", a, { cwd: root });
  const ops = { readdir: o.readdir, readFile: o.readFile, lstat: o.lstat ?? fs.lstatSync, unlink: o.unlink ?? fs.unlinkSync, rename: o.rename ?? fs.renameSync, rmdir: o.rmdir ?? fs.rmdirSync };
  const done = [];
  const isRealDirectory = (dir) => { try { const stat = ops.lstat(dir); return stat.isDirectory() && !stat.isSymbolicLink(); } catch { return false; } };
  const label = (dir) => posix(path.relative(root, dir)) || ".";
  const retire = (dir, options) => {
    if (!isRealDirectory(dir)) return null;
    const result = retireHooksIn(dir, ops, options);
    for (const name of result.removed) done.push(`retired ${label(dir)}/${name}`);
    for (const name of result.restored) done.push(`restored ${label(dir)}/${name} from ${FOREIGN_PRE_COMMIT}`);
    if (result.removedDir) done.push(`removed the empty ${label(dir)}`);
    return result;
  };

  const hooksDir = path.join(root, ".githooks");
  retire(hooksDir, { scripts: true });
  const gitHooksResult = git("rev-parse", "--git-path", "hooks");
  const gitHooksDir = !failed(gitHooksResult) && text(gitHooksResult).trim() ? path.resolve(root, text(gitHooksResult).trim()) : null;
  const configured = git("config", "--local", "--get", "core.hooksPath");
  const hooksPath = failed(configured) ? "" : text(configured).trim();
  const seen = new Set([path.resolve(hooksDir)]);
  for (const dir of [gitHooksDir, hooksPath && hooksPath !== ".githooks" ? path.resolve(root, hooksPath) : null]) {
    if (!dir || seen.has(path.resolve(dir))) continue;
    seen.add(path.resolve(dir));
    retire(dir, { scripts: false });
  }

  let remaining = [];
  if (hooksPath === ".githooks") {
    if (isRealDirectory(hooksDir)) { try { remaining = [...o.readdir(hooksDir)].map(String).sort(); } catch { remaining = ["(unreadable)"]; } }
    else if (o.exists(hooksDir)) remaining = ["(not a plain directory)"];
    if (!remaining.length) {
      const unset = git("config", "--local", "--unset", "core.hooksPath");
      if (failed(unset)) { o.err(`rightkit-gate: git config --unset core.hooksPath failed: ${why(unset)}`); return 2; }
      done.push("unset core.hooksPath (was .githooks)");
    } else {
      done.push(`core.hooksPath stays .githooks: foreign file(s) remain there (${remaining.join(", ")}); the hooks in .git/hooks do not run while it is set`);
    }
  } else if (hooksPath) done.push(`core.hooksPath is ${JSON.stringify(hooksPath)}: left as it is`);
  if (!done.length) done.push("no git hook of RightKit's to retire");

  const agentHookFile = "node_modules/@rightkit/release/bin/rightkit-agent-hook.mjs";
  const agentHook = o.exists(path.join(root, agentHookFile)) ? agentHookFile : posix(path.relative(root, fileURLToPath(new URL("./rightkit-agent-hook.mjs", import.meta.url))));
  const settingsPath = path.join(root, ".claude", "settings.json");
  let settings = {};
  if (o.exists(settingsPath)) { try { settings = JSON.parse(o.readFile(settingsPath)); } catch { o.err("rightkit-gate: .claude/settings.json is not JSON; the agent hook was not added"); settings = null; } }
  if (settings) {
    const command = `node ${agentHook}`;
    const pre = Array.isArray(settings.hooks?.PreToolUse) ? settings.hooks.PreToolUse : [];
    const has = pre.some((entry) => (entry.hooks ?? []).some((h) => typeof h.command === "string" && h.command.includes("rightkit-agent-hook")));
    if (has) done.push(".claude/settings.json agent hook already present");
    else {
      settings.hooks = { ...(settings.hooks ?? {}), PreToolUse: [...pre, { matcher: "Bash", hooks: [{ type: "command", command }] }] };
      try { o.mkdir(path.dirname(settingsPath), { recursive: true }); } catch {  }
      o.writeFile(settingsPath, `${JSON.stringify(settings, null, 2)}\n`);
      done.push("added the one-door agent hook to .claude/settings.json (commit it)");
    }
  }
  for (const line of done) o.out(`rightkit-gate: ${line}`);
  o.out("rightkit-gate: no git hook is written: commit and push run no gate and no local hook check (the gate is for building)");
  return 0;
}

export function appRootOf({ root, cwd, exists = fs.existsSync, configDirs = null, platform = process.platform, soleNestedApp = false }) {
  const p = platform === "win32" ? path.win32 : path.posix;
  const fold = platform === "win32" ? (s) => s.toLowerCase() : (s) => s;
  const rootAbs = p.resolve(root);
  const rel = cwd ? p.relative(rootAbs, p.resolve(cwd)) : null;
  const inside = rel !== null && (rel === "" || (rel !== ".." && !rel.startsWith(`..${p.sep}`) && !p.isAbsolute(rel)));
  const committed = configDirs ? new Map([...configDirs].map((d) => [fold(d), d])) : null;
  const configDirAt = (relPosix) => committed
    ? (committed.get(fold(relPosix)) ?? null)
    : (["right-release.config.json", "right-release.config.mjs"].some((f) => exists(p.join(rootAbs, ...relPosix.split("/"), f))) ? relPosix : null);
  let appDir = ".";
  if (inside && rel !== "") {
    const segments = rel.split(p.sep).filter(Boolean);
    for (let n = segments.length; n > 0; n--) { const found = configDirAt(segments.slice(0, n).join("/")); if (found) { appDir = found; break; } }
  }
  if (soleNestedApp && committed && inside && rel === "" && appDir === "." && !committed.has(fold("."))) {
    const dirs = [...committed.values()];
    if (dirs.length === 1) appDir = dirs[0];
  }
  return { appRoot: appDir === "." ? rootAbs : p.join(rootAbs, ...appDir.split("/")), appDir };
}

export function committedConfigDirs({ git, commit }) {
  const listed = git("ls-tree", "-r", "--name-only", "-z", commit);
  if (failed(listed)) return { refusal: `cannot list the files of ${String(commit).slice(0, 12)}: ${why(listed)}` };
  const dirs = new Set(text(listed).split("\0").filter((f) => /(^|\/)right-release\.config\.(json|mjs)$/.test(f)).map((f) => path.posix.dirname(f)));
  return { dirs };
}

export function rightkitIdentityAt(git, commit) {
  const shown = git("show", `${commit}:${RIGHTKIT_IDENTITY_FILE}`);
  return !failed(shown) && isRightKitIdentity(text(shown));
}

const UNIT_SELECTOR = /^(?:npm:@rightkit\/[a-z0-9-]+|cargo:rightkit-[a-z0-9-]+)$/;

export function readUnitList(readFile, file) {
  const usage = (what) => Object.assign(new Error(`RK_UNITS_FILE: ${file} ${what}`), { code: "RK_UNITS_FILE" });
  let parsed;
  try { parsed = JSON.parse(readFile(file)); } catch (e) { throw usage(`cannot be read as JSON (${e.message})`); }
  const units = parsed?.units;
  if (!Array.isArray(units) || !units.length || !units.every((u) => typeof u === "string" && UNIT_SELECTOR.test(u))) throw usage('must be { "units": [ "cargo:rightkit-<name>" | "npm:@rightkit/<name>", ... ] } with at least one unit');
  const duplicate = units.find((u, i) => units.indexOf(u) !== i);
  if (duplicate !== undefined) throw usage(`names ${duplicate} more than once`);
  return units;
}

const unitDirOfSelector = (sel) => { const m = /^(?:npm:@rightkit\/([a-z0-9-]+)|cargo:(rightkit-[a-z0-9-]+))$/.exec(sel); return m ? (m[1] ? `packages/${m[1]}` : `crates/${m[2]}`) : null; };

export function inventoryAtCommit({ git, commit }) {
  const listed = git("ls-tree", "-r", "--name-only", "-z", commit);
  if (failed(listed)) throw new Error(`cannot list the tree of ${commit.slice(0, 12)}: ${why(listed)}`);
  const files = new Set(text(listed).split("\0").filter(Boolean));
  const show = (file) => { const r = git("show", `${commit}:${file}`); if (failed(r)) throw new Error(`cannot read ${file} at ${commit.slice(0, 12)}: ${why(r)}`); return text(r); };
  const parse = loadTomlParse();
  const manifests = new Map();
  for (const file of [...files].filter((f) => f === "Cargo.toml" || /^crates\/[^/]+\/Cargo\.toml$/.test(f)).sort()) {
    try { manifests.set(path.posix.dirname(file), parse(show(file))); }
    catch (e) { throw new Error(`cannot parse ${file}: ${e.message}`); }
  }
  const crates = [...manifests].filter(([dir, m]) => dir.startsWith("crates/") && m.package);
  const byDir = new Map(crates.map(([dir, m]) => [dir, m.package.name]));
  const byName = new Set(byDir.values());
  const cargo = crates.map(([dir, m]) => {
    if (typeof m.package.name !== "string") throw new Error(`${dir}/Cargo.toml has no package name`);
    let workspaceDir = typeof m.package.workspace === "string" ? path.posix.normalize(path.posix.join(dir, m.package.workspace)) : dir;
    if (typeof m.package.workspace !== "string") while (workspaceDir !== "." && !manifests.get(workspaceDir)?.workspace) workspaceDir = path.posix.dirname(workspaceDir);
    const workspace = manifests.get(workspaceDir)?.workspace;
    const tables = [];
    for (const holder of [m, ...Object.values(m.target ?? {})]) for (const key of ["dependencies", "dev-dependencies", "build-dependencies"]) if (holder?.[key]) tables.push(holder[key]);
    const deps = new Set();
    for (const table of tables) for (const [alias, original] of Object.entries(table)) {
      let spec = original; let base = dir;
      if (spec && typeof spec === "object" && spec.workspace === true) {
        spec = workspace?.dependencies?.[alias]; base = workspaceDir;
        if (!spec) throw new Error(`${dir}/Cargo.toml cannot resolve workspace dependency ${alias}`);
      }
      const name = typeof spec === "object" ? (spec.package ?? alias) : alias;
      if (typeof spec === "object" && spec.path !== undefined) {
        if (typeof spec.path !== "string") throw new Error(`${dir}: invalid path for ${alias}`);
        const target = path.posix.normalize(path.posix.join(base, spec.path));
        if (target.startsWith("crates/") && !byDir.has(target)) throw new Error(`${dir}: dependency ${alias} points to unknown crate ${target}`);
        if (byDir.has(target)) { if (byDir.get(target) !== name) throw new Error(`${dir}: dependency ${alias} names ${name} but ${target} is ${byDir.get(target)}`); deps.add(name); }
      } else if (byName.has(name) || name.startsWith("rightkit-")) deps.add(name);
    }
    return { dir, name: m.package.name, deps: [...deps] };
  });
  const npm = [];
  for (const file of [...files].filter((f) => /^packages\/[^/]+\/package\.json$/.test(f)).sort()) {
    let parsed;
    try { parsed = JSON.parse(show(file)); } catch (e) { throw new Error(`cannot parse ${file}: ${e.message}`); }
    if (typeof parsed?.name !== "string") throw new Error(`${file} has no package name`);
    const names = [];
    for (const key of ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"]) {
      const table = parsed[key] ?? {};
      if (!table || typeof table !== "object" || Array.isArray(table)) throw new Error(`${file}: invalid ${key}`);
      for (const [name, version] of Object.entries(table)) {
        const alias = typeof version === "string" && version.match(/^npm:(@rightkit\/[^@]+)(?:@|$)/)?.[1];
        const target = alias || name;
        if (target.startsWith("@rightkit/")) names.push(target);
        else if (typeof version === "string" && version.startsWith("workspace:")) throw new Error(`${file}: unsupported workspace dependency ${name}`);
      }
    }
    npm.push({ dir: file.slice(0, -"/package.json".length), name: parsed.name, deps: names });
  }
  return buildInventory({ cargo, npm });
}

export function privateUnitManifest({ selector, content }) {
  const match = /^(?:npm:(@rightkit\/[a-z0-9-]+)|cargo:(rightkit-[a-z0-9-]+))$/.exec(selector);
  if (!match) throw new Error(`invalid unit selector ${selector}`);
  const kind = match[1] ? "npm" : "cargo";
  let parsed;
  try { parsed = kind === "npm" ? JSON.parse(content) : loadTomlParse()(content); }
  catch (error) { rethrowIfTomlLoadError(error); throw new Error(`${selector}: cannot parse manifest: ${error.message}`); }
  const pkg = kind === "npm" ? parsed : parsed.package;
  const name = match[1] ?? match[2];
  if (pkg?.name !== name) throw new Error(`${selector}: manifest name does not match`);
  return { kind, name, private: kind === "npm" ? pkg.private === true : pkg.publish === false || (Array.isArray(pkg.publish) && pkg.publish.length === 0) };
}

export function changedPathsAt({ git, base, commit }) {
  const diff = git("diff", "--name-status", "-z", "--find-renames", `${base}...${commit}`);
  if (failed(diff)) throw new Error(`cannot diff ${base}...${commit.slice(0, 12)}: ${why(diff)}; pass --base <ref>`);
  const fields = text(diff).split("\0"); if (fields.at(-1) === "") fields.pop();
  const paths = [];
  while (fields.length) {
    const status = fields.shift();
    if (!/^(?:[ACDMRT]|R[0-9]+|C[0-9]+)$/.test(status) || !fields.length) throw new Error(`invalid diff status ${status}`);
    paths.push(fields.shift());
    if (/^[RC][0-9]+$/.test(status)) { if (!fields.length) throw new Error(`missing rename path for ${status}`); paths.push(fields.shift()); }
  }
  return [...new Set(paths)];
}

export async function runSharedUnitList({ o, io, stage, commit, selected, inventory, receiptDir = undefined, base = null, unmatched = [], runUnit = null, root = null }) {
  const tag = "rightkit-gate:";
  const bySelector = new Map((inventory?.units ?? []).map((u) => [u.selector, u]));
  const rows = selected.map((s) => ({ dir: unitDirOfSelector(s.selector), reason: "listed", ...bySelector.get(s.selector), ...s }));
  const order = inventory ? dependencyFirstOrder(inventory, new Set(rows.map((r) => r.selector))) : rows.map((r) => r.selector);
  const ordered = order.map((sel) => rows.find((r) => r.selector === sel));
  const unitListClassA = { dirs: [...new Set(ordered.map((r) => r.dir).filter(Boolean))], memo: new Map() };
  if (receiptDir !== undefined) {
    try { o.mkdir(receiptDir); } catch (e) { o.err(`${tag} BLOCKED: receipt directory must be new: ${receiptDir} (${e.message}); nothing ran`); return 2; }
  }
  if (stage === "compile" && !runUnit && !io.runUnitForList && ordered.length) {
    const union = { selected: ordered, inventory, rows: null, coverage: null, internal: [], commands: [], commit, runId: randomUUID() };
    const exit = await main(["--to", "compile", "--unit", ordered[0].selector, "--commit", commit], { ...io, unitListClassA, [UNIT_LIST_UNION]: union });
    if (union.fresh) {
      const { unitResult } = await import("../gate/compile.mjs");
      const statusOf = (unit) => { const r = union.fresh.byCrate[unit.selector.slice("cargo:".length)]?.result; return r === "passed" && union.verified ? "passed" : r === "not-built" ? "blocked" : "failed"; };
      const results = ordered.map((unit) => { const status = statusOf(unit); return { selector: unit.selector, status, ...(status === "failed" ? { code: 1 } : {}) }; });
      const report = unitListReport({ commit, stage, base, selected: ordered, results, unmatched }); report.runId = union.runId; report.counts2 = union.fresh.counts;
      for (const row of report.units) {
        if (receiptDir === undefined) row.receipt = { status: "not-requested" };
        else {
          const crate = row.selector.slice("cargo:".length);
          const name = `gate-${crate}.json`;
          const data = `${JSON.stringify(unitResult({ selector: row.selector, commit, tree: union.fresh.tree, platform: union.fresh.platform, crate, run: union.fresh }), null, 2)}
`; o.writeFile(path.join(receiptDir, name), data);
          row.receipt = { status: "written", file: name, sha256: createHash("sha256").update(data).digest("hex") };
        }
        o.out(`${tag} unit ${row.selector}: ${row.status}`);
      }
      o.out(`${tag} unit report: ${report.counts.passed} passed, ${report.counts.failed} failed, ${report.counts.blocked} blocked, ${report.counts["not-run"]} not-run of ${ordered.length} on ${commit.slice(0, 12)}`);
      if (receiptDir !== undefined) o.writeFile(path.join(receiptDir, "units-report.json"), `${JSON.stringify(report, null, 2)}
`);
      return report.ok ? 0 : (exit || 1);
    }
    const results = ordered.map((unit) => {
      const evidence = union.coverage?.filter((r) => r.selector === unit.selector) ?? [];
      const internal = union.internal.filter((r) => r.selector === unit.selector);
      const expected = union.expected?.get(unit.selector);
      const all = [...internal, ...evidence];
      return { selector: unit.selector, ...classifyUnitRows({ rows: all, expected, exit, verified: union.verified }) };
    });
    const report = unitListReport({ commit, stage, base, selected: ordered, results, unmatched }); report.runId = union.runId;
    for (const row of report.units) {
      const evidence = { schema: "rightkit.unit-list-compile/1", runId: union.runId, commit, unit: row.selector, status: row.status, requirements: [...union.internal.filter((r) => r.selector === row.selector), ...(union.coverage?.filter((r) => r.selector === row.selector) ?? [])], cwdProofs: (union.cwdProofs ?? []).filter((r) => union.owner?.get(r.id) === row.selector), commands: union.commands.filter((r) => r.selector === row.selector), scans: (union.rows ?? []).filter((r) => r.publisherUnit === row.selector || r.sharedOrigin === true), publisher: { scanSetDigest: union.publisher?.scanSetDigest ?? null, scanIds: union.publisher?.scanIds ?? [] } };
      if (receiptDir === undefined) row.receipt = { status: "not-requested" };
      else {
        const name = `gate-${row.selector.replace(/^npm:@rightkit\//, "npm-").replace(/^cargo:/, "")}.json`;
        const data = `${JSON.stringify(evidence, null, 2)}\n`; o.writeFile(path.join(receiptDir, name), data);
        row.receipt = { status: "written", file: name, sha256: createHash("sha256").update(data).digest("hex") };
      }
      o.out(`${tag} unit ${row.selector}: ${row.status}${row.ownRows === "all-passed" ? " (its own rows all passed; the run did not)" : ""}`);
    }
    const onlyRunCount = report.units.filter((u) => u.ownRows === "all-passed").length;
    o.out(`${tag} unit report: ${report.counts.passed} passed, ${report.counts.failed} failed, ${report.counts.blocked} blocked, ${report.counts["not-run"]} not-run of ${ordered.length} on ${commit.slice(0, 12)}${onlyRunCount ? `; ${onlyRunCount} of the failed had every row of their own passed and ${report.counts.failed - onlyRunCount} had a failure of their own` : ""}`);
    if (receiptDir !== undefined) o.writeFile(path.join(receiptDir, "units-report.json"), `${JSON.stringify(report, null, 2)}\n`);
    return report.ok ? 0 : (exit || 1);
  }
  let listLock = null;
  if (!runUnit && !io.runUnitForList && !io.unitListLock && root && o.env.GITHUB_ACTIONS !== "true") {
    const snap = await import("../snapshot.mjs");
    const buildSnapshotsAt = o.snapshotRoot ?? snap.snapshotRoot({ platform: o.platform, env: o.env });
    const snapshotsAt = stage === "check" ? snap.classASnapshotRoot(buildSnapshotsAt) : buildSnapshotsAt;
    const taken = await takeRunLock({ o, checkout: root, snapshotsAt, commit, snap, tag, kind: `${stage ?? "run"} (unit list)` });
    if (taken.exit !== undefined) return taken.exit;
    listLock = { ...taken, started: false };
  }
  const run = runUnit ?? io.runUnitForList ?? (async (selector, receipt) => main(["--to", stage, "--unit", selector, "--commit", commit, ...receipt], { ...io, unitListClassA, ...(listLock ? { unitListLock: listLock } : {}) }));
  const outcomes = new Map();
  const receiptEvidence = new Map();
  const runId = randomUUID();
  const bad = new Set();
  try {
  for (const [i, row] of ordered.entries()) {
    const blocker = (bySelector.get(row.selector)?.deps ?? []).find((d) => bad.has(d));
    if (blocker) {
      bad.add(row.selector);
      o.err(`${tag} unit list ${i + 1}/${ordered.length}: ${row.selector} blocked: its dependency ${blocker} did not pass; not run`);
      continue;
    }
    o.out(`${tag} unit list ${i + 1}/${ordered.length}: ${row.selector} (${row.reason}${row.via ? ` via ${row.via}` : ""}) on commit ${commit.slice(0, 12)}`);
    const receipt = receiptDir === undefined ? [] : ["--receipt-out", path.join(receiptDir, `gate-${row.selector.replace(/^npm:@rightkit\//, "npm-").replace(/^cargo:/, "")}.json`)];
    let code = await run(row.selector, receipt, unitListClassA);
    if (receiptDir !== undefined) {
      const file = receipt[1];
      try {
        const bytes = (o.readFile ?? fs.readFileSync)(file);
        receiptEvidence.set(row.selector, { status: "written", file: path.basename(file), sha256: createHash("sha256").update(bytes).digest("hex") });
      } catch (error) {
        receiptEvidence.set(row.selector, { status: "missing", file: path.basename(file) });
        if (code === 0) { o.err(`${tag} ${row.selector}: successful run did not produce a readable receipt (${error.message})`); code = 1; }
      }
    }
    outcomes.set(row.selector, { ran: true, code });
    if (code !== 0) bad.add(row.selector);
  }
  } finally { if (listLock) releaseSeamLock({ o, release: listLock.release, seamBody: listLock.started ? listLock.body : null, tag }); }
  const results = classifyUnitResults({ selected: ordered, inventory: inventory ?? { units: rows }, outcomes });
  const report = unitListReport({ commit, stage, base, selected: ordered, results, unmatched });
  report.runId = runId;
  for (const row of report.units) row.receipt = receiptDir === undefined ? { status: "not-requested" } : (receiptEvidence.get(row.selector) ?? { status: "not-run" });
  for (const r of report.units) o.out(`${tag} unit ${r.selector}: ${r.status}${r.status === "failed" ? ` (exit ${r.code})` : ""}${r.blockedBy ? ` (dependency ${r.blockedBy} did not pass)` : ""}`);
  o.out(`${tag} unit report: ${report.counts.passed} passed, ${report.counts.failed} failed, ${report.counts.blocked} blocked, ${report.counts["not-run"]} not-run of ${ordered.length} on ${commit.slice(0, 12)}`);
  if (receiptDir !== undefined) o.writeFile(path.join(receiptDir, "units-report.json"), `${JSON.stringify(report, null, 2)}\n`);
  if (report.ok) return 0;
  return results.find((r) => r.status === "failed")?.code || 1;
}

export function sampleAppOf({ o, root, git, commit }) {
  const shown = git("show", `${commit}:ci/sample-apps.json`);
  if (failed(shown)) return null;
  let apps;
  try { apps = JSON.parse(text(shown)).apps; } catch { return null; }
  if (!Array.isArray(apps)) return null;
  const rel = path.relative(root, path.resolve(o.cwd)).split(path.sep).join("/");
  return apps.find((dir) => typeof dir === "string" && dir && !dir.includes("..") && (rel === dir || rel.startsWith(`${dir}/`))) ?? null;
}

export async function rightkitDoorRule(o, args, root, git, io, { unitsFileFlag, allUnitsFlag, unitList, changedFlag = false }) {
  const tag = "rightkit-gate:";
  const option = (name) => { const i = args.indexOf(name); return i < 0 ? undefined : args[i + 1]; };
  let pinned;
  try { pinned = (await import("../snapshot.mjs")).resolveCommit(root, option("--commit") ?? "HEAD"); } catch { return {}; }
  const inRightKit = rightkitIdentityAt(git, pinned.commit);
  if (!inRightKit) {
    if (!unitsFileFlag && !allUnitsFlag && !changedFlag) return {};
    const flag = unitsFileFlag ? "--units-file" : changedFlag ? "--changed" : "--all-units-exception";
    o.err(`${tag} BLOCKED: ${flag} names RightKit units and ${pinned.commit.slice(0, 12)} is not RightKit; every other repository is built whole from the ${CARGO_WORKSPACE_LIST_KEY} list committed in ${CARGO_WORKSPACE_LIST_FILE}, with no unit named; nothing ran`);
    return { exit: 1 };
  }
  if (unitsFileFlag || changedFlag) {
    const stage = option("--to");
    const ownFlag = unitsFileFlag ? "--units-file" : "--changed";
    const allowed = unitsFileFlag ? ["--to", "--commit", "--receipt-dir"] : ["--to", "--commit", "--receipt-dir", "--base", "--changed"];
    const given = args.filter((a, i) => a.startsWith("--") && !(unitsFileFlag && args[i - 1] === ownFlag) && a !== ownFlag);
    if (given.some((a) => !allowed.includes(a))) { o.err(`${tag} a unit list run takes only --to, ${ownFlag} and optional --commit and --receipt-dir${changedFlag ? " and --base" : ""} (one receipt file per unit is written into the directory)`); return { exit: 2 }; }
    const receiptDir = option("--receipt-dir");
    if (receiptDir !== undefined && (receiptDir.startsWith("--") || !path.isAbsolute(receiptDir))) { o.err(`${tag} --receipt-dir needs an absolute directory`); return { exit: 2 }; }
    let inventory = null;
    try { inventory = inventoryAtCommit({ git, commit: pinned.commit }); }
    catch (e) {
      o.err(`${tag} BLOCKED: cannot plan ${ownFlag} on ${pinned.commit.slice(0, 12)}: ${e.message}; nothing ran`); return { exit: 2 };
    }
    if (unitsFileFlag) {
      const unknown = unitList.filter((selector) => !inventory.units.some((u) => u.selector === selector));
      if (unknown.length) { o.err(`${tag} BLOCKED: units missing from inventory: ${unknown.join(", ")}; nothing ran`); return { exit: 2 }; }
      const selected = unitList.map((selector) => ({ selector, reason: "listed" }));
      return { exit: await runSharedUnitList({ o, io, stage, commit: pinned.commit, selected, inventory, receiptDir, root }) };
    }
    const base = option("--base") ?? "origin/main";
    let selection;
    try {
      const mergeBase = git("merge-base", base, pinned.commit);
      if (failed(mergeBase)) throw new Error(`cannot resolve merge base: ${why(mergeBase)}`);
      const oldInventory = inventoryAtCommit({ git, commit: text(mergeBase).trim() });
      const changedPaths = changedPathsAt({ git, base, commit: pinned.commit });
      selection = selectAffectedAcrossInventories({ changedPaths, oldInventory, inventory });
      if (selection.unmatched.length) throw new Error(`unclassified changed inputs: ${selection.unmatched.join(", ")}; classify their ownership before running`);
    }
    catch (e) { o.err(`${tag} BLOCKED: cannot plan --changed on ${pinned.commit.slice(0, 12)}: ${e.message}; nothing ran`); return { exit: 2 }; }
    o.out(`${tag} changed plan: ${selection.selected.length} unit(s) affected by ${base}...${pinned.commit.slice(0, 12)}${selection.unmatched.length ? `; ${selection.unmatched.length} changed path(s) select no unit (${selection.unmatched.slice(0, 5).join(", ")}${selection.unmatched.length > 5 ? ", ..." : ""})` : ""}`);
    for (const s of selection.selected) o.out(`${tag} planned ${s.selector} (${s.reason}${s.via ? ` via ${s.via}` : ""})`);
    if (!selection.selected.length) {
      if (receiptDir !== undefined) { try { o.mkdir(receiptDir); } catch (e) { o.err(`${tag} BLOCKED: receipt directory must be new: ${receiptDir} (${e.message}); nothing ran`); return { exit: 2 }; } o.writeFile(path.join(receiptDir, "units-report.json"), `${JSON.stringify({ ...unitListReport({ commit: pinned.commit, stage, base, selected: [], results: [], unmatched: selection.unmatched }), runId: randomUUID() }, null, 2)}\n`); }
      o.out(`${tag} unit report: 0 passed, 0 failed, 0 blocked, 0 not-run of 0 on ${pinned.commit.slice(0, 12)}`);
      return { exit: 0 };
    }
    return { exit: await runSharedUnitList({ o, io, stage, commit: pinned.commit, selected: selection.selected, inventory, receiptDir, base, unmatched: selection.unmatched, root }) };
  }
  if (allUnitsFlag) {
    const id = option("--all-units-exception");
    let granted;
    try {
      const shown = git("show", `${PROTECTED_RECORD_REF}:${ALL_UNITS_EXCEPTIONS_FILE}`);
      granted = authorizeAllUnits({ id, record: failed(shown) ? null : text(shown), now: o.now ? o.now() : Date.now() });
    } catch (e) {
      if (!e.code?.startsWith("RK_ALL_UNITS_")) throw e;
      o.err(`${tag} BLOCKED: ${e.message}; nothing ran`);
      return { exit: e.code === ALL_UNITS_ERRORS.usage ? 2 : 1 };
    }
    args.splice(args.indexOf("--all-units-exception"), 2);
    o.out(`${tag} ALL UNITS EXCEPTION ${describeAllUnitsException(granted)}`);
    return {};
  }
  const sample = sampleAppOf({ o, root, git, commit: pinned.commit });
  if (sample) {
    o.out(`${tag} RightKit sample app ${sample}: built as an app, scoped to ${sample} (ci/sample-apps.json)`);
    return {};
  }
  o.err(`${tag} BLOCKED: RK_UNIT_NOT_NAMED: RightKit names its unit on every run: --unit <cargo:rightkit-name|npm:@rightkit/name>, --changed [--base <ref>] (changed units plus dependents, planned from the commit), --units-file <json written for this run>, or --all-units-exception <id> (Adrian's entry in ${ALL_UNITS_EXCEPTIONS_FILE}); a whole-repository run is never the default; nothing ran`);
  return { exit: 1 };
}

// NN-32 (GC-A32): a build failure after Class A is reported as a 6-field breakdown and the run STOPs until Adrian says go.
export const FAILURE_BREAKDOWN_FIELDS = Object.freeze(["what", "why", "avoidable", "whose-fault", "why-class-a-missed-it", "prevention"]);
export function failureBreakdownLines({ stage, to, commit, platform }) {
  const subject = `[${stage}] of --to ${to}${platform ? ` (${platform})` : ""} on ${String(commit ?? "").slice(0, 12)}`;
  const hint = { what: `${subject} failed after Class A passed (see the failing output above)`, why: "root cause not yet traced; trace it from the failing output before any rerun", avoidable: "to be judged from the root cause", "whose-fault": "to be named from the root cause", "why-class-a-missed-it": "name the Class A scan that should have caught it, or the missing scan", prevention: "name the Class A scan or rule that closes it" };
  return [`BREAKDOWN (6 fields; fill each before reporting):`, ...FAILURE_BREAKDOWN_FIELDS.map((f, i) => `BREAKDOWN ${i + 1}/6 ${f}: ${hint[f]}`), "STOP: no further gate run, build or CI until Adrian says go"];
}

// L16 (NN-26): the gate runs on main only. Judged once at the outer door for check, clippy, --unit and every --to stage;
// nested door runs (RK_GATE_RUN / a door snapshot) were judged by the outer run. A git failure refuses: it is never swallowed.
export function l16Refusal({ o, args, cwd }) {
  if (o.doorSnapshot || (o.env ?? {}).RK_GATE_RUN) return null;
  const git = (...a) => o.spawn("git", a, { cwd });
  const option = (name) => { const i = args.indexOf(name); return i < 0 ? undefined : args[i + 1]; };
  const head = git("rev-parse", "--abbrev-ref", "HEAD");
  if (failed(head)) return `L16: cannot read the checkout branch (${why(head)})`;
  const name = text(head).trim();
  const detached = name === "HEAD";
  let checkoutBranch = detached ? null : name;
  if (detached) {
    const sha = git("rev-parse", "--verify", "-q", "HEAD");
    const tip = git("rev-parse", "--verify", "-q", "refs/heads/main");
    if (!failed(sha) && !failed(tip) && text(sha).trim() && text(sha).trim() === text(tip).trim()) checkoutBranch = "main";
  }
  return mainOnlyProblem({ branch: detached ? null : name, env: o.env ?? {}, commitArg: option("--commit") ?? null, checkoutBranch });
}
const l16Gated = (args) => (args[0] === "clippy" || args[0] === "check" || args.includes("--to"))
  && !args.some((a) => ["--route", "--list", "--print-baseline", "--plan", "--version", "-v", "--help", "-h"].includes(a));

async function runStages(o, args, root, git, io) {
  const option = (name) => { const i = args.indexOf(name); return i < 0 ? undefined : args[i + 1]; };
  const tag = "rightkit-gate:";
  const to = option("--to");
  if (REMOVED_GATE_STAGES.has(to)) { o.err(removedStageRefusalMessage(to)); return 2; }
  const STAGE_EXPECTED_MS = { check: 300000, compile: 1800000, package: 600000, tool: 600000 };
  if (stagesTo(to)) o.out(`${tag} expected: ${expectedStageLine(stagesTo(to).map((name) => ({ name, expectedMs: STAGE_EXPECTED_MS[name] ?? 600000 })))} (cap: classA concurrency ${classAConcurrency({ totalMemBytes: os.totalmem() })} per app, 3 apps <=80% CPU/RAM)`);
  o.stageExpectedMs = STAGE_EXPECTED_MS;
  o.brokerKeyPart = compileRowKeyPart({ brokerProtocolVersion: BUILD_CONTROL_PROTOCOL });
  let stages = stagesTo(to);
  if (!stages) { o.err(`${tag} --to must be one of ${STAGES.join(", ")}${to === "tool" ? " (--to tool builds one named tool unit: --to tool --unit cargo:rightkit-qa or --to tool --unit cargo:rightkit-credentials)" : ""}`); return 2; }
  if (!STAGE_SOURCES[to]) { o.err(`${tag} BLOCKED: stage ${to} has no STAGE_SOURCES row naming its source; nothing ran`); return 2; }
  const platform = option("--platform");
  const tier = option("--tier");
  if (stages.includes("package") && !PLATFORMS.includes(platform)) { o.err(`${tag} --to ${to} needs --platform ${PLATFORMS.join("|")}`); return 2; }
  const mobile = MOBILE_PLATFORMS.has(platform);
  const hosted = o.env.GITHUB_ACTIONS === "true";
  let selected = null;
  if (!o.doorSnapshot && !hosted) {
    const snapModule = await import("../snapshot.mjs");
    try { selected = snapModule.resolveCommit(root, option("--commit") ?? "HEAD"); }
    catch (e) {
      if (o.routeProbe) return await runRouteProbe(o, args, root, git, { to, platform, stages, appDir: "." });
      o.err(`${tag} cannot resolve ${option("--commit") ?? "HEAD"} to a commit: ${e.message}`); return 2;
    }
  }
  const scopeCommit = o.doorSnapshot ? o.doorSnapshot.commit : selected ? selected.commit : text(git("rev-parse", "HEAD")).trim();
  const inventory = committedConfigDirs({ git, commit: scopeCommit });
  if (inventory.refusal) { o.err(`${tag} cannot read the app configuration of the selected commit: ${inventory.refusal}`); return 2; }
  let { appRoot, appDir } = appRootOf({ root, cwd: o.cwd, configDirs: inventory.dirs, soleNestedApp: Boolean(to && to !== "check") });
  const appDirArg = option("--app-dir");
  if (appDirArg !== undefined) {
    if (!inventory.dirs.has(appDirArg)) { o.err(`${tag} --app-dir ${appDirArg} names no committed right-release.config directory at ${scopeCommit.slice(0, 12)}`); return 2; }
    appDir = appDirArg; appRoot = appDir === "." ? root : path.join(root, ...appDir.split("/"));
  }
  if (o.routeProbe) return await runRouteProbe(o, args, root, git, { to, platform, stages, appDir });
  if (!o.doorSnapshot) {
    const whichRoute = (cmd) => { const r = o.spawn(o.platform === "win32" ? "where" : "which", [cmd]); return failed(r) ? [] : text(r).split(/\r?\n/).map((l) => l.trim()).filter(Boolean); };
    const routeExecutor = (o.resolveExecutor ?? gateResolveExecutor)({ env: o.env, platform: o.platform, exists: o.exists, which: whichRoute, readFile: o.readFile });
    let decided;
    try { decided = routePlan(o, { to, stages, executor: routeExecutor, stagePlatform: platform, appConfig: selected && to !== "check" ? routeAppConfig({ git, commit: selected.commit, appDir, platform: devTestPlatform(args) }) : null }); }
    catch (e) { o.err(`${tag} ${e.message}`); return 2; }
    if (decided.refusal) { o.err(`${tag} BLOCKED: ${decided.refusal.code}: ${decided.refusal.message}; nothing ran${decided.route === "snapshot" ? " and the checkout is never built" : ""}`); return 1; }
    if (decided.route === "snapshot" && !hosted) {
      const snapSync = await import("../snapshot.mjs");
      const mismatch = await declaredSnapshotRootRefusal(o, routeExecutor, o.snapshotRoot ?? snapSync.snapshotRoot({ platform: o.platform, env: o.env }));
      if (mismatch) { o.err(`${tag} BLOCKED: ${mismatch.code}: ${mismatch.message}; nothing ran`); return 1; }
    }
  }
  if (!o.doorSnapshot && !hosted) {
    const snap = await import("../snapshot.mjs");
    const buildSnapshotsAt = o.snapshotRoot ?? snap.snapshotRoot({ platform: o.platform, env: o.env });
    const snapshotsAt = to === "check" ? snap.classASnapshotRoot(buildSnapshotsAt) : buildSnapshotsAt;
    const taken = await takeRunLock({ o, checkout: root, snapshotsAt, commit: selected.commit, snap, tag, kind: String(to) });
    if (taken.exit !== undefined) return taken.exit;
    let started = false;
    try {
      let synced;
      try { synced = (o.syncSnapshot ?? snap.syncSnapshot)({ checkout: root, rev: selected.commit, root: snapshotsAt, lock: { held: taken.view } }); }
      catch (e) { o.err(`${tag} ${e.code === "error" ? "RK_CHECK_ERROR" : "BLOCKED"}: snapshot ${e.message}; nothing ran`); return e.code === "error" ? 2 : 1; }
      o.out(`${tag} snapshot ${synced.path} is commit ${synced.commit} tree ${synced.tree} (written=${synced.written} removed=${synced.removed} unchanged=${synced.unchanged})${synced.removedPaths?.length ? ` removed: ${synced.removedPaths.join(", ")}` : ""}${synced.coHeld ? " (co-held: verified without mutating)" : ""}`);
      if (synced.preservedDirs?.length) o.out(`${tag} preserved same-commit staged output dir(s): ${synced.preservedDirs.join(", ")}`);
      if (synced.identity) o.out(`${tag} source identity ${synced.identity.file}: ${synced.identity.written ? "written" : synced.identity.kept ? "kept" : `not written (${synced.identity.reason})`}`);
      started = true;
      const initialLedger = Array.isArray(synced.preservedEntries) && synced.preservedEntries.length
        ? synced.preservedEntries.map((e) => ({ ...e, kind: "generated", producer: { stage: "preserved", step: "sync" } }))
        : [];
      return await runStages({ ...o, snapshotLock: taken.view, doorSnapshot: { lock: taken.view, path: synced.path, commit: synced.commit, tree: synced.tree, root: snapshotsAt, ledger: { entries: initialLedger } } }, args, root, git, { ...io, snapshotLock: taken.view });
    } finally {
      releaseSeamLock({ o, release: taken.release, seamBody: started ? taken.body : null, tag });
    }
  }
  const ds = o.doorSnapshot ?? null;
  const commit = ds ? ds.commit : text(git("rev-parse", "HEAD")).trim();
  const tree = ds ? ds.tree : text(git("rev-parse", "HEAD^{tree}")).trim();
  const common = text(git("rev-parse", "--git-common-dir")).trim();
  if (!/^[0-9a-f]{40}$/.test(commit) || !tree || !common) { o.err(`${tag} cannot read HEAD and the git directory`); return 2; }
  const commonDir = path.resolve(root, common);
  const dirty = ds ? null : git("status", "--porcelain", "--untracked-files=no");
  if (!ds && (failed(dirty) || text(dirty).trim())) { o.err(`${tag} BLOCKED: the checkout differs from HEAD; every stage works on the commit, so commit or stash first`); return 1; }

  const which = (cmd) => { const r = o.spawn(o.platform === "win32" ? "where" : "which", [cmd]); return failed(r) ? [] : text(r).split(/\r?\n/).map((l) => l.trim()).filter(Boolean); };
  const executor = (o.resolveExecutor ?? gateResolveExecutor)({ env: o.env, platform: o.platform, exists: o.exists, which, readFile: o.readFile }); applyExecutorEnv(o, executor);
  if (executor.kind === "refuse") { o.err(`${tag} BLOCKED: ${executor.problem}`); return 1; }
  const versionStore = (() => { try { return path.join(gateRunsRoot({ env: o.env, platform: o.platform }), "tool-versions.json"); } catch { return null; } })();
  const versionAsked = (cmd, a) => rememberedVersion(cmd, a, { env: o.env, platform: o.platform, storeFile: o.spawn === defaultSpawn ? versionStore : null, run: (c, args) => { const r = o.spawn(c, args, { cwd: root }); return failed(r) ? null : text(r).trim().split(/\r?\n/)[0]; } });
  const version = (cmd, a) => (cmd === "pnpm" && a.length === 1 && a[0] === "--version"
    ? pnpmVersionAnswer({ cwd: root, env: o.env, remember: o.spawn === defaultSpawn, run: () => versionAsked(cmd, a) })
    : versionAsked(cmd, a));
  const listed = git("ls-tree", "-r", "--name-only", "-z", commit);
  const lockFiles = {};
  for (const f of failed(listed) ? [] : text(listed).split("\0").filter((x) => /(^|\/)(Cargo\.lock|pnpm-lock\.yaml)$/.test(x))) {
    const shown = git("show", `${commit}:${f}`); if (!failed(shown)) lockFiles[f] = text(shown);
  }
  const binding = bindingOf({
    tree, lockFiles, gate: "rightkit.stage-binding/2", executor: o.brokerException ? `${executor.kind}:exception:${o.brokerException.exceptionId}` : executor.kind,
    toolchain: { classA: { "cargo-deny": version("cargo-deny", ["--version"]), "cargo-audit": version("cargo-audit", ["--version"]), actionlint: version("actionlint", ["-version"]), shellcheck: version("shellcheck", ["--version"]) }, node: process.version, rustc: brokerToolchainOf(o, executor)?.rustc.version ?? version(executor.kind === "broker" && executor.cargo.length > 1 ? executor.cargo[0] : "rustc", executor.kind === "broker" && executor.cargo.length > 1 ? ["rustc", "-V"] : ["-V"]), pnpm: version("pnpm", ["--version"]) },
  });
  const receiptIn = option("--receipt-in");
  if (receiptIn !== undefined) {
    let imported = null;
    try { imported = JSON.parse(o.readFile(path.resolve(o.cwd, receiptIn))); } catch {  }
    if (imported?.brokerException) { o.err(`${tag} BLOCKED: --receipt-in ${receiptIn} was built outside the broker by exception ${imported.brokerException.exceptionId}; it is never taken as a broker-built receipt`); return 1; }
    if (!imported || imported.schema !== RECEIPT_SCHEMA || imported.commit !== commit || !sameSource(imported.binding, binding)) {
      o.err(`${tag} BLOCKED: --receipt-in ${receiptIn} is not a ${RECEIPT_SCHEMA} receipt for ${commit.slice(0, 12)} with this tree, these lockfiles and this gate`);
      return 1;
    }
    (o.writeReceipt ?? writeReceipt)({ commonDir, receipt: imported });
  }
  const previous = (o.readReceipt ?? readReceipt)({ commonDir, commit, app: appDir });
  const receipt = previous && sameBinding(previous.binding, binding) ? previous
    : previous && sameSource(previous.binding, binding) ? { ...previous, binding, stages: Object.fromEntries(Object.entries(previous.stages ?? {}).filter(([k]) => k !== "check" && k !== "compile")) }
      : { schema: RECEIPT_SCHEMA, commit, app: appDir, binding, stages: {} };
  if (o.brokerException) receipt.brokerException = o.brokerException;
  const receiptOut = option("--receipt-out");
  const save = () => {
    (o.writeReceipt ?? writeReceipt)({ commonDir, receipt });
    if (receiptOut !== undefined) o.writeFile(path.resolve(o.cwd, receiptOut), `${JSON.stringify(receipt, null, 2)}\n`);
  };

  const cli = fileURLToPath(new URL("../cli/right-release.mjs", import.meta.url));
  const sourceOf = ds ? sourceSplitOf({ root, ds, appDir }) : null;
  const rightRelease = async (stage, cliArgs, extraEnv = {}) => {
    const carrier = await carrierForChildren({ o, ds, root, git, executor, stage, tag, appDir });
    if (carrier.refusal) { o.err(`${tag} BLOCKED: ${carrier.refusal}; nothing ran`); return false; }
    const run = startRun({ commonDir, commit, tree, stage, ...(sourceOf ? { source: sourceOf } : {}) });
    let childOk = false;
    try {
      o.out(`${tag} [${stage}] right-release ${cliArgs.join(" ")}${sourceOf ? ` (from the snapshot ${ds.path})` : ""}`);
      const r = (o.spawnInherit ?? inheritLaunch)(process.execPath, [cli, ...cliArgs], { cwd: sourceOf ? snapshotAppRootOf(ds.path, appDir) : appRoot, env: carriedEnv(carrier, { ...o.env, ...run.env, ...(ds?.stagedEnv ?? {}) }, extraEnv) });
      childOk = r.status === 0;
    } finally { endRun(run); }
    const carriedOk = await carrier.finish({ stage });
    return childOk && carriedOk;
  };
  const rightReleaseFromCheckout = async (stage, cliArgs) => {
    const carrier = await carrierForChildren({ o, ds, root, git, executor, stage, tag, appDir });
    if (carrier.refusal) { o.err(`${tag} BLOCKED: ${carrier.refusal}; nothing ran`); return false; }
    const run = startRun({ commonDir, commit, tree, stage });
    let childOk = false;
    try {
      o.out(`${tag} [${stage}] right-release ${cliArgs.join(" ")} (from the primary checkout ${appRoot})`);
      const r = (o.spawnInherit ?? inheritLaunch)(process.execPath, [cli, ...cliArgs], { cwd: appRoot, env: carriedEnv(carrier, { ...o.env, ...run.env }) });
      childOk = r.status === 0;
    } finally { endRun(run); }
    const carriedOk = await carrier.finish({ stage });
    return childOk && carriedOk;
  };
  // The same call as rightRelease, without blocking the gate: it runs beside the stage the gate is in.
  const rightReleaseAsync = async (stage, cliArgs) => {
    const carrier = await carrierForChildren({ o, ds, root, git, executor, stage, tag, appDir });
    if (carrier.refusal) { o.err(`${tag} BLOCKED: ${carrier.refusal}; nothing ran`); return false; }
    const run = startRun({ commonDir, commit, tree, stage, ...(sourceOf ? { source: sourceOf } : {}) });
    let childOk = false;
    try {
      o.out(`${tag} [${stage}] right-release ${cliArgs.join(" ")}${sourceOf ? ` (from the snapshot ${ds.path})` : ""}, beside the check stage`);
      const options = { cwd: sourceOf ? snapshotAppRootOf(ds.path, appDir) : appRoot, env: carriedEnv(carrier, { ...o.env, ...run.env, ...(ds?.stagedEnv ?? {}) }), stdio: "inherit" };
      const child = stampChildLines ? spawnBackground(process.execPath, [STAMP_RELAY, process.execPath, cli, ...cliArgs], options) : spawnBackground(process.execPath, [cli, ...cliArgs], options);
      childOk = await new Promise((resolve) => { child.once("exit", (code) => resolve(code === 0)); child.once("error", () => resolve(false)); });
    } catch { childOk = false; } finally { endRun(run); }
    const carriedOk = await carrier.finish({ stage });
    return childOk && carriedOk;
  };
  // The package stage's `right-release build` starts once the compile stage's registry admission passed. It runs its own
  // admission, preflight and prebuild gates while the compile runs and parks at its start barrier; the gate releases it
  // when the compile stage closed, so only the close's proof and the release sit between the compile's last broker job
  // and the package's first (GATE-CONTRACT AA05). Any other way out stops it before it builds anything.
  let parkedPackage = null;
  const parkPackageBuild = async (extraEnv) => {
    const cliArgs = ["build", "--platform", platform];
    const carrier = await carrierForChildren({ o, ds, root, git, executor, stage: "package", tag, appDir });
    if (carrier.refusal) { o.out(`${tag} [compile] the package build is not started early (${carrier.refusal}); it starts when the package stage opens`); return null; }
    const run = startRun({ commonDir, commit, tree, stage: "package", ...(sourceOf ? { source: sourceOf } : {}) });
    const barrierDir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-package-barrier-"));
    const barrier = path.join(barrierDir, "start.json");
    const cwd = sourceOf ? snapshotAppRootOf(ds.path, appDir) : appRoot;
    const env = carriedEnv(carrier, { ...o.env, ...run.env, ...(ds?.stagedEnv ?? {}) }, { ...extraEnv, RIGHT_RELEASE_START_BARRIER: barrier, RIGHT_RELEASE_START_BARRIER_PID: String(process.pid) });
    let child;
    try {
      child = stampChildLines
        ? spawnBackground(process.execPath, [STAMP_RELAY, process.execPath, cli, ...cliArgs], { cwd, env, stdio: "inherit" })
        : spawnBackground(process.execPath, [cli, ...cliArgs], { cwd, env, stdio: "inherit" });
    } catch (error) {
      endRun(run); await carrier.finish({ stage: "package" }); fs.rmSync(barrierDir, { recursive: true, force: true });
      o.out(`${tag} [compile] the package build is not started early (${error.message}); it starts when the package stage opens`);
      return null;
    }
    o.out(`${tag} [package] right-release ${cliArgs.join(" ")} started early${sourceOf ? ` (from the snapshot ${ds.path})` : ""}; it parks at its start barrier until the compile stage closes`);
    let settled = false;
    let died = null;
    const exited = new Promise((resolve) => {
      const ended = (code) => {
        if (!settled && died === null) { died = `the early right-release ${cliArgs.join(" ")} ended (${code === null ? "it did not start" : `exit ${code}`}) before the compile stage released it`; o.err(`${tag} BLOCKED: [package] ${died}`); }
        resolve(code);
      };
      child.once("exit", ended); child.once("error", () => ended(null));
    });
    const say = (message) => writeFileAtomic(barrier, `${JSON.stringify(message)}\n`);
    const settle = async () => { endRun(run); fs.rmSync(barrierDir, { recursive: true, force: true }); return carrier.finish({ stage: "package" }); };
    return {
      failure: () => died,
      async release() {
        if (died !== null) { settled = true; await exited; await settle(); return false; }
        settled = true;
        carrier.know(Object.fromEntries(ds.carriedOutputs ?? []));
        say({ go: true, env: { ...(ds?.stagedEnv ?? {}) } });
        o.out(`${tag} [package] the parked right-release ${cliArgs.join(" ")} is released`);
        const code = await exited;
        const carriedOk = await settle();
        return code === 0 && carriedOk;
      },
      async stop(reason) {
        if (settled) return;
        settled = true;
        try { say({ stop: reason }); } catch {  }
        const kill = setTimeout(() => { try { child.kill(); } catch {  } }, 60000);
        await exited;
        clearTimeout(kill);
        await settle();
      },
    };
  };

  o.out(`${tag} --to ${to} for ${commit.slice(0, 12)}${appDir === "." ? "" : ` (app ${appDir})`}: ${stages.join(" -> ")}; executor ${executor.kind}`);
  const sidecarConfigsOf = () => committedSidecarConfigs({ o, git, commit, appDir, base: ds ? ds.path : root });
  const releaseRoot = root;
  // RK_GATE_IGNORE_SEALED=1 (set by app-acceptance-run for phase first only): earlier sealed releases of this commit are not reused, so the compile and package stages really run.
  const ignoreSealed = o.env?.RK_GATE_IGNORE_SEALED === "1";
  const sealedNow = !ignoreSealed && platform && receipt.stages.package?.ok ? (o.sealedFor ?? sealedFor)({ root: releaseRoot, commit, platform }) : null;
  const sealedIntact = Boolean(sealedNow && sealedNow.id === receipt.stages.package.sealed && sealedNow.digest === receipt.stages.package.manifestSha256);
  const existingSealed = ignoreSealed || !platform ? null : (() => { try { return (o.sealedFor ?? sealedFor)({ root: releaseRoot, commit, platform }); } catch { return null; } })();
  const earlyTier = to === "package" ? "release" : "compile";
  const tierAtLeast = (have, need) => have === "release" || need === "compile";
  const appScope = appDir === "." ? [] : ["--scope", appDir];
  const appPackageJson = () => { const shown = git("show", `${commit}:${appDir === "." ? "" : `${appDir}/`}package.json`); return failed(shown) ? null : text(shown); };
  const pinFloor = async (installed) => {
    if (executor.kind !== "broker" || !stages.includes("compile") || !ds) return null;
    const packageJsonText = appPackageJson();
    if (packageJsonText === null) return null;
    const { releasePinFloorProblem } = await import("../release-pin-floor.mjs");
    let installedVersion = null;
    if (installed) {
      for (const dir of new Set([snapshotAppRootOf(ds.path, appDir), ds.path])) {
        try { installedVersion = JSON.parse(fs.readFileSync(path.join(dir, "node_modules", "@rightkit", "release", "package.json"), "utf8")).version ?? null; break; } catch {  }
      }
    }
    return releasePinFloorProblem({ packageJsonText, installedVersion, where: appDir === "." ? "package.json" : `${appDir}/package.json` });
  };
  const phaseTimings = [];
  let doorRegistryAdmissionFile = null;
  let overrunTimer = null;
  // The compile stage's registry admission reads only the commit and the registries, so it runs beside the check stage;
  // the compile stage takes its verdict (and stops on its refusal) instead of starting it then.
  let earlyAdmission = null;
  const checkOnlyRun = to === "check" && stages.includes("check") && !stages.includes("compile");
  // A release admission reads the app's release config: a commit without one (a library or tool repository) has none to admit.
  const releaseConfigCommitted = ["right-release.config.mjs", "right-release.config.json"].some((name) => !failed(git("cat-file", "-e", `${commit}:${appDir === "." ? "" : `${appDir}/`}${name}`)));
  {
    const admitPlatform = platform ?? (o.platform === "win32" ? "win" : o.platform === "darwin" ? "mac" : null);
    // The compile stage below runs (and asks for the admission) unless the sealed set or an intact earlier compile stands in for it.
    const compileSkipped = (existingSealed && sealedIntact) || (!ignoreSealed && receipt.stages.compile?.ok && compileStageReuse({ outputsProblem: (o.compileReuseProblem ?? compileReuseProblem)(receipt.stages.compile, { env: o.env }), executorKind: executor.kind, stages, sealedIntact: sealedIntact || Boolean(existingSealed) }) === "skip");
    const compileRuns = stages.includes("check") && stages.includes("compile") && !compileSkipped;
    // A Class A run (--to check) takes the same live-registry verdict the compile stage takes, so a pin that is behind the registries (but not
    // behind the feed bundled in the gate, EC-05) fails Class A instead of the next compile (playr, playright 96d1070; rightkit#2053).
    const checkOnly = to === "check" && stages.includes("check") && !stages.includes("compile");
    if ((compileRuns || checkOnly) && releaseConfigCommitted && ds && executor.kind === "broker" && !o.spawnInherit && !o.runCompile && shouldRunPackageAdmission({ stages: checkOnly ? ["compile"] : stages, mobile, platform: admitPlatform })) {
      const file = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "rk-door-registry-")), "admission.json");
      earlyAdmission = { file, platform: admitPlatform, done: rightReleaseAsync("compile", ["build", "--platform", admitPlatform, "--registry-admission-out", file]) };
    }
  }
  try {
  for (const stage of stages) {
    if (stage === "compile" && existingSealed && sealedIntact) { o.out(`${tag} [compile] already passed for the sealed set ${existingSealed.id} (manifest ${existingSealed.digest.slice(0, 12)}); no rows are read again`); continue; }
    if (stage === "compile" && !ignoreSealed && receipt.stages.compile?.ok) {
      const outputsProblem = (o.compileReuseProblem ?? compileReuseProblem)(receipt.stages.compile, { env: o.env });
      const reuse = compileStageReuse({ outputsProblem, executorKind: executor.kind, stages, sealedIntact: sealedIntact || Boolean(existingSealed) });
      if (reuse === "rows") o.out(`${tag} [${stage}] already passed for this exact input and its outputs are intact; its rows are read again from the cache so the package stage knows each workspace's Cargo target`);
      else if (reuse === "skip") { o.out(`${tag} [${stage}] already passed for this exact input (commit, tree, lockfiles, gate, toolchain) and its outputs are intact`); continue; }
      if (outputsProblem && !sealedIntact) o.out(`${tag} [${stage}] the recorded compile no longer stands: ${outputsProblem}; running it again (warm)`);
    }
    if ((stage === "compile" || stage === "package") && sealedIntact) {
      o.out(`${tag} [${stage}] already passed for the sealed set ${sealedNow.id} (manifest ${sealedNow.digest.slice(0, 12)})`); continue;
    }
    if (stage === "package" && existingSealed) {
      o.out(`${tag} [package] sealed set ${existingSealed.id} already exists for this commit on ${platform} (manifest ${existingSealed.digest.slice(0, 12)}); reusing it, no build ran`);
      recordStageOutcome(receipt, stage, { ok: true, at: new Date().toISOString(), platform, sealed: existingSealed.id, manifestSha256: existingSealed.digest, reusedSealed: true });
      save(); continue;
    }
    if (ds && !(await openSnapshotStage({ o, ds, root, stage, tag }))) { recordStageOutcome(receipt, stage, { ok: false, at: new Date().toISOString(), snapshot: { path: ds.path, tree: ds.tree, intactAfter: false }, snapshotLock: ds.lock.token }); save(); o.err(`${tag} --to ${to} stopped before ${stage}: the snapshot is not the commit's bytes plus the ledger; nothing ran`); if (stage !== "check") for (const line of failureBreakdownLines({ stage, to, commit, platform })) o.err(`${tag} ${line}`); return 2; }
    let ok = false; const at = new Date().toISOString(); const stageStartedMs = Date.now(); let extra = {}; let directReceipt = null; let packageSigned = new Map();
    const stageTimer = { name: stage, startedAt: stageStartedMs, expectedMs: (o.stageExpectedMs ?? {})[stage] ?? 600000 };
    overrunTimer = setInterval(() => { for (const e of overrunEvents([stageTimer])) o.err(`${tag} [${stage}] OVERRUN: ${Math.round(e.overranMs / 1000)}s past expected ${Math.round(stageTimer.expectedMs / 1000)}s`); }, 30000);
    if (overrunTimer.unref) overrunTimer.unref();
    if (stage === "check") {
      { const problem = await pinFloor(false); if (problem) { o.err(`${tag} BLOCKED: ${problem.message}; no class A row ran and nothing compiled`); return 1; } }
      try {
        const packageJsonText = appPackageJson();
        if (packageJsonText !== null) {
          const { releasePinBehindHostNote } = await import("../release-pin-floor.mjs");
          const hostVersion = JSON.parse(fs.readFileSync(new URL("../package.json", import.meta.url), "utf8")).version;
          const note = releasePinBehindHostNote({ packageJsonText, hostVersion, where: appDir === "." ? "package.json" : `${appDir}/package.json` });
          if (note) o.out(`${tag} [check] note: ${note}`);
        }
      } catch {  }
      let appKnownFindings = false;
      let appFreshPass = false;
      const checkOut = (m) => { const line = String(m); if (/known finding\(s\) in /.test(line) || /cached pass/.test(line)) appKnownFindings = true; else if (/check: [0-9a-f]{12} passed \d+ rules \(/.test(line)) appFreshPass = true; return (io.out ?? o.out)(m); };
      ok = (await (o.runCheck ?? (() => main(["check", "--commit", ds ? commit : "HEAD", "--full-a", ...(ds ? ["--snapshot", ds.path] : []), ...appScope, "--rule-tier", earlyTier], { ...io, out: checkOut, cwd: root, ...(ds ? { snapshotLock: ds.lock, snapshotLedger: ds.ledger?.entries ?? [] } : {}) })))(earlyTier)) === 0;
      if (ok && ds && appFreshPass && !appKnownFindings) {
        // The app check just passed on this tree with no baseline-known findings, so the child right-release calls
        // (which refuse known findings of BUILD_REFUSES rules) need not run it again.
        try {
          const { guardVerdict } = await import("../guard-verdict.mjs");
          const { BUILD_REFUSES } = await import("../app-check.mjs");
          for (const t of earlyTier === "release" ? ["release", "compile"] : ["compile"]) guardVerdict({ commonDir, tree, tier: t, refuse: BUILD_REFUSES })?.pass();
        } catch (e) { o.out(`${tag} [check] note: the app-check verdict was not primed for the child calls (${e.message}); they run it themselves`); }
      }
      if (ok) {
        const planted = [
          { path: "src/x.test.mjs", text: "test()" }, { path: "src/a.mjs", text: "// EN-EXCEPTION" },
          { path: "src/a.mjs", text: "seed_users()" }, { path: "src/a.mjs", text: "--remote-debugging-port=9333" },
          { path: "src/a.mjs", text: "PULSE_QA_X=1" }, { path: "crates/journey/a.mjs", text: "eval(x)" },
          { path: "app-acceptance-lines.mjs", text: "x", appOwned: true },
        ];
        const detected = new Set(scanEnforcement(planted, { journeyCrates: new Set(["crates/journey"]) }).map((f) => f.id));
        const missing = EN_RULES.map((r) => r.id).filter((id) => !detected.has(id));
        if (missing.length) { o.err(`${tag} BLOCKED: [check] EN scanner self-check failed, planted cases not detected: ${missing.join(", ")}`); ok = false; }
        else o.out(`${tag} [check] EN1-EN7 scanner self-check passed (planted cases detected)`);
        if (ok) {
          // The planted cases prove the scanner works; this scans the commit's actual files. Advisory in Step 1, blocking once
          // RK_GATE_EN_BLOCKING=1 (Step 3 toggle).
          const enMode = o.env.RK_GATE_EN_BLOCKING === "1" ? "blocking" : "advisory";
          const enListed = git("ls-tree", "-r", "--name-only", "-z", ds ? commit : "HEAD");
          if (failed(enListed)) { o.err(`${tag} BLOCKED: [check] EN scan cannot list the commit's files: ${why(enListed)}`); ok = false; }
          else {
            const enFiles = text(enListed).split("\0").filter(Boolean).filter((f) => appDir === "." || f === appDir || f.startsWith(`${appDir}/`));
            const en = scanSnapshotEnforcement({ root: ds ? ds.path : root, files: enFiles, mode: enMode, appOwned: !rightkitIdentityAt(git, ds ? commit : "HEAD") });
            const say = enMode === "blocking" ? o.err : o.out;
            for (const line of en.lines.slice(0, 50)) say(`${tag} [check] ${enMode === "blocking" ? "BLOCKED: " : "advisory: "}${line}`);
            o.out(`${tag} [check] EN scan of the commit's files (${enMode}): ${en.scanned} scanned, ${en.findings.length} finding(s), ${en.unreadable.length} unreadable`);
            if (!en.ok) ok = false;
          }
        }
      }
      extra = { ruleTier: earlyTier };
    }
    else if (stage === "compile") {
      { const problem = await pinFloor(true); if (problem) { o.err(`${tag} BLOCKED: ${problem.message}; nothing compiled`); for (const line of failureBreakdownLines({ stage, to, commit, platform })) o.err(`${tag} ${line}`); return 1; } }
      const sidecarConfigs = sidecarConfigsOf();
      ok = true;
      // Registry pin checks run on --to compile too: without --platform the host's own platform is admitted.
      const admitPlatform = platform ?? (o.platform === "win32" ? "win" : o.platform === "darwin" ? "mac" : null);
      const wantsAdmission = releaseConfigCommitted && shouldRunPackageAdmission({ stages, mobile, platform: admitPlatform });
      const admissionDryRun = async (when) => {
        o.out(`${tag} [compile] release admission dry-run for ${admitPlatform} ${when} (right-release build --platform ${admitPlatform} --dry-run)`);
        if (!await rightRelease(stage, ["build", "--platform", admitPlatform, "--dry-run"], { RK_ADMISSION_STAGE: "compile" })) { o.err(`${tag} BLOCKED: [compile] the release admission (pin freshness, host tools, credentials, signing hosts) refused ${admitPlatform}; nothing compiled`); return false; }
        return true;
      };
      const admissionAfterStaging = wantsAdmission && executor.kind === "broker" && Boolean(ds);
      if (wantsAdmission && !admissionAfterStaging) ok = await admissionDryRun("before any compile");
      if (ok && wantsAdmission && admissionAfterStaging && earlyAdmission?.platform === admitPlatform) {
        o.out(`${tag} [compile] registry admission for ${admitPlatform}: taking the verdict of the call started beside the check stage`);
        const early = earlyAdmission; earlyAdmission = null;
        if (await early.done) doorRegistryAdmissionFile = early.file;
        else { o.err(`${tag} BLOCKED: [compile] the registry admission (pin freshness against the registries; signing secrets in the environment) refused ${admitPlatform}; nothing compiled`); ok = false; }
      } else if (ok && wantsAdmission && admissionAfterStaging) {
        const file = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "rk-door-registry-")), "admission.json");
        o.out(`${tag} [compile] registry admission for ${admitPlatform} before any compile (right-release build --platform ${admitPlatform} --registry-admission-out)`);
        if (await rightRelease(stage, ["build", "--platform", admitPlatform, "--registry-admission-out", file])) doorRegistryAdmissionFile = file;
        else { o.err(`${tag} BLOCKED: [compile] the registry admission (pin freshness against the registries; signing secrets in the environment) refused ${admitPlatform}; nothing compiled`); ok = false; }
      }
      if (ok && doorRegistryAdmissionFile && stages.includes("package") && platform === admitPlatform && !existingSealed && !o.spawnInherit) {
        parkedPackage = await parkPackageBuild({ ...buildNumberOf({ o, git, commit, tag }), RK_DOOR_REGISTRY_ADMISSION: doorRegistryAdmissionFile });
      }
      // Phase 1 also covers an app with no sidecar config whose Tauri crate binds a frontendDist: its web assets must exist before any compile.
      const frontendDistBound = () => {
        if (!ds) return false;
        try {
          const tl = git("ls-tree", "-r", "--name-only", "-z", commit);
          if (failed(tl)) return false;
          const confDirs = new Set(text(tl).split("\0").filter((f) => /(^|\/)(tauri\.conf\.json5?|Tauri\.toml)$/.test(f) && (appDir === "." || f.startsWith(`${appDir}/`))).map((f) => path.posix.dirname(f)));
          return [...confDirs].some((dir) => sidecarBoundCrate({ dir: path.join(ds.path, ...(dir === "." ? [] : dir.split("/"))), exists: o.exists, readFile: o.readFile }).bound);
        } catch { return false; }
      };
      // GC-A35: the sidecar cargo builds go to the broker first; web-build and windows-identity then run here while it works.
      // AA04: when a clippy/doc pass runs first, the warm-up starts beside it, parked, and is released as that pass's last broker job
      // is under way, so the broker never waits on the warm-up's startup (Pulse Tier 1 t8: pulse-windows 9.0 s after idle).
      const prePass = ok && ds && (sidecarConfigs.length > 0 || frontendDistBound()) && !o.runCompile;
      const warmable = ok && ds && sidecarConfigs.length > 0 && !o.runCompile;
      let sidecarWarm = warmable && prePass ? await startSidecarWarmups({ o, ds, root, git, configs: sidecarConfigs, appDir, cli, commonDir, commit, tree, stage, executor, parked: true }) : null;
      if (prePass) {
        o.out(`${tag} [compile] running non-sidecar clippy/doc checks before staging web assets and sidecars`);
        try {
          ok = (await main(["--all", "--commit", commit, "--snapshot", ds.path, ...appScope], { ...io, cwd: root, readStdin: () => "", snapshotLock: ds.lock, classAEarlier: true, preSidecarFastDiag: true, seamScope: appDir === "." ? null : [appDir], snapshotLedger: ds.ledger?.entries ?? [], ...(sidecarWarm ? { onClassBSent: () => sidecarWarm.open() } : {}) })) === 0;
        } catch (error) { if (sidecarWarm) await sidecarWarm.settle({ stop: true }); throw error; }
        if (sidecarWarm) { if (ok) sidecarWarm.open(); else { await sidecarWarm.settle({ stop: true }); sidecarWarm = null; } }
      }
      if (!sidecarWarm && warmable && ok) sidecarWarm = await startSidecarWarmups({ o, ds, root, git, configs: sidecarConfigs, appDir, cli, commonDir, commit, tree, stage, executor });
      const journeyOwed = { planned: [], binaries: [] };
      let compiledDirs = []; let compiledBins = null; let qualifyOwed = []; let limitedEvidence = [];
      const reportOutputs = (dirs, bins = null, byCargoDir = []) => {
        compiledDirs = [...dirs]; compiledBins = bins;
        if (!ds) return;
        let checkoutReal = root; try { checkoutReal = fs.realpathSync.native(root); } catch {  }
        for (const [cargoDir, dir] of byCargoDir) {
          const key = path.join(checkoutReal, ...(cargoDir === "." ? [] : cargoDir.split("/")));
          if (!ds.carriedOutputs?.has(key)) (ds.carriedOutputs ??= new Map()).set(key, dir);
        }
      };
      const compileArgv = ds ? ["--all", "--commit", commit, "--snapshot", ds.path, ...appScope] : ["--all"];
      const compileIo = (extra = {}) => ({ ...io, cwd: root, readStdin: () => "", ...(ds ? { snapshotLock: ds.lock, classAEarlier: true, seamScope: appDir === "." ? null : [appDir], snapshotLedger: ds.ledger?.entries ?? [], onCompileLedger: (entries) => { ds.compileAdmitted = entries; }, onDirectReceipt: (r) => { directReceipt = r; }, onCompileOutputs: reportOutputs, onJourneyBinaries: (v) => { journeyOwed.planned = v.planned; journeyOwed.binaries = v.binaries; }, onDependenciesInstalled: (installedAt) => { (ds.stagedEnv ??= {}).RK_GATE_DEPS_INSTALLED = installedAt; }, onQualifyOwed: (list) => { qualifyOwed = list; }, onLimitedEvidence: (list) => { limitedEvidence = list; } } : {}), ...extra });
      // GC-A35: on a broker host the app compile pass starts as soon as the web build is done. It plans, checks the snapshot,
      // prepares dependencies and looks up its rows while windows-identity, the sidecar builds and the staging run, and sends
      // nothing until they end (`dispatchGate`); its lines are held and printed after the staging's, so the evidence keeps its order.
      let early = null;
      const startEarlyCompile = () => {
        let open; const gate = new Promise((resolve) => { open = resolve; });
        const held = []; let flushed = false;
        const say = (kind) => (line) => { if (flushed) (kind === "err" ? o.err : o.out)(line); else held.push([kind, line]); };
        const state = { ended: false, code: null };
        state.run = main(compileArgv, compileIo({ out: say("out"), err: say("err"), dispatchGate: gate }));
        state.run.then((code) => { state.ended = true; state.code = code; }, () => { state.ended = true; state.code = 1; });
        state.release = (go) => { open(go); if (!flushed) { flushed = true; for (const [kind, line] of held.splice(0)) (kind === "err" ? o.err : o.out)(line); } };
        return state;
      };
      const earlyFailed = () => Boolean(early?.ended && early.code !== 0);
      let webAndIdentity = false;
      let stagedBeside = false;
      try {
      try {
      if (ok && parkedPackage?.failure()) ok = false;
      if (ok && ds) ok = await stageWebBuildOnce({ o, ds, root, git, appDir, cli, commonDir, commit, tree, stage, executor });
      if (ok && ds && !o.runCompile && executor.kind === "broker") early = startEarlyCompile();
      if (ok && parkedPackage?.failure()) ok = false;
      if (ok && ds) ok = await stageWindowsIdentityOnce({ o, ds, root, git, appDir, cli, commonDir, commit, tree, stage, executor });
      webAndIdentity = true;
      // AA04 (Pulse Tier 1 t8): the staging starts here, beside the warm-up's builds still running, and stages each sidecar as its
      // build lands, so the broker's last build is followed by one sidecar's staging, not all of them (3.4 s in t8).
      if (ok && earlyFailed()) ok = false;
      if (ok && parkedPackage?.failure()) ok = false;
      if (ok && ds && sidecarWarm?.pids?.size) { ok = await stageSidecarsOnce({ o, ds, root, git, configs: sidecarConfigs, appDir, cli, commonDir, commit, tree, stage, executor, warmPids: sidecarWarm.pids }); stagedBeside = true; }
      } finally { if (sidecarWarm) await sidecarWarm.settle({ stop: !webAndIdentity || !ok || earlyFailed() }); }
      if (ok && earlyFailed()) ok = false;
      if (ok && parkedPackage?.failure()) ok = false;
      if (!stagedBeside) {
        if (ok && ds) ok = await stageSidecarsOnce({ o, ds, root, git, configs: sidecarConfigs, appDir, cli, commonDir, commit, tree, stage, executor });
        else for (const config of ok ? sidecarConfigs : []) if (!await rightRelease(stage, ["stage-sidecar", "--config", path.join(root, config)])) { ok = false; break; }
      }
      if (ok && parkedPackage?.failure()) ok = false;
      if (ok && admissionAfterStaging) {
        let appWorkspaces = [];
        try { appWorkspaces = Object.entries(await snapshotCargoWorkspaces({ git, ds, root })).filter(([dir]) => appDir === "." || dir === appDir || dir.startsWith(`${appDir}/`)).map(([, checkout]) => checkout); } catch { appWorkspaces = []; }
        const uncovered = appWorkspaces.filter((w) => !ds.carriedOutputs?.has(w));
        if (ds.carriedOutputs?.size && uncovered.length === 0) ok = await admissionDryRun("after the sidecars were staged, before the app compiles");
        else o.out(`${tag} [compile] release admission dry-run skipped here: no broker receipt names the Cargo target of ${uncovered.length ? uncovered.map((w) => path.relative(root, w).replaceAll("\\", "/") || ".").join(", ") : "the app"} yet; the package stage's build runs the same admission rows at its start`);
      }
      } catch (error) { if (early) { early.release(false); await early.run.catch(() => 1); } throw error; }
      if (early) { early.release(ok); const code = await early.run; ok = ok && code === 0; }
      else if (ok) ok = (await (o.runCompile ?? (() => main(compileArgv, compileIo())))({ reportOutputs })) === 0;
      if (ok && parkedPackage?.failure()) ok = false;
      if (directReceipt) extra = { ...extra, direct: directReceipt };
      if (qualifyOwed.length) extra = { ...extra, qualifyOwed };
      if (limitedEvidence.length) extra = { ...extra, limitedEvidence };
      // AA04: on a broker host that goes on to package, the census decides nothing and would hold the broker idle (gate-stages.mjs).
      const censusSkip = executor.kind === "broker" && stages.includes("package") ? "a broker host whose run goes on to the package stage: the census decides nothing there" : null;
      if (ok) extra = { ...extra, outputs: compileOutputsRecord({ dirs: compiledDirs, env: o.env, builtBins: compiledBins, skip: censusSkip }) };
      if (ok && journeyOwed.planned.length) {
        // GC-I10: the receipt records the e2e/journey test executables this compile actually produced (path + SHA-256), not the app's own bins.
        const entries = journeyReceiptEntries(journeyOwed.binaries.map((x) => x.executable));
        const problem = journeyBinariesProblem(entries);
        if (problem) { o.err(`${tag} BLOCKED: [compile] ${problem}; ${journeyOwed.planned.length} e2e/journey scan(s) were planned`); ok = false; }
        else extra = { ...extra, journeyBinaries: entries };
      }
      if (ok && ds && directReceipt?.declaredInputDigests) {
        const { declaredInputProblems } = await import("../stage-ledger.mjs");
        const { judgeCompileInputs } = await import("../compile-inputs.mjs");
        const bad = declaredInputProblems({ snapshot: ds.path, entries: ds.ledger?.entries ?? [], receiptDigests: directReceipt.declaredInputDigests, judge: (dir) => judgeCompileInputs(dir) });
        if (bad.length) { for (const p of bad.slice(0, 10)) o.err(`${tag} RK_CHECK_ERROR: [compile] ${p}`); ok = false; }
      }
    }
    else if (stage === "package") {
      ok = true;
      if (ds) ok = await stageWebBuildOnce({ o, ds, root, git, appDir, cli, commonDir, commit, tree, stage, executor });
      if (ok && ds) ok = await stageWindowsIdentityOnce({ o, ds, root, git, appDir, cli, commonDir, commit, tree, stage, executor });
      if (ok && ds) {
        const packageConfigs = sidecarConfigsOf();
        const packageTarget = await packageSidecarTarget({ o, ds, configs: packageConfigs });
        ok = await stageSidecarsOnce({ o, ds, root, git, configs: packageConfigs, appDir, cli, commonDir, commit, tree, stage, executor, target: packageTarget });
      }
      let packagePin = { dir: null };
      if (ok && ds && executor.kind !== "broker") {
        packagePin = await cargoOutputPinForScope({ o, git, root, commit, executor, snapshot: ds.path, ...(appDir === "." ? {} : { scopeDirs: [appDir] }) });
        if (packagePin.refusal) { o.err(`${tag} BLOCKED: RK_SNAPSHOT_OUTPUT_UNPINNED: [package] ${packagePin.refusal}; nothing was built`); ok = false; }
        else if (packagePin.dir) o.out(`${tag} [package] output directory for the Cargo workspace: ${packagePin.dir} (the checkout's)`);
      }
      let packageMulti = null;
      if (ok && packagePin.dirs?.length > 1) {
        const builtWorkspaces = [...new Set(sidecarConfigsOf().map((c) => path.posix.dirname(String(c).replaceAll("\\", "/"))))];
        packageMulti = await bindUnitCargo({ o, git, root, ds, executor, which: whichIn(o), onlyWorkspaces: builtWorkspaces, ...(appDir === "." ? {} : { scopeDirs: [appDir] }) });
        if (packageMulti.refusal) { o.err(`${tag} BLOCKED: RK_SNAPSHOT_OUTPUT_UNPINNED: [package] ${packageMulti.refusal}; nothing was built`); ok = false; }
        else if (packageMulti.note) o.out(`${tag} [package] ${packageMulti.note}`);
      }
      const packageEnv = packagePin.dir ? { CARGO_TARGET_DIR: packagePin.dir } : (packageMulti?.env ?? {});
      const packageBuildNumber = ok && ds && !parkedPackage ? buildNumberOf({ o, git, commit, tag }) : {};
      if (parkedPackage) {
        const parked = parkedPackage; parkedPackage = null;
        if (ok) ok = await parked.release();
        else await parked.stop("the package stage refused before its build");
      } else ok = ok && await rightRelease(stage, ["build", "--platform", platform], { ...packageEnv, ...packageBuildNumber, ...(doorRegistryAdmissionFile ? { RK_DOOR_REGISTRY_ADMISSION: doorRegistryAdmissionFile } : {}) });
      const sealed = ok ? (o.sealedFor ?? sealedFor)({ root: releaseRoot, commit, platform }) : null;
      if (ok && !sealed) { o.err(`${tag} [package] the build reported success but sealed nothing for ${commit.slice(0, 8)} on ${platform}`); ok = false; }
      if (sealed) extra = { platform, sealed: sealed.id, manifestSha256: sealed.digest };
      if (ds && platform === "win") {
        try {
          const stateBase = path.join(releaseRoot, ".right-release", "state");
          const ids = sealed ? [sealed.id] : fs.readdirSync(stateBase).filter((id) => id.endsWith(`-${commit.slice(0, 8)}`)).sort();
          for (const id of ids) for (const receiptName of ["external-bin.json", "package-hook-signed.json"]) for (const [k, v] of packageSignedInPlace({ ds, receipt: path.join(stateBase, id, "windows", receiptName) })) packageSigned.set(k, v);
          await assertSignedInPlaceSigned(o, ds.path, packageSigned);
        } catch (e) { if (ok) o.err(`${tag} RK_CHECK_ERROR: [package] ${e.message}`); ok = false; packageSigned = new Map(); }
      }
      try { packageMulti?.cleanup?.(); } catch {  }
      if (ok && sealed && ds && (packagePin.dir || packagePin.dirs?.length > 1)) {
        let recorded = null;
        try { recorded = JSON.parse(String(o.readFile(sealed.manifest))).boundTargets ?? null; } catch { recorded = null; }
        const { crossCheckBoundTargets, SPLIT_TARGET_DRIFT_CODE } = await import("../release-artifact-path.mjs");
        const drift = crossCheckBoundTargets({ recorded, expected: packagePin.dirs });
        if (drift.length) {
          for (const problem of drift.slice(0, 10)) o.err(`${tag} ${SPLIT_TARGET_DRIFT_CODE}: [package] ${problem}`);
          const closedDrift = await closeSnapshotStage({ o, ds, root, stage, step: stage, tag });
          recordStageOutcome(receipt, stage, { ok: false, at, voided: SPLIT_TARGET_DRIFT_CODE, ...extra, snapshot: { path: ds.path, tree: ds.tree, intactAfter: closedDrift.ok }, snapshotLock: ds.lock.token });
          save();
          o.err(`${tag} --to ${to} stopped at ${stage}: ${SPLIT_TARGET_DRIFT_CODE}; the sealed set is void and nothing after it ran`);
          for (const line of failureBreakdownLines({ stage, to, commit, platform })) o.err(`${tag} ${line}`);
          return 2;
        }
      }
      if (ok && sealed && ds && executor.kind === "broker") {
        let recorded = null;
        try { recorded = JSON.parse(String(o.readFile(sealed.manifest))).boundTargets ?? null; } catch { recorded = null; }
        const { crossCheckBoundTargets, SPLIT_TARGET_DRIFT_CODE } = await import("../release-artifact-path.mjs");
        const owed = Object.keys(await snapshotCargoWorkspaces({ git, ds, root })).length > 0;
        const want = [...(ds.carriedByStage?.[stage] ?? [])];
        let drift = [];
        if (owed) {
          if (!Array.isArray(recorded) || !recorded.length) drift = ["the sealed manifest records no bound Cargo target; a broker host's package stage binds the output directory its carried build's receipt named"];
          else if (!want.length) drift = ["no verified receipt of this package stage names an output directory, so the recorded target cannot be checked"];
          else drift = crossCheckBoundTargets({ recorded, expected: want });
        }
        if (drift.length) {
          for (const problem of drift.slice(0, 10)) o.err(`${tag} ${SPLIT_TARGET_DRIFT_CODE}: [package] ${problem}`);
          const closedDrift = await closeSnapshotStage({ o, ds, root, stage, step: stage, tag });
          recordStageOutcome(receipt, stage, { ok: false, at, voided: SPLIT_TARGET_DRIFT_CODE, ...extra, snapshot: { path: ds.path, tree: ds.tree, intactAfter: closedDrift.ok }, snapshotLock: ds.lock.token });
          save();
          o.err(`${tag} --to ${to} stopped at ${stage}: ${SPLIT_TARGET_DRIFT_CODE}; the sealed set is void and nothing after it ran`);
          for (const line of failureBreakdownLines({ stage, to, commit, platform })) o.err(`${tag} ${line}`);
          return 2;
        }
      }
    }
    if (ds) {
      const closed = await closeSnapshotStage({ o, ds, root, stage, step: stage, tag, signedInPlace: packageSigned });
      const { receiptLedger } = await import("../stage-ledger.mjs");
      extra = { ...extra, snapshot: { path: ds.path, tree: ds.tree, intactAfter: closed.ok, ledger: receiptLedger(closed.entries) }, snapshotLock: ds.lock.token };
      if (!closed.ok) { recordStageOutcome(receipt, stage, { ok: false, at, ...extra }); save(); o.err(`${tag} --to ${to} stopped at ${stage}: the result covers no known bytes`); if (stage !== "check") for (const line of failureBreakdownLines({ stage, to, commit, platform })) o.err(`${tag} ${line}`); return 2; }
    }
    recordStageOutcome(receipt, stage, { ok, at, ...extra });
    save();
    clearInterval(overrunTimer); overrunTimer = null;
    for (const e of overrunEvents([stageTimer], Date.now())) o.err(`${tag} [${stage}] OVERRUN at end: ${Math.round(e.overranMs / 1000)}s past expected`);
    phaseTimings.push(`${stage} ${seconds(Date.now() - stageStartedMs)}${ok ? "" : " (failed)"}`);
    o.out(`${tag} [${stage}] ${ok ? "passed" : "failed"} in ${seconds(Date.now() - stageStartedMs)}`);
    if (!ok) {
      o.err(`${tag} --to ${to} stopped at ${stage}: nothing after it ran; phase timings: ${phaseTimings.join(", ")}`);
      if (stage !== "check") for (const line of failureBreakdownLines({ stage, to, commit, platform })) o.err(`${tag} ${line}`);
      return 1;
    }
  }
  if (earlyAdmission && checkOnlyRun) {
    const early = earlyAdmission; earlyAdmission = null;
    if (!await early.done) { o.err(`${tag} BLOCKED: [check] the registry admission (pin freshness against the live registries, the verdict --to compile takes) refused ${early.platform}; update the pins, commit, then check again`); return 1; }
    o.out(`${tag} [check] registry admission for ${early.platform} passed (the verdict --to compile takes)`);
  }
  } finally {
    if (overrunTimer) clearInterval(overrunTimer);
    if (parkedPackage) { const parked = parkedPackage; parkedPackage = null; await parked.stop("the gate run ended before the package stage released it"); }
    if (earlyAdmission) { const early = earlyAdmission; earlyAdmission = null; await early.done; }
  }
  o.out(`${tag} --to ${to} passed:${stages.join(", ")}; phase timings: ${phaseTimings.join(", ") || "none ran"}`);
  return 0;
}

const PUBLISHER_REPO = "bogusyogi/rightkit";
function stageForPublisher(o, args, root, git) {
  const option = (name) => { const i = args.indexOf(name); return i < 0 ? undefined : args[i + 1]; };
  const tag = "rightkit-gate:";
  const platform = option("--platform");
  const tier = option("--tier");
  if (!["mac", "win"].includes(platform)) { o.err(`${tag} stage needs --platform mac|win`); return 2; }
  if (tier !== undefined && !["patch", "update"].includes(tier)) { o.err(`${tag} stage --tier must be patch or update`); return 2; }
  const commit = text(git("rev-parse", "HEAD")).trim();
  const common = text(git("rev-parse", "--git-common-dir")).trim();
  if (!/^[0-9a-f]{40}$/.test(commit) || !common) { o.err(`${tag} cannot read HEAD and the git directory`); return 2; }
  const commonDir = path.resolve(root, common);
  const inventory = committedConfigDirs({ git, commit });
  if (inventory.refusal) { o.err(`${tag} cannot read the app configuration of ${commit.slice(0, 12)}: ${inventory.refusal}`); return 2; }
  const { appRoot, appDir } = appRootOf({ root, cwd: o.cwd, configDirs: inventory.dirs });
  const receipt = (o.readReceipt ?? readReceipt)({ commonDir, commit, app: appDir });
  const pack = receipt?.stages?.package;
  const releaseRoot = root;
  const sealed = pack?.ok ? (o.sealedFor ?? sealedFor)({ root: releaseRoot, commit, platform }) : null;
  if (!pack?.ok || pack.platform !== platform || !sealed || sealed.id !== pack.sealed || sealed.digest !== pack.manifestSha256) {
    o.err(`${tag} BLOCKED: stage needs this host's receipt for ${commit.slice(0, 12)} with package passed on ${platform} and the sealed set unchanged; run rightkit-gate --to package --platform ${platform} first`);
    return 1;
  }
  // The gate ends at package (NN-5): installed QA runs outside it and writes the L18 QA receipt, which the publisher requires and binds to the sealed package digest.
  const qaReceiptFile = option("--qa-receipt") ? path.resolve(o.cwd, option("--qa-receipt")) : null;
  const qaProblem = qaReceiptFileProblem(qaReceiptFile, { sealedPackageSha256: sealed.digest });
  if (qaProblem) { o.err(`${tag} BLOCKED: ${qaProblem}; nothing was staged`); return 1; }
  const releaseTag = `rightkit-staging-${receiptKey(commit, appDir)}`;
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "rightkit-stage-"));
  try {
    const receiptFile = path.join(work, `receipt-${platform}.json`);
    fs.writeFileSync(receiptFile, `${JSON.stringify(receipt, null, 2)}\n`);
    const archive = path.join(work, `sealed-${platform}.tar.gz`);
    const tar = o.spawn("tar", ["-czf", archive, "-C", releaseRoot, path.join(".right-release", "sealed", sealed.id, platformDirOf(platform))]);
    if (failed(tar)) { o.err(`${tag} could not pack ${sealed.id}/${platform}`); return 1; }
    const gh = (...a) => o.spawn("gh", a, { cwd: root });
    if (failed(gh("release", "view", releaseTag))) {
      const made = gh("release", "create", releaseTag, "--draft", "--target", commit, "--title", `staging ${commit.slice(0, 12)}`, "--notes", "Sealed and qualified sets for the trusted publisher; not a release.");
      if (failed(made)) { o.err(`${tag} could not create the draft ${releaseTag}: ${text(made).trim()}`); return 1; }
    }
    const qaAsset = path.join(work, `qa-receipt-${platform}.json`);
    fs.copyFileSync(qaReceiptFile, qaAsset);
    const up = gh("release", "upload", releaseTag, archive, receiptFile, qaAsset, "--clobber");
    if (failed(up)) { o.err(`${tag} could not upload to ${releaseTag}: ${text(up).trim()}`); return 1; }
    o.out(`${tag} staged ${sealed.id}/${platform} (manifest ${sealed.digest.slice(0, 12)}) in draft ${releaseTag}`);
    if (tier) {
      const slug = text(gh("repo", "view", "--json", "nameWithOwner", "-q", ".nameWithOwner")).trim();
      const run = gh("workflow", "run", "publish-app.yml", "-R", PUBLISHER_REPO, "-f", `app=${slug}`, "-f", `app_dir=${appDir}`, "-f", `source_revision=${commit}`, "-f", `tier=${tier}`, "-f", `platforms=${platform}`);
      if (!slug || failed(run)) { o.err(`${tag} staged, but could not dispatch ${PUBLISHER_REPO} publish-app.yml: ${text(run).trim()}`); return 1; }
      o.out(`${tag} dispatched ${PUBLISHER_REPO} publish-app.yml for ${slug}@${commit.slice(0, 12)} (${platform}, ${tier}); the publisher re-runs class A, verifies the receipt and the bytes, then uploads`);
    }
    return 0;
  } finally { fs.rmSync(work, { recursive: true, force: true }); }
}

async function walkDoorSnapshot(o, ds, root, { scope = null } = {}) {
  const snap = await import("../snapshot.mjs");
  const cacheKey = `${root}\0${ds.commit}\0${o.platform}`;
  if (!ds._walkMeta || ds._walkMeta.key !== cacheKey) {
    const entries = (o.treeEntries ?? snap.treeEntries)(root, ds.commit);
    ds._walkMeta = { key: cacheKey, tracked: new Set(entries.map((e) => e.path)), dependencyRoots: (o.dependencyDirs ?? snap.dependencyDirs)(entries, o.platform) };
  }
  const { walkSnapshot } = await import("../stage-ledger.mjs");
  return (o.walkSnapshot ?? walkSnapshot)({ dir: ds.path, tracked: ds._walkMeta.tracked, dependencyRoots: ds._walkMeta.dependencyRoots, env: o.env, platform: o.platform, ...(scope ? { scope } : {}) });
}

async function verifyDoorSnapshot(o, ds, root, { ledger, admitNew = false, changeProof = null }) {
  const verify = o.verifySnapshot ?? (await import("../snapshot.mjs")).verifySnapshot;
  return verify({ checkout: root, rev: ds.commit, root: ds.root, dir: ds.path, ledger, admitNew, ...(changeProof ? { changeProof } : {}) });
}

// What the resident watcher says changed in the snapshot since the gate last proved it (AA05: a stage close must not walk 14k files between
// two broker jobs). A scope only when the watcher is current, its change list is complete and based on this snapshot's tree; otherwise the
// reason the close walks everything. Tests that inject their own walk or verify always take the full walk.
export async function snapshotChangeScope(o, ds) {
  if (o.walkSnapshot || o.verifySnapshot) return { reason: "a test walk is injected" };
  if (!ds?.tree || !ds?.path) return { reason: "no snapshot tree to compare" };
  // The kept ledger entries are only as good as the last proof: this run must have walked and verified the whole snapshot before.
  if (ds.fullyProven !== true) return { reason: "no full walk of this snapshot earlier in this run" };
  let reply;
  try { reply = (o.residentAsk ?? (await import("../gate-serve.mjs")).serveRequest)({ op: "check", dir: ds.path, tree: ds.tree }, { env: o.env, root: path.dirname(path.resolve(ds.path)) }); }
  catch (e) { return { reason: `the resident watcher could not be asked (${e.message})` }; }
  if (!reply?.ok) return { reason: `the resident watcher did not answer (${reply?.why ?? "no reply"})` };
  if (!Number.isInteger(reply.generation)) return { reason: "the resident watcher gave no generation" };
  const base = reply.base;
  if (!base) return { reason: "the resident watcher has no change list for this snapshot (overflow, restart or no earlier proof)" };
  if (base.tree !== ds.tree) return { reason: `the watcher's change list is based on tree ${String(base.tree).slice(0, 12)}, not ${String(ds.tree).slice(0, 12)}` };
  if (!Array.isArray(base.changed) || !Array.isArray(base.renamed)) return { reason: "the watcher's change list is malformed" };
  return { scope: { exact: base.changed, roots: base.renamed }, generation: reply.generation };
}

// AA04 (Pulse Tier 1 t8): the sidecar staging's attribution walk ran over the whole snapshot between the last broker job and the package's
// first request. With a current resident watcher only what it says changed is walked; every other entry stands as the last proof left it.
// The close still walks and verifies what changed, so nothing is admitted on this walk alone.
export async function scopedDoorWalk(o, ds, root, before) {
  const change = await snapshotChangeScope(o, ds);
  if (!change.scope) return walkDoorSnapshot(o, ds, root);
  const { inWalkScope } = await import("../stage-ledger.mjs");
  const scoped = await walkDoorSnapshot(o, ds, root, { scope: change.scope });
  const kept = (before ?? []).filter((e) => !inWalkScope(change.scope, e.path, o.platform)).map(({ kind, producer, ...e }) => { void kind; void producer; return e; });
  return { entries: [...kept, ...scoped.entries].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0)), problems: scoped.problems, scoped: true };
}

export async function openSnapshotStage({ o, ds, root, stage, tag = "rightkit-gate:" }) {
  if (!ds.lock.held()) { o.err(`${tag} RK_CHECK_ERROR: [${stage}] the snapshot lock ${ds.lock.token} is no longer held`); return false; }
  // The stage before this one closed by walking and verifying these same bytes, under the same held lock, with no job run since: a second
  // walk of the same bytes is repeated work between two broker jobs (AA05, AA18; Dell 2026-12-02, about 5 s of an 11.4 s gap). A change made
  // in between is still found, by this stage's close, which walks and verifies the whole snapshot again.
  if (ds.closedClean && ds.closedClean.entries === ds.ledger?.entries && ds.closedClean.token === ds.lock.token) { ds.closedClean = null; return true; }
  ds.closedClean = null;
  const { diffEntries, sameEntries } = await import("../stage-ledger.mjs");
  let walked;
  try { walked = await walkDoorSnapshot(o, ds, root); } catch (e) { o.err(`${tag} RK_CHECK_ERROR: [${stage}] ${e.message}`); return false; }
  const prior = ds.ledger?.entries ?? [];
  if (walked.problems.length) { for (const p of walked.problems.slice(0, 10)) o.err(`${tag} RK_CHECK_ERROR: [${stage}] before the stage: ${p}`); return false; }
  if (!sameEntries(prior, walked.entries)) {
    const d = diffEntries(prior, walked.entries);
    o.err(`${tag} RK_CHECK_ERROR: [${stage}] before the stage the snapshot differs from the ledger of the stages before it (new: ${d.added.join(", ") || "none"}; changed: ${d.changed.join(", ") || "none"}; missing: ${d.removed.join(", ") || "none"})`);
    return false;
  }
  try { await verifyDoorSnapshot(o, ds, root, { ledger: prior }); } catch (e) { o.err(`${tag} RK_CHECK_ERROR: [${stage}] before the stage: ${e.message}`); return false; }
  ds.fullyProven = true;
  return true;
}

export function signedInPlaceAdmits(was, now, reported) {
  return Boolean(was && now && reported && typeof was.sha256 === "string" && reported.sha256Before === was.sha256 && reported.sha256After === now.sha256);
}

export async function assertSignedInPlaceSigned(o, snapshotDir, signedInPlace) {
  if (!signedInPlace.size) return;
  const { SIGN_SUBJECT } = await import("../suite-signing-policy.mjs");
  const verify = o.verifyWindows ?? (await import("../sign-windows.mjs")).verifyWindowsFiles;
  const files = [...signedInPlace.keys()].map((rel) => path.join(snapshotDir, ...rel.split("/")));
  const records = verify(files);
  for (const file of files) {
    const record = (records ?? []).find((r) => path.resolve(r?.file ?? "") === path.resolve(file));
    if (!record || record.subject !== SIGN_SUBJECT || record.authenticode !== "Valid") {
      throw new Error(`${file} is reported signed in place but is not validly Authenticode-signed by ${SIGN_SUBJECT} (${JSON.stringify(record?.subject ?? null)} / ${JSON.stringify(record?.authenticode ?? null)})`);
    }
  }
}

export function packageSignedInPlace({ ds, receipt, readFile = (f) => fs.readFileSync(f), exists = fs.existsSync }) {
  const out = new Map();
  if (!exists(receipt)) return out;
  const doc = JSON.parse(String(readFile(receipt)));
  if (doc?.contract !== "rightkit-external-bin-v1" || !Array.isArray(doc.files)) throw new Error(`${receipt} is not a rightkit-external-bin-v1 receipt`);
  for (const e of ds.ledger?.entries ?? []) {
    if (e.kind !== "staged" || !/\.(exe|dll)$/i.test(e.path)) continue;
    const file = path.join(ds.path, ...e.path.split("/"));
    if (!exists(file)) continue;
    const now = createHash("sha256").update(readFile(file)).digest("hex");
    if (now === e.sha256) continue;
    if (doc.files.some((f) => f?.preSignSha256 === e.sha256 && f?.signedSha256 === now)) out.set(e.path, { sha256Before: e.sha256, sha256After: now });
  }
  return out;
}

export async function closeSnapshotStage({ o, ds, root, stage, step = "stage", tag = "rightkit-gate:", signedInPlace = new Map() }) {
  if (ds.sidecarKeeps?.length) await Promise.all(ds.sidecarKeeps.splice(0));
  if (!ds.lock.held()) { o.err(`${tag} RK_CHECK_ERROR: [${stage}] the snapshot lock ${ds.lock.token} is no longer held`); return { ok: false, entries: ds.ledger?.entries ?? [] }; }
  const { entryKey, inWalkScope } = await import("../stage-ledger.mjs");
  const change = await snapshotChangeScope(o, ds);
  let walked;
  try {
    if (change.scope) {
      // Only what the watcher says changed is walked; every other entry of the ledger stands as the last proof left it.
      const scoped = await walkDoorSnapshot(o, ds, root, { scope: change.scope });
      const kept = (ds.ledger?.entries ?? []).filter((e) => !inWalkScope(change.scope, e.path, o.platform)).map(({ kind, producer, ...e }) => { void kind; void producer; return e; });
      walked = { entries: [...kept, ...scoped.entries].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0)), problems: scoped.problems };
      o.out(`${tag} [${stage}] snapshot close: ${change.scope.exact.length + change.scope.roots.length} changed path(s) proven from the watcher`);
    } else {
      o.out(`${tag} [${stage}] snapshot close: full walk (${change.reason})`);
      walked = await walkDoorSnapshot(o, ds, root);
    }
  } catch (e) { o.err(`${tag} RK_CHECK_ERROR: [${stage}] ${e.message}`); return { ok: false, entries: ds.ledger?.entries ?? [] }; }
  const prior = new Map((ds.ledger?.entries ?? []).map((e) => [e.path, e]));
  const now = new Map(walked.entries.map((e) => [e.path, e]));
  const problems = [...walked.problems];
  const restaged = stage === "package" ? await restagedSidecars({ o, ds, prior, now }) : { paths: new Set(), receipts: new Set(), producers: new Set(), problems: [] };
  problems.push(...restaged.problems);
  const signedOk = (p, e) => signedInPlaceAdmits(e, now.get(p), signedInPlace.get(p));
  for (const [p, e] of prior) if (e.kind === "staged" && !restaged.paths.has(p) && !restaged.receipts.has(p) && !signedOk(p, e) && !(restaged.producers.has(e.producer?.step) && !now.has(p)) && (!now.has(p) || entryKey(now.get(p)) !== entryKey(e))) problems.push(`${p} is a staged sidecar output and ${now.has(p) ? "changed" : "was removed"} after it was staged (a staged entry is immutable for the door run)`);
  for (const [p, e] of prior) {
    if (e.kind !== "staged" || !now.has(p) || entryKey(now.get(p)) === entryKey(e) || restaged.paths.has(p) || restaged.receipts.has(p) || signedOk(p, e)) continue;
    o.err(`${tag} staged-change evidence: ${p}: sha256 ${String(e.sha256).slice(0, 16)} at staging (${e.size} bytes) -> ${String(now.get(p).sha256).slice(0, 16)} now (${now.get(p).size} bytes)`);
    const before = ds.stagedReceipts?.get(p);
    if (before) {
      try {
        const a = JSON.parse(before); const b = JSON.parse(fs.readFileSync(path.join(ds.path, p), "utf8"));
        for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) if (k !== "files" && JSON.stringify(a[k]) !== JSON.stringify(b[k])) o.err(`${tag} staged-change evidence: ${p}: ${k}: ${JSON.stringify(a[k]).slice(0, 200)} -> ${JSON.stringify(b[k]).slice(0, 200)}`);
        const byName = (list) => new Map((Array.isArray(list) ? list : []).map((f) => [f.name ?? f.dest, f]));
        const fa = byName(a.files); const fb = byName(b.files);
        for (const n of new Set([...fa.keys(), ...fb.keys()])) {
          const x = fa.get(n) ?? {}; const y = fb.get(n) ?? {};
          const diff = [...new Set([...Object.keys(x), ...Object.keys(y)])].filter((k) => !["changed", "cached"].includes(k) && JSON.stringify(x[k]) !== JSON.stringify(y[k]));
          if (diff.length) o.err(`${tag} staged-change evidence: ${p}: files[${n}]: ${diff.map((k) => `${k} ${JSON.stringify(x[k]).slice(0, 80)} -> ${JSON.stringify(y[k]).slice(0, 80)}`).join("; ")}`);
        }
      } catch (error) { o.err(`${tag} staged-change evidence: ${p}: the receipts could not be compared (${error.message})`); }
    }
  }
  if (problems.length) { for (const p of problems.slice(0, 10)) o.err(`${tag} RK_CHECK_ERROR: [${stage}] ${p}`); return { ok: false, entries: ds.ledger?.entries ?? [] }; }
  if (Array.isArray(ds.compileAdmitted) && stage === "compile") {
    const { admittedMismatch } = await import("../stage-ledger.mjs");
    const bad = admittedMismatch(ds.compileAdmitted, walked.entries);
    if (bad) { o.err(`${tag} RK_CHECK_ERROR: [${stage}] the compile's snapshot verify admitted other ledger entries than the door's own walk recorded: ${bad}`); return { ok: false, entries: ds.ledger?.entries ?? [] }; }
  }
  ds.compileAdmitted = null;
  const entries = walked.entries.map((e) => {
    const was = prior.get(e.path);
    if (restaged.paths.has(e.path) || restaged.receipts.has(e.path)) return { ...e, kind: "staged", producer: { stage, step: "stage-sidecar" } };
    if (was?.kind === "staged") return { ...e, kind: "staged", producer: was.producer };
    return { ...e, kind: "generated", producer: was && entryKey(was) === entryKey(e) ? was.producer : { stage, step } };
  });
  try {
    const verified = await verifyDoorSnapshot(o, ds, root, { ledger: entries, admitNew: true, ...(change.scope ? { changeProof: { generation: change.generation } } : {}) });
    if (Array.isArray(verified?.ledger)) {
      const { admittedMismatch } = await import("../stage-ledger.mjs");
      const bad = admittedMismatch(verified.ledger, entries);
      if (bad) throw new Error(`the snapshot verify admitted other ledger entries than the door's own walk recorded: ${bad}`);
    }
  } catch (e) { o.err(`${tag} RK_CHECK_ERROR: [${stage}] ${e.message}`); return { ok: false, entries: ds.ledger?.entries ?? [] }; }
  ds.ledger = { entries };
  ds.fullyProven = true;
  ds.closedClean = { entries, token: ds.lock.token };
  return { ok: true, entries };
}

async function restagedSidecars({ o, ds, prior, now }) {
  const { entryKey } = await import("../stage-ledger.mjs");
  const { validateStageSidecarReceipt } = await import("../stage-sidecar.mjs");
  const out = { paths: new Set(), receipts: new Set(), producers: new Set(), problems: [] };
  for (const [p, e] of prior) {
    if (e.kind !== "staged" || !/(^|\/)stage-sidecar\.json$/.test(p) || !now.has(p) || entryKey(now.get(p)) === entryKey(e)) continue;
    const config = e.producer?.step;
    const configDir = typeof config === "string" ? path.posix.dirname(config.replaceAll("\\", "/")) : ".";
    let receipt;
    try { receipt = validateStageSidecarReceipt(JSON.parse(String(o.readFile(path.join(ds.path, ...p.split("/")))))); }
    catch (error) { out.problems.push(`${p} was rewritten in the package stage but is not a valid stage-sidecar receipt (${error.message})`); continue; }
    const named = [];
    for (const file of receipt.files) {
      const rel = (configDir === "." ? file.path : `${configDir}/${file.path}`).replaceAll("\\", "/");
      const entry = now.get(rel);
      if (!entry) { out.problems.push(`${p} names ${rel}, which is not in the snapshot`); continue; }
      if (entry.sha256 !== undefined && entry.sha256 !== file.sha256) { out.problems.push(`${rel} does not have the digest ${p} records for it`); continue; }
      named.push(rel);
    }
    if (named.length !== receipt.files.length) continue;
    out.receipts.add(p);
    for (const rel of named) out.paths.add(rel);
    if (typeof config === "string") out.producers.add(config);
  }
  return out;
}

export async function packageSidecarTarget({ o, ds, configs = [] }) {
  if (o.platform !== "darwin" || !ds) return null;
  return configs.some((config) => { try { return /\bstageSidecars\b/.test(o.readFile(path.join(ds.path, config))); } catch { return false; } }) ? "package" : null;
}

export function committedSidecarConfigs({ o, git, commit, appDir = ".", base }) {
  const listedConfigs = git("ls-tree", "-r", "--name-only", "-z", commit);
  return (failed(listedConfigs) ? [] : text(listedConfigs).split("\0").filter((f) => /(^|\/)right-release\.config\.(json|mjs)$/.test(f)).filter((f) => appDir === "." || f.startsWith(`${appDir}/`)))
    .filter((f) => { try { return /\bsidecars\b/.test(o.readFile(path.join(base, f))); } catch { return false; } });
}

export function sidecarSourceDirs({ git, commit, result }) {
  const files = Array.isArray(result?.files) ? result.files : [];
  if (!files.length || files.some((f) => f?.kind !== "cargo-bin" || typeof f.package !== "string")) return null;
  const listed = git("ls-tree", "-r", "-z", commit); if (failed(listed)) return null;
  const manifests = [];
  for (const line of text(listed).split("\0").filter(Boolean)) {
    const tab = line.indexOf("\t"); const p = line.slice(tab + 1); if (!/(^|\/)Cargo\.toml$/.test(p)) continue;
    const blob = git("cat-file", "-p", line.slice(0, tab).split(" ")[2]); if (failed(blob)) return null;
    manifests.push({ dir: p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : ".", body: text(blob) });
  }
  const nameOf = (body) => { let section = null; for (const l of body.split(/\r?\n/)) { const h = /^\s*\[([^\]]+)\]\s*$/.exec(l); if (h) { section = h[1].trim(); continue; } const n = section === "package" && /^\s*name\s*=\s*"([^"]+)"/.exec(l); if (n) return n[1]; } return null; };
  const depPaths = (body) => { const out = []; let deps = false; for (const l of body.split(/\r?\n/)) { const h = /^\s*\[\[?([^\]]+)\]\]?\s*$/.exec(l); if (h) { deps = /(^|\.)(dependencies|dev-dependencies|build-dependencies)(\.|$)|^patch\./.test(h[1].trim()); continue; } if (deps) for (const m of l.matchAll(/\bpath\s*=\s*"([^"]+)"/g)) out.push(m[1]); } return out; };
  const byName = new Map(manifests.map((m) => [nameOf(m.body), m]).filter(([n]) => n));
  const queue = [...new Set(files.map((f) => f.package))].map((n) => byName.get(n)); if (queue.some((m) => !m)) return null;
  const dirs = new Set();
  while (queue.length) {
    const m = queue.pop(); if (dirs.has(m.dir)) continue; dirs.add(m.dir);
    for (const rel of depPaths(m.body)) { const d = path.posix.normalize(path.posix.join(m.dir === "." ? "" : m.dir, rel)).replace(/\/$/, "") || "."; const dep = manifests.find((x) => x.dir === d); if (!dep) return null; queue.push(dep); }
  }
  return [...dirs].sort();
}
export function sidecarSourceKey(args) { const p = sidecarSourceKeyParts(args); return p ? createHash("sha256").update(JSON.stringify(p)).digest("hex") : null; }
export function sidecarSourceKeyParts({ git, commit, config, target, mode, dirs, env = process.env, gateIdentity, nodeVersion = process.version, toolchains = rustupChannelManifests(env) }) {
  const listed = git("ls-tree", "-r", "-z", commit); if (failed(listed)) return null;
  const ancestors = new Set(); for (const d of dirs) { let a = d; for (;;) { ancestors.add(a); if (a === "." || !a.includes("/")) { ancestors.add("."); break; } a = a.slice(0, a.lastIndexOf("/")); } }
  const rootFiles = ["Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml", ".cargo/config", ".cargo/config.toml"];
  const named = new Set([...ancestors].flatMap((a) => rootFiles.map((f) => (a === "." ? f : `${a}/${f}`))));
  const files = text(listed).split("\0").filter(Boolean).map((l) => { const tab = l.indexOf("\t"); return [l.slice(tab + 1), l.slice(0, tab).split(" ")[2]]; })
    .filter(([p]) => p === config || named.has(p) || dirs.some((d) => d === "." || p.startsWith(`${d}/`)));
  return sidecarKeyParts({ config, target, mode, nodeVersion, gateIdentity, env, toolchains, files });
}
export const SIDECAR_KEY_ENV = /^(RUSTFLAGS|RUSTDOCFLAGS|CARGO_ENCODED_RUSTFLAGS|CARGO_BUILD_RUSTFLAGS|CARGO_BUILD_TARGET|RUSTUP_TOOLCHAIN|CARGO_PROFILE_[A-Z0-9_]+)$/i;
export function sidecarKeyParts({ config, target, mode, nodeVersion, gateIdentity, env, toolchains, files }) {
  const d = (v) => createHash("sha256").update(JSON.stringify(v ?? null)).digest("hex").slice(0, 16);
  const rustEnv = Object.entries(env ?? {}).filter(([k]) => SIDECAR_KEY_ENV.test(k)).sort(([a], [b]) => (a < b ? -1 : 1));
  void nodeVersion;
  return { schema: "rightkit.sidecar-source/3", config: d(config), target: d(target), mode: d(mode), gate: d(gateIdentity), env: d(rustEnv), toolchains: d(toolchains), files: d(files) };
}
function rustupChannelManifests(env) {
  const home = env?.RUSTUP_HOME || path.join(env?.USERPROFILE || env?.HOME || os.homedir(), ".rustup");
  try { return fs.readdirSync(path.join(home, "toolchains")).sort().map((n) => { try { const st = fs.statSync(path.join(home, "toolchains", n, "lib", "rustlib", "multirust-channel-manifest.toml")); return [n, st.size, Math.trunc(st.mtimeMs)]; } catch { return [n, null, null]; } }); } catch { return null; }
}
export const TREE_SCOPED_SIDECAR_KINDS = Object.freeze(new Set(["cargo-bin", "ffmpeg", "onnxruntime", "native-library", "resource", "cmake", "prebuilt", "runtime-manifest"]));
// A fetched file whose archive digest the config pins, and that follows no "latest" release, is fixed by the commit's tree like a prebuilt one:
// the download is refused unless it hashes to that digest (stage-sidecar STAGE_SIDECAR_HASH_MISMATCH). Without this every Pulse run restaged
// and rebuilt the hub on an unchanged commit (Dell 2026-12-02, 229 s; SSOT fix-list item 11).
const pinnedRemote = (f) => f?.kind === "remote" && /^[0-9a-f]{64}$/.test(String(f.archiveSha256 ?? "")) && !f.latest;
export const treeScopedStaging = (result) => { const files = Array.isArray(result?.files) ? result.files : []; return files.length > 0 && files.every((f) => TREE_SCOPED_SIDECAR_KINDS.has(f?.kind) || pinnedRemote(f)); };
const sidecarStateFile = (snapshotPath, { config, target, mode }) => path.join(path.dirname(path.dirname(snapshotPath)), "sidecar-state", path.basename(snapshotPath), `${createHash("sha256").update(JSON.stringify([config, target, mode])).digest("hex").slice(0, 32)}.json`);
const fileSha256 = (file) => { try { return createHash("sha256").update(fs.readFileSync(file)).digest("hex"); } catch { return null; } };
export const stagedFilesDigest = (file) => { try { const r = JSON.parse(fs.readFileSync(file, "utf8")); if (!Array.isArray(r?.files)) return null; return createHash("sha256").update(JSON.stringify(r.files.map((x) => [x?.path ?? null, x?.sha256 ?? null]).sort())).digest("hex"); } catch { return null; } };

// "host" is never a staged key: [compile] and [package] must name the same concrete target triple to share one staging and its state file.
export function concreteHostTarget(o = {}) {
  try { return hostTarget(o.platform ?? process.platform, o.arch ?? process.arch); } catch { return "host"; }
}

async function stageSidecarsOnceUnlocked({ o, ds, root, git = null, configs, appDir, cli, commonDir, commit, tree, stage, executor = null, tag = "rightkit-gate:", target = null, warmPids = null }) {
  const staged = ds.sidecarsStaged instanceof Set ? ds.sidecarsStaged : (ds.sidecarsStaged = new Set());
  const key = target ?? concreteHostTarget(o);
  const markStaged = () => { const e = (ds.stagedEnv ??= {}); e.RK_GATE_SIDECARS_STAGED = snapshotAppRootOf(ds.path, appDir); e.RK_GATE_SIDECARS_TARGET = key; };
  if (staged.has(key)) { markStaged(); return true; }
  staged.add(key);
  if (!configs.length) return true;
  const { attributionProblems, reportedPaths } = await import("../stage-ledger.mjs");
  const source = sourceSplitOf({ root, ds, appDir });
  const { TAURI_CONFIG: inherited, ...cleanEnv } = o.env; void inherited;
  for (const config of configs) {
    const before = ds.ledger?.entries ?? [];
    const carrier = await carrierForChildren({ o, ds, root, git, executor, stage, tag, appDir });
    if (carrier.refusal) { o.err(`${tag} BLOCKED: ${carrier.refusal}; nothing was staged`); return false; }
    const run = startRun({ commonDir, commit, tree, stage, source });
    const mode = "release"; const stateFile = sidecarStateFile(ds.path, { config, target: key, mode });
    let prior = null; try { prior = JSON.parse(fs.readFileSync(stateFile, "utf8")); } catch { prior = null; }
    const partsNow = (dirs) => (git && Array.isArray(dirs) ? sidecarSourceKeyParts({ git, commit, config, target: key, mode, dirs, env: o.env, gateIdentity: sidecarGateIdentity(o.gatePackage) }) : null);
    const keyOf = (parts) => (parts ? createHash("sha256").update(JSON.stringify(parts)).digest("hex") : null);
    const treeParts = () => (/^[0-9a-f]{40}([0-9a-f]{24})?$/.test(String(tree ?? "")) ? sidecarKeyParts({ config, target: key, mode, gateIdentity: sidecarGateIdentity(o.gatePackage), env: o.env, toolchains: (o.rustupChannelManifests ?? rustupChannelManifests)(o.env), files: [["tree", tree]] }) : null);
    const nowParts = prior?.schema === 2 ? (prior.scope === "tree" ? treeParts() : partsNow(prior.dirs)) : null;
    const keptDir = stateFile.replace(/\.json$/, ".files");
    if (prior?.schema === 2 && nowParts && keyOf(nowParts) === prior.key && Array.isArray(prior.kept) && typeof prior.receipt === "string" && !fs.existsSync(path.join(ds.path, prior.receipt))) {
      try { for (const rel of prior.kept) { const from = path.join(keptDir, ...rel.split("/")); const to = path.join(ds.path, ...rel.split("/")); fs.mkdirSync(path.dirname(to), { recursive: true }); fs.copyFileSync(from, to); const st = fs.statSync(from); fs.utimesSync(to, st.atime, st.mtime); } }
      catch (e) { o.out(tag + " [" + stage + "] stage-sidecar " + config + ": the kept staging could not be put back (" + e.message + ")"); }
    }
    const receiptNow = prior?.schema === 2 && typeof prior.receipt === "string" ? stagedFilesDigest(path.join(ds.path, prior.receipt)) : null;
    const unchanged = Boolean(prior?.schema === 2 && nowParts && keyOf(nowParts) === prior.key && receiptNow === prior.receiptSha256);
    if (!unchanged) o.out(tag + " [" + stage + "] stage-sidecar " + config + " builds: " + (prior?.schema !== 2 ? "no earlier staging is recorded" : !nowParts ? "its sources cannot be read from the commit" : keyOf(nowParts) !== prior.key ? "changed since the last staging: " + (Object.keys(nowParts).filter((k) => nowParts[k] !== prior.parts?.[k]).join(", ") || "unknown part") : "the staged receipt is not the one recorded (recorded " + String(prior.receiptSha256).slice(0, 12) + ", now " + (receiptNow === null ? (fs.existsSync(path.join(ds.path, prior.receipt)) ? "unreadable" : "absent") + " at " + path.join(ds.path, prior.receipt) : String(receiptNow).slice(0, 12)) + ")"));
    let r;
    try {
      o.out(`${tag} [${stage}] right-release stage-sidecar --config ${path.join(ds.path, config)}${target ? ` --target ${target}` : ""}${unchanged ? " --if-stale (its sources are those of the last staging: the staged files are checked, nothing is built)" : ""} (from the snapshot ${ds.path})`);
      // AA04: beside a live warm-up the staging names its process and runs in the background, so this event loop (the early app
      // compile pass's planning) keeps running while the staging waits for builds to land; it stages each as it lands.
      const warmPid = warmPids?.get(config) ?? null;
      const stageArgs = [cli, "stage-sidecar", "--config", path.join(ds.path, config), ...(target ? ["--target", target] : []), ...(unchanged ? ["--if-stale"] : []), "--json"];
      const stageOpts = { cwd: snapshotAppRootOf(ds.path, appDir), env: carriedEnv(carrier, { ...cleanEnv, ...run.env, ...(ds.sidecarPrebuiltDir ? { [SIDECAR_PREBUILT_ENV]: ds.sidecarPrebuiltDir } : {}), ...(warmPid && ds.sidecarPrebuiltDir ? { [SIDECAR_WARMUP_PID_ENV]: String(warmPid) } : {}), RIGHTKIT_BUILD_MODE: "release" }) };
      if (warmPid && ds.sidecarPrebuiltDir && !o.spawnCapture) { o.out(`${tag} [${stage}] stage-sidecar ${config}: staged beside the warm-up (pid ${warmPid}); each sidecar is staged as its build lands`); r = await (o.launchBackground ?? launchBackground)(process.execPath, stageArgs, stageOpts).done; }
      else r = (o.spawnCapture ?? ((cmd, a, opts) => spawnInherit(cmd, a, { ...opts, encoding: "utf8", maxBuffer: 1 << 26 })))(process.execPath, stageArgs, stageOpts);
    } finally { endRun(run); }
    const carriedOk = await carrier.finish({ stage });
    if (r?.stderr) o.err(String(r.stderr).trimEnd());
    if (!r || r.status !== 0) { o.err(`${tag} [${stage}] stage-sidecar for ${config} failed${r?.error ? ` (${r.error.message})` : ""}`); return false; }
    if (!carriedOk) return false;
    let result;
    try { result = JSON.parse(String(r.stdout ?? "").trim()); } catch { o.err(`${tag} RK_CHECK_ERROR: [${stage}] stage-sidecar --json for ${config} did not print its result; its writes cannot be attributed`); return false; }
    let walked;
    try { walked = await scopedDoorWalk(o, ds, root, before); } catch (e) { o.err(`${tag} RK_CHECK_ERROR: [${stage}] ${e.message}`); return false; }
    const configDir = path.posix.dirname(String(config).replaceAll("\\", "/"));
    const underApp = (rel) => (configDir === "." ? rel : `${configDir}/${rel}`).replaceAll("\\", "/");
    const receiptAbs = typeof result.receiptPath === "string" ? path.relative(ds.path, result.receiptPath).split(path.sep).join("/") : null;
    const problems = [...walked.problems, ...attributionProblems({ before, after: walked.entries, reported: [...reportedPaths(result)].map(underApp), receipt: receiptAbs, removable: before.filter((e) => e.kind === "staged" && e.producer?.stage === "sidecar" && e.producer?.step === config).map((e) => e.path)  })];
    if (problems.length) { for (const p of problems.slice(0, 10)) o.err(`${tag} RK_CHECK_ERROR: [${stage}] stage-sidecar ${config}: ${p}`); return false; }
    const priorPaths = new Set(before.map((e) => e.path));
    const priorByPath = new Map(before.map((e) => [e.path, e]));
    ds.ledger = { entries: walked.entries.map((e) => (priorPaths.has(e.path) && priorByPath.get(e.path).sha256 === e.sha256 ? priorByPath.get(e.path) : { ...e, kind: "staged", producer: { stage: "sidecar", step: config } })) };
    if (receiptAbs) { try { (ds.stagedReceipts ??= new Map()).set(receiptAbs, fs.readFileSync(path.join(ds.path, receiptAbs), "utf8")); } catch {  } }
    // AA04 (Pulse Tier 1 t8): the copy kept for the next run (244 MB of programs) is no input of this run. Beside a warm-up it is
    // written in the background, beside the app compile pass's tail, and the stage close waits for it (ds.sidecarKeeps).
    const keepState = async () => { try {
      const dirs = git ? sidecarSourceDirs({ git, commit, result }) : null;
      const byTree = !dirs && treeScopedStaging(result);
      const recorded = dirs ? partsNow(dirs) : byTree ? treeParts() : null;
      const k = keyOf(recorded); const sha = receiptAbs ? stagedFilesDigest(path.join(ds.path, receiptAbs)) : null;
      let kept = null;
      if (k && sha) { try { const files = [...new Set([receiptAbs, ...[...reportedPaths(result)].map(underApp)])]; await fs.promises.rm(keptDir, { recursive: true, force: true }); for (const rel of files) { const from = path.join(ds.path, ...rel.split("/")); const to = path.join(keptDir, ...rel.split("/")); await fs.promises.mkdir(path.dirname(to), { recursive: true }); await fs.promises.copyFile(from, to); const st = await fs.promises.stat(from); await fs.promises.utimes(to, st.atime, st.mtime); } kept = files; } catch (e) { kept = null; o.out(tag + " [" + stage + "] stage-sidecar " + config + ": the staging was not kept (" + e.message + "); the next run builds again"); } }
      if (k && sha) { fs.mkdirSync(path.dirname(stateFile), { recursive: true }); const tmp = `${stateFile}.${process.pid}.tmp`; fs.writeFileSync(tmp, `${JSON.stringify({ schema: 2, key: k, parts: recorded, dirs, ...(byTree ? { scope: "tree" } : {}), receipt: receiptAbs, receiptSha256: sha, ...(kept ? { kept } : {}) })}\n`); fs.renameSync(tmp, stateFile); }
      else fs.rmSync(stateFile, { force: true });
    } catch (e) { o.out(`${tag} [${stage}] stage-sidecar ${config}: the staging state was not recorded (${e.message}); the next run stages again`); } };
    if (warmPids?.get(config)) (ds.sidecarKeeps ??= []).push(keepState());
    else await keepState();
  }
  markStaged();
  return true;
}

export function committedWebBuildConfigs({ o, git, commit, appDir = ".", base }) {
  const listedConfigs = git("ls-tree", "-r", "--name-only", "-z", commit);
  return (failed(listedConfigs) ? [] : text(listedConfigs).split("\0").filter((f) => /(^|\/)right-release\.config\.(json|mjs)$/.test(f)).filter((f) => appDir === "." || f.startsWith(`${appDir}/`)))
    .filter((f) => { try { return /(^|[\s,{])["']?web["']?\s*:\s*\{/.test(o.readFile(path.join(base, f))); } catch { return false; } });
}

export function webBuildCacheKey({ git, commit, config, env = process.env, nodeVersion = process.version }) {
  const listed = git("ls-tree", "-r", "-z", commit);
  if (failed(listed)) return null;
  const entries = text(listed).split("\0").filter(Boolean).map((line) => { const tab = line.indexOf("\t"); const oid = line.slice(0, tab).split(" ")[2]; return { path: line.slice(tab + 1), oid }; });
  const crateDirs = entries.filter((e) => /(^|\/)Cargo\.toml$/.test(e.path) && e.path.includes("/")).filter((e) => {
    const blob = git("cat-file", "-p", e.oid);
    return !failed(blob) && /^\s*\[package\]/m.test(text(blob));
  }).map((e) => `${e.path.slice(0, e.path.lastIndexOf("/"))}/`);
  const kept = entries.filter((e) => !crateDirs.some((dir) => e.path.startsWith(dir))).map((e) => [e.path, e.oid]);
  const viteEnv = Object.entries(env ?? {}).filter(([k]) => /^(VITE_|NODE_ENV$)/.test(k)).sort(([a], [b]) => (a < b ? -1 : 1));
  return createHash("sha256").update(JSON.stringify({ schema: "rightkit.web-build-cache/1", config, node: nodeVersion, env: viteEnv, files: kept })).digest("hex");
}

export const webBuildCacheRoot = (snapshotPath) => path.join(path.dirname(path.dirname(snapshotPath)), "web-cache", path.basename(snapshotPath));

function copyDeclared(declared, from, to) {
  for (const rel of declared) {
    const src = path.join(from, ...rel.split("/"));
    if (!fs.existsSync(src)) return false;
    const dest = path.join(to, ...rel.split("/"));
    fs.rmSync(dest, { recursive: true, force: true });
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.cpSync(src, dest, { recursive: true, preserveTimestamps: true, verbatimSymlinks: true });
  }
  return true;
}

export function webBuildCacheList(cacheDir, declared) {
  let body; try { body = fs.readFileSync(path.join(cacheDir, ".complete"), "utf8"); } catch { return null; }
  let listed = null; try { const j = JSON.parse(body); if (j?.schema === 2 && Array.isArray(j.outputs)) listed = j.outputs.filter((x) => typeof x === "string"); } catch { listed = null; }
  if (listed === null) return [...declared];
  return listed.every((rel) => declared.includes(rel)) ? listed : null;
}

// L5 (NN-28): staging into one snapshot is serialised across gate processes by a per-snapshot staging lock; a holder whose process
// died is reclaimed, a live holder is waited for. Taken once per stage function, never nested.
async function underStagingLock({ o, ds }, fn) {
  if (o.skipStagingLock === true || !ds?.path || !(o.exists ?? fs.existsSync)(path.dirname(ds.path))) return await fn();
  const { withSnapshotStagingLock } = await import("../snapshot.mjs");
  return await withSnapshotStagingLock(ds.path, fn);
}
// The warm-up's results serve only the staging of the same run; the folder goes when that staging ends, or, when the staging ran beside
// the warm-up (AA04), when the warm-up is settled. RK_SIDECAR_WARMUP_PID names the warm-up's process to that staging (stage-sidecar.mjs).
export const SIDECAR_PREBUILT_ENV = "RK_SIDECAR_PREBUILT_DIR";
export const SIDECAR_WARMUP_PID_ENV = "RK_SIDECAR_WARMUP_PID";
export const stageSidecarsOnce = (args) => underStagingLock(args, async () => {
  const beside = Boolean(args.warmPids?.size);
  if (beside && args.ds) args.ds.sidecarStagingPending = true;
  try { return await stageSidecarsOnceUnlocked(args); }
  finally {
    if (args.ds) args.ds.sidecarStagingPending = false;
    const dir = args.ds?.sidecarPrebuiltDir;
    if (dir && !beside) { args.ds.sidecarPrebuiltDir = null; try { fs.rmSync(dir, { recursive: true, force: true }); } catch {  } }
  }
});

// GC-A35: true when the sidecar staging recorded for this config still matches the commit's sources, so the staging step restores
// it and builds nothing. The check is read-only; it mirrors the "unchanged" test of stageSidecarsOnceUnlocked up to the restore.
export function sidecarStagingCurrent({ o, ds, git = null, commit, tree, config, key, mode = "release" }) {
  try {
    const prior = JSON.parse(fs.readFileSync(sidecarStateFile(ds.path, { config, target: key, mode }), "utf8"));
    if (prior?.schema !== 2 || typeof prior.receipt !== "string" || typeof prior.key !== "string") return false;
    const gateIdentity = sidecarGateIdentity(o.gatePackage);
    let parts = null;
    if (prior.scope === "tree") parts = /^[0-9a-f]{40}([0-9a-f]{24})?$/.test(String(tree ?? "")) ? sidecarKeyParts({ config, target: key, mode, gateIdentity, env: o.env, toolchains: (o.rustupChannelManifests ?? rustupChannelManifests)(o.env), files: [["tree", tree]] }) : null;
    else if (git && Array.isArray(prior.dirs)) parts = sidecarSourceKeyParts({ git, commit, config, target: key, mode, dirs: prior.dirs, env: o.env, gateIdentity });
    if (!parts || createHash("sha256").update(JSON.stringify(parts)).digest("hex") !== prior.key) return false;
    return Array.isArray(prior.kept) || fs.existsSync(path.join(ds.path, prior.receipt));
  } catch { return false; }
}

// A background child whose output goes to files, never to pipes: the gate's own local steps block its event loop, and a child
// writing to a full pipe would stall until they finish. Resolves { status, stdout, stderr, error }; kill() stops the child.
export function launchBackground(cmd, args, opts = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-warm-"));
  const outFile = path.join(dir, "out"); const errFile = path.join(dir, "err");
  const outFd = fs.openSync(outFile, "w"); const errFd = fs.openSync(errFile, "w");
  let child;
  try { child = spawnBackground(cmd, args, { ...opts, shell: false, stdio: ["ignore", outFd, errFd] }); }
  finally { fs.closeSync(outFd); fs.closeSync(errFd); }
  const read = (file) => { try { return fs.readFileSync(file, "utf8"); } catch { return ""; } };
  const done = new Promise((resolve) => {
    let settled = false;
    const finish = (status, error) => { if (settled) return; settled = true; const r = { status, stdout: read(outFile), stderr: read(errFile), ...(error ? { error } : {}) }; fs.rmSync(dir, { recursive: true, force: true }); resolve(r); };
    child.once("error", (error) => finish(null, error));
    child.once("close", (status) => finish(status));
  });
  return { done, pid: child.pid ?? null, kill: () => { try { child.kill(); } catch {  } } };
}

// NN09: a sidecar build sent alone because combining it would change its dependencies' features is a reasoned split, not a missed
// merge. The warm-up returns each split (stage-sidecar --prebuild-only --json `splits`); the gate prints it and appends it to
// <runs>/rightkit-nn09-splits/splits.jsonl ({at, commit, config, argv, reason}), where the contract measurement reads the reason.
export function recordSidecarSplits({ o, stage, tag = "rightkit-gate:", config, commit, stdout, now = () => new Date().toISOString() }) {
  let splits = [];
  try { const doc = JSON.parse(String(stdout ?? "")); splits = Array.isArray(doc?.splits) ? doc.splits.filter((s) => Array.isArray(s?.argv) && typeof s?.reason === "string") : []; } catch { return []; }
  if (!splits.length) return [];
  const lines = splits.map((s) => JSON.stringify({ at: now(), commit, config, name: s.name ?? null, argv: s.argv, reason: s.reason }));
  for (const s of splits) o.out(`${tag} [${stage}] NN09 split (reasoned): ${s.name ?? s.package} builds alone: ${s.reason}; cargo ${s.argv.join(" ")}`);
  try {
    const dir = path.join(gateRunsRoot({ env: o.env, platform: o.platform }), "rightkit-nn09-splits");
    fs.mkdirSync(dir, { recursive: true });
    fs.appendFileSync(path.join(dir, "splits.jsonl"), `${lines.join("\n")}\n`);
  } catch (e) { o.out(`${tag} [${stage}] NN09 split record not written (${e.message})`); }
  return splits;
}

// GC-A35: the broker must hold queued work while the gate does local work. The sidecar cargo-bin builds do not read the web build's dist or
// the identity package, so they are submitted first (stage-sidecar --prebuild-only: it writes nothing under the snapshot) and run on
// the broker while web-build and windows-identity run here. settle() collects them; the staging that follows is authoritative and
// stays where it was, so its ledger, attribution and failure codes are unchanged. A failed or stopped warm-up never fails the stage by itself.
export async function startSidecarWarmups({ o, ds, root, git = null, configs, appDir, cli, commonDir, commit, tree, stage, executor = null, parked = false, tag = "rightkit-gate:" }) {
  const none = { started: 0, open() {}, async settle() { return true; } };
  if (!ds || executor?.kind !== "broker" || !configs.length) return none;
  const key = concreteHostTarget(o);
  const wanted = configs.filter((config) => !(o.sidecarStagingCurrent ?? sidecarStagingCurrent)({ o, ds, git, commit, tree, config, key }));
  if (!wanted.length) { o.out(`${tag} [${stage}] sidecar warm-up: every sidecar staging is current for ${commit.slice(0, 8)}; no cargo build is submitted ahead`); return none; }
  const source = sourceSplitOf({ root, ds, appDir });
  const { TAURI_CONFIG: inherited, ...cleanEnv } = o.env; void inherited;
  const launch = o.launchBackground ?? launchBackground;
  const jobs = [];
  // AA18: the warm-up writes each finished build's result here and the staging that follows reuses it, so no build is sent twice.
  try { ds.sidecarPrebuiltDir ??= fs.mkdtempSync(path.join(os.tmpdir(), "rk-sidecar-prebuilt-")); } catch (e) { o.out(`${tag} [${stage}] sidecar warm-up: no results folder (${e.message}); the staging step builds again`); }
  // AA04: a parked warm-up starts beside the clippy/doc pass: its startup, plan and metadata run now, and its builds wait at a start
  // barrier (start-barrier.mjs) that open() writes once that pass has sent its last broker job.
  let barrier = null;
  if (parked) {
    try { const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-sidecar-barrier-")); barrier = { dir, file: path.join(dir, "start.json"), said: false }; }
    catch (e) { o.out(`${tag} [${stage}] sidecar warm-up: no start barrier (${e.message}); it starts after the clippy/doc pass instead`); return none; }
  }
  const sayBarrier = (message) => { if (!barrier || barrier.said) return; barrier.said = true; try { writeFileAtomic(barrier.file, `${JSON.stringify(message)}\n`); } catch {  } };
  const barrierEnv = barrier ? { RIGHT_RELEASE_START_BARRIER: barrier.file, RIGHT_RELEASE_START_BARRIER_PID: String(process.pid) } : {};
  for (const config of wanted) {
    const carrier = await (o.carrierForChildren ?? carrierForChildren)({ o, ds, root, git, executor, stage, tag, appDir });
    if (carrier.refusal) { o.out(`${tag} [${stage}] sidecar warm-up ${config} skipped (${carrier.refusal}); the staging step reports it`); continue; }
    const run = startRun({ commonDir, commit, tree, stage, source });
    let child = null;
    try {
      o.out(`${tag} [${stage}] right-release stage-sidecar --config ${path.join(ds.path, config)} --prebuild-only (cargo builds submitted to the broker ahead of web-build and windows-identity; nothing is written to the snapshot)${barrier ? "; parked until the clippy/doc pass has sent its last broker job" : ""}`);
      child = launch(process.execPath, [cli, "stage-sidecar", "--config", path.join(ds.path, config), "--prebuild-only", "--json"], { cwd: snapshotAppRootOf(ds.path, appDir), env: carriedEnv(carrier, { ...cleanEnv, ...run.env, ...barrierEnv, ...(ds.sidecarPrebuiltDir ? { [SIDECAR_PREBUILT_ENV]: ds.sidecarPrebuiltDir } : {}), RIGHTKIT_BUILD_MODE: "release" }) });
    } catch (e) { o.out(`${tag} [${stage}] sidecar warm-up ${config} did not start (${e.message}); the staging step builds it`); }
    if (!child) { endRun(run); await carrier.finish({ stage }); continue; }
    jobs.push({ config, carrier, run, child });
  }
  if (!jobs.length && barrier) fs.rmSync(barrier.dir, { recursive: true, force: true });
  return {
    started: jobs.length,
    pids: new Map(jobs.filter((job) => Number.isInteger(job.child.pid)).map((job) => [job.config, job.child.pid])),
    open() { if (barrier && jobs.length && !barrier.said) { sayBarrier({ go: true, env: {} }); o.out(`${tag} [${stage}] sidecar warm-up: released; the clippy/doc pass has sent its last broker job`); } },
    async settle({ stop = false } = {}) {
      if (barrier) sayBarrier(stop ? { stop: "the stage is failing" } : { go: true, env: {} });
      for (const job of jobs) {
        if (stop) job.child.kill();
        const r = await job.child.done;
        endRun(job.run);
        await job.carrier.finish({ stage });
        if (stop) o.out(`${tag} [${stage}] sidecar warm-up ${job.config} stopped: the stage is failing`);
        else if (!r || r.status !== 0) o.out(`${tag} [${stage}] sidecar warm-up ${job.config} did not finish${r?.error ? ` (${r.error.message})` : ` (exit ${r?.status})`}; the staging step builds it and reports any failure${r?.stderr ? `\n${String(r.stderr).trimEnd().split(/\r?\n/).slice(-8).join("\n")}` : ""}`);
        else {
          o.out(`${tag} [${stage}] sidecar warm-up ${job.config}: its cargo builds are done on the broker`);
          recordSidecarSplits({ o, stage, tag, config: job.config, commit, stdout: r.stdout });
        }
      }
      if (barrier) fs.rmSync(barrier.dir, { recursive: true, force: true });
      if (ds.sidecarPrebuiltDir && !ds.sidecarStagingPending) { const dir = ds.sidecarPrebuiltDir; ds.sidecarPrebuiltDir = null; try { fs.rmSync(dir, { recursive: true, force: true }); } catch {  } }
      return true;
    },
  };
}
export const stageWebBuildOnce = (args) => underStagingLock(args, () => stageWebBuildOnceUnlocked(args));
export const stageWindowsIdentityOnce = (args) => underStagingLock(args, () => stageWindowsIdentityOnceUnlocked(args));

const markWebBuilt = (ds, appDir) => { (ds.stagedEnv ??= {}).RK_GATE_WEB_BUILT = snapshotAppRootOf(ds.path, appDir); };

async function stageWebBuildOnceUnlocked({ o, ds, root, git = null, appDir, cli, commonDir, commit, tree, stage, executor = null, tag = "rightkit-gate:" }) {
  if (ds.webBuilt) { if (ds.webBuildMarked) markWebBuilt(ds, appDir); return true; }
  ds.webBuilt = true;
  const { readDeclaredInputs, SnapshotRequestError } = await import("../compile-inputs.mjs");
  let declared;
  try { declared = readDeclaredInputs(ds.path).map((x) => x.split(/[\\/]/).join("/")); }
  catch (e) { if (e instanceof SnapshotRequestError) return true; throw e; }
  const absent = () => declared.filter((rel) => !(o.exists ?? fs.existsSync)(path.join(ds.path, ...rel.split("/"))));
  const markBuilt = () => { ds.webBuildMarked = true; markWebBuilt(ds, appDir); };
  if (!absent().length) { if (declared.length) markBuilt(); return true; }
  const configs = git ? committedWebBuildConfigs({ o, git, commit, appDir, base: ds.path }) : [];
  if (!configs.length) { o.out(`${tag} [${stage}] declared compile input(s) ${absent().join(", ")} are absent from the snapshot and no release config under ${appDir} declares web.build; the compile will report them missing`); return true; }
  const { declaredOutputProblems } = await import("../stage-ledger.mjs");
  const source = sourceSplitOf({ root, ds, appDir });
  const { TAURI_CONFIG: inherited, ...cleanEnv } = o.env; void inherited;
  for (const config of configs) {
    if (!absent().length) break;
    const before = ds.ledger?.entries ?? [];
    const carrier = { carried: false, env: {}, finish: async () => true };
    const key = git ? (o.webBuildCacheKey ?? webBuildCacheKey)({ git, commit, config, env: o.env }) : null;
    const cacheDir = key ? path.join(webBuildCacheRoot(ds.path), key) : null;
    const absentBefore = absent();
    const cached = cacheDir ? webBuildCacheList(cacheDir, declared) : null;
    const restored = Boolean(cached && cached.length && copyDeclared(cached, cacheDir, ds.path));
    if (restored) o.out(`${tag} [${stage}] web-build ${config}: restored from the dist cache (${key.slice(0, 12)}); vite not run`);
    const run = restored ? null : startRun({ commonDir, commit, tree, stage, source });
    let r = restored ? { status: 0 } : null;
    if (!restored) try {
      o.out(`${tag} [${stage}] right-release web-build --config ${path.join(ds.path, config)} (from the snapshot ${ds.path}; declared input(s) ${absent().join(", ")} are absent)`);
      r = (o.spawnInherit ?? inheritLaunch)(process.execPath, [cli, "web-build", "--config", path.join(ds.path, config)], { cwd: snapshotAppRootOf(ds.path, appDir), env: carriedEnv(carrier, { ...cleanEnv, ...run.env }) });
    } finally { endRun(run); }
    const carriedOk = await carrier.finish({ stage });
    if (!r || r.status !== 0) { o.err(`${tag} [${stage}] web-build for ${config} failed${r?.error ? ` (${r.error.message})` : ""}`); return false; }
    if (!carriedOk) return false;
    let walked;
    try { walked = await walkDoorSnapshot(o, ds, root); } catch (e) { o.err(`${tag} RK_CHECK_ERROR: [${stage}] ${e.message}`); return false; }
    const problems = [...walked.problems, ...declaredOutputProblems({ before, after: walked.entries, declared })];
    if (problems.length) { for (const p of problems.slice(0, 10)) o.err(`${tag} RK_CHECK_ERROR: [${stage}] web-build ${config}: ${p}`); return false; }
    const priorByPath = new Map(before.map((e) => [e.path, e]));
    ds.ledger = { entries: walked.entries.map((e) => (priorByPath.get(e.path)?.sha256 === e.sha256 ? priorByPath.get(e.path) : { ...e, kind: "generated", producer: { stage: "web-build", step: config } })) };
    if (!restored && cacheDir) {
      try {
        const staging = `${cacheDir}.tmp-${process.pid}`;
        fs.rmSync(staging, { recursive: true, force: true });
        const produced = absentBefore.filter((rel) => (o.exists ?? fs.existsSync)(path.join(ds.path, ...rel.split("/"))));
        if (produced.length && copyDeclared(produced, ds.path, staging)) {
          fs.writeFileSync(path.join(staging, ".complete"), `${JSON.stringify({ schema: 2, at: new Date().toISOString(), outputs: produced })}\n`);
          fs.rmSync(cacheDir, { recursive: true, force: true });
          fs.renameSync(staging, cacheDir);
          const root = webBuildCacheRoot(ds.path);
          const keys = fs.readdirSync(root).filter((n) => /^[0-9a-f]{64}$/.test(n)).map((n) => ({ n, t: fs.statSync(path.join(root, n)).mtimeMs })).sort((a, b) => b.t - a.t);
          for (const old of keys.slice(3)) fs.rmSync(path.join(root, old.n), { recursive: true, force: true });
        } else fs.rmSync(staging, { recursive: true, force: true });
      } catch (e) { o.out(`${tag} [${stage}] web-build ${config}: the dist cache was not written (${e.message}); the next run builds again`); }
    }
  }
  // web-build ran (or was restored) and its outputs were verified against the ledger above; the declared inputs still absent here
  // belong to the sidecar and identity stages and are not a reason to run web-build again.
  markBuilt();
  return true;
}

async function stageWindowsIdentityOnceUnlocked({ o, ds, root, git = null, appDir, cli, commonDir, commit, tree, stage, executor = null, tag = "rightkit-gate:" }) {
  if (ds.identityBuilt) return true;
  ds.identityBuilt = true;
  const { readDeclaredInputs, SnapshotRequestError } = await import("../compile-inputs.mjs");
  let declared;
  try { declared = readDeclaredInputs(ds.path).map((x) => x.split(/[\\/]/).join("/")); }
  catch (e) { if (e instanceof SnapshotRequestError) return true; throw e; }
  const absent = () => declared.filter((rel) => !(o.exists ?? fs.existsSync)(path.join(ds.path, ...rel.split("/"))));
  if (!absent().length || !git) return true;
  const { committedWindowsIdentityConfigs } = await import("../windows-identity-plan.mjs");
  const listed = git("ls-tree", "-r", "--name-only", "-z", commit);
  const all = failed(listed) ? [] : text(listed).split("\0").filter((f) => /(^|\/)right-release\.config\.(json|mjs)$/.test(f)).filter((f) => appDir === "." || f.startsWith(`${appDir}/`));
  const configs = committedWindowsIdentityConfigs({ readFile: o.readFile, listConfigs: all, base: ds.path });
  if (!configs.length) return true;
  if ((o.platform ?? process.platform) !== "win32") { o.out(`${tag} [${stage}] ${configs.join(", ")} declares windows.identity; not a Windows host, so the identity package is not built here`); return true; }
  const { identityOutputProblems } = await import("../windows-identity-plan.mjs");
  const source = sourceSplitOf({ root, ds, appDir });
  const { TAURI_CONFIG: inherited, ...cleanEnv } = o.env; void inherited;
  const producer = path.join(path.dirname(cli), "..", "windows-identity.mjs");
  const { diffEntries } = await import("../stage-ledger.mjs");
  for (const config of configs) {
    const before = ds.ledger?.entries ?? [];
    const idState = identityStateFile(ds.path, config); const idKept = idState.replace(/\.json$/, ".files");
    const idKey = identityStateKey({ config, tree, code: (o.identityCode ?? identityProducerCode)(o.gatePackage) });
    let result = idKey ? restoreIdentityPackage({ stateFile: idState, keptDir: idKept, key: idKey, snapshot: ds.path }) : null;
    if (result) o.out(`${tag} [${stage}] windows-identity ${config}: the package built for this commit is put back (${idKey.slice(0, 12)}); nothing is packed or signed`);
    else {
      const carrier = await carrierForChildren({ o, ds, root, git, executor, stage, tag, appDir });
      if (carrier.refusal) { o.err(`${tag} BLOCKED: ${carrier.refusal}; the Windows identity package did not build`); return false; }
      const run = startRun({ commonDir, commit, tree, stage, source });
      let r;
      try {
        o.out(`${tag} [${stage}] windows-identity --config ${path.join(ds.path, config)} (from the snapshot ${ds.path})`);
        r = (o.spawnCapture ?? ((cmd, a, opts) => spawnInherit(cmd, a, { ...opts, encoding: "utf8", maxBuffer: 1 << 26 })))(process.execPath, [producer, "--config", path.join(ds.path, config), "--json"], { cwd: snapshotAppRootOf(ds.path, appDir), env: carriedEnv(carrier, { ...cleanEnv, ...run.env }) });
      } finally { endRun(run); }
      const carriedOk = await carrier.finish({ stage });
      if (r?.stderr) o.err(String(r.stderr).trimEnd());
      if (!r || r.status !== 0) { o.err(`${tag} [${stage}] windows-identity for ${config} failed${r?.error ? ` (${r.error.message})` : ""}`); return false; }
      if (!carriedOk) return false;
      try { result = JSON.parse(String(r.stdout ?? "").trim()); } catch { o.err(`${tag} RK_CHECK_ERROR: [${stage}] windows-identity --json for ${config} did not print its result; its writes cannot be attributed`); return false; }
    }
    const builtNow = !result.restored && !result.skipped;
    let walked;
    try { walked = await walkDoorSnapshot(o, ds, root); } catch (e) { o.err(`${tag} RK_CHECK_ERROR: [${stage}] ${e.message}`); return false; }
    const configDir = path.posix.dirname(String(config).replaceAll("\\", "/"));
    const underApp = (rel) => (configDir === "." ? rel : `${configDir}/${rel}`);
    let problems = walked.problems;
    if (result.skipped) problems = [...problems, ...diffProblems(before, walked.entries)];
    else problems = [...problems, ...identityOutputProblems({ before, after: walked.entries, out: underApp(result.out), declared, packageFile: result.package })];
    if (problems.length) { for (const p of problems.slice(0, 10)) o.err(`${tag} RK_CHECK_ERROR: [${stage}] windows-identity ${config}: ${p}`); return false; }
    const priorByPath = new Map(before.map((e) => [e.path, e]));
    ds.ledger = { entries: walked.entries.map((e) => (priorByPath.get(e.path)?.sha256 === e.sha256 ? priorByPath.get(e.path) : { ...e, kind: "generated", producer: { stage: "windows-identity", step: config } })) };
    if (builtNow && idKey) {
      const d = diffEntries(before, walked.entries); const byPath = new Map(walked.entries.map((e) => [e.path, e]));
      const note = keepIdentityPackage({ stateFile: idState, keptDir: idKept, key: idKey, snapshot: ds.path, out: result.out, packageFile: result.package, files: [...d.added, ...d.changed].map((p) => ({ path: p, sha256: byPath.get(p)?.sha256 ?? null })) });
      if (note) o.out(`${tag} [${stage}] windows-identity ${config}: ${note}; the next run builds it again`);
    }
  }
  return true;
}

const identityStateFile = (snapshotPath, config) => path.join(path.dirname(path.dirname(snapshotPath)), "identity-state", path.basename(snapshotPath), `${createHash("sha256").update(String(config)).digest("hex").slice(0, 32)}.json`);
function identityProducerCode(gatePackage = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..")) {
  try { const h = createHash("sha256"); for (const f of ["windows-identity.mjs", "windows-identity-plan.mjs", "command-spec.mjs", "release-config.mjs"]) { h.update(f); h.update("\0"); h.update(fs.readFileSync(path.join(gatePackage, f))); h.update("\0"); } return h.digest("hex"); } catch { return null; }
}
export function identityStateKey({ config, tree, code, platform = `${process.platform}-${process.arch}` }) {
  if (typeof config !== "string" || !/^[0-9a-f]{40}([0-9a-f]{24})?$/.test(String(tree ?? "")) || typeof code !== "string" || !code) return null;
  return createHash("sha256").update(JSON.stringify({ schema: "rightkit.identity-state/1", config, tree, code, platform })).digest("hex");
}
export function restoreIdentityPackage({ stateFile, keptDir, key, snapshot }) {
  let state; try { state = JSON.parse(fs.readFileSync(stateFile, "utf8")); } catch { return null; }
  if (state?.schema !== 1 || state.key !== key || typeof state.out !== "string" || typeof state.package !== "string" || !Array.isArray(state.files) || !state.files.length) return null;
  const rels = state.files.map((f) => f?.path);
  if (rels.some((rel) => typeof rel !== "string" || rel.startsWith("/") || rel.split("/").includes("..") || /^[A-Za-z]:/.test(rel))) return null;
  const at = (base, rel) => path.join(base, ...rel.split("/"));
  try {
    for (const f of state.files) { if (fs.existsSync(at(snapshot, f.path))) return null; if (typeof f.sha256 !== "string" || createHash("sha256").update(fs.readFileSync(at(keptDir, f.path))).digest("hex") !== f.sha256) return null; }
  } catch { return null; }
  const done = [];
  try {
    for (const rel of rels) { const from = at(keptDir, rel); const to = at(snapshot, rel); fs.mkdirSync(path.dirname(to), { recursive: true }); fs.copyFileSync(from, to); done.push(to); const st = fs.statSync(from); fs.utimesSync(to, st.atime, st.mtime); }
  } catch { for (const to of done) { try { fs.rmSync(to, { force: true }); } catch {  } } return null; }
  return { restored: true, skipped: null, out: state.out, package: state.package, files: rels };
}
export function keepIdentityPackage({ stateFile, keptDir, key, snapshot, out, packageFile, files }) {
  try {
    if (!files.length || files.some((f) => typeof f.sha256 !== "string")) return "the package was not kept (its files have no hash)";
    const at = (base, rel) => path.join(base, ...rel.split("/"));
    fs.rmSync(keptDir, { recursive: true, force: true }); fs.rmSync(stateFile, { force: true });
    for (const f of files) { const from = at(snapshot, f.path); const to = at(keptDir, f.path); fs.mkdirSync(path.dirname(to), { recursive: true }); fs.copyFileSync(from, to); const st = fs.statSync(from); fs.utimesSync(to, st.atime, st.mtime); }
    fs.mkdirSync(path.dirname(stateFile), { recursive: true }); const tmp = `${stateFile}.${process.pid}.tmp`;
    fs.writeFileSync(tmp, `${JSON.stringify({ schema: 1, key, out, package: packageFile, files })}\n`); fs.renameSync(tmp, stateFile);
    return null;
  } catch (e) { try { fs.rmSync(stateFile, { force: true }); } catch {  } return `the package was not kept (${e.message})`; }
}
const diffProblems = (before, after) => { const b = new Map(before.map((e) => [e.path, e.sha256])); return after.filter((e) => b.get(e.path) !== e.sha256).map((e) => `${e.path} was written although the identity build reported a skip`); };

async function verifyCommittedCheckout({ git, root, commit, tree, when }) {
  const head = git("rev-parse", "--verify", "HEAD^{commit}");
  const dirty = git("status", "--porcelain", "--untracked-files=all");
  if (failed(head) || text(head).trim() !== commit || failed(dirty) || text(dirty).trim()) throw new Error(`hosted CI checkout is not clean commit ${commit} ${when}`);
  const { commitOf } = await import("../snapshot-check.mjs");
  const identity = commitOf(root, commit);
  if (identity.commit !== commit || identity.tree !== tree) throw new Error(`hosted CI commit identity changed ${when}`);
  const { snapshotTree } = await import("../snapshot.mjs");
  const actual = snapshotTree({ checkout: root, dir: root, baseTree: identity.tree });
  if (actual !== tree) throw new Error(`hosted CI checkout is raw tree ${actual}, not tree ${tree} of commit ${commit} ${when}`);
}

export function readCommittedBatch({ spawn, root, commit, files }) {
  const out = new Map();
  if (!files.length) return out;
  let r; try { r = spawn("git", ["cat-file", "--batch"], { cwd: root, input: Buffer.from(files.map((f) => `${commit}:${f}
`).join(""), "utf8"), maxBuffer: 1 << 30 }); } catch { return out; }
  if (failed(r) || r.stdout === undefined || r.stdout === null) return out;
  const bytes = Buffer.isBuffer(r.stdout) ? r.stdout : Buffer.from(String(r.stdout), "utf8");
  let at = 0;
  for (const file of files) {
    const end = bytes.indexOf(10, at);
    if (end < 0) return new Map();
    const header = bytes.subarray(at, end).toString("utf8").split(" ");
    at = end + 1;
    if (header.length !== 3 || header[1] !== "blob") { if (header[header.length - 1] === "missing") continue; return new Map(); }
    const size = Number(header[2]);
    if (!Number.isInteger(size) || at + size > bytes.length) return new Map();
    out.set(file, bytes.subarray(at, at + size).toString("utf8"));
    at += size + 1;
  }
  return out;
}

async function committedCargoManifests({ o, git, root, commit, scopeDirs, extraWorkspaces = [] }) {
  const listed = git("ls-tree", "-r", "--name-only", "-z", commit);
  if (failed(listed)) throw new Error(`cannot list the files of ${commit.slice(0, 12)}: ${why(listed)}`);
  const files = text(listed).split("\0").filter(Boolean).map(posix);
  const tracked = (name) => files.filter((f) => f === name || f.endsWith(`/${name}`));
  const allManifests = tracked("Cargo.toml");
  if (!scopeDirs?.length) return { manifests: allManifests, hasCargo: allManifests.length > 0 };
  const fileSet = new Set(files);
  const batched = readCommittedBatch({ spawn: o.spawn, root, commit, files: files.filter((f) => /(?:^|\/)(?:Cargo\.toml|package\.json)$/.test(f)) });
  const readCommitted = (file) => {
    if (!fileSet.has(file)) throw new Error(`RK_SCOPE_CLOSURE: ${file} is absent from commit ${commit}`);
    if (batched.has(file)) return batched.get(file);
    const r = git("show", `${commit}:${file}`);
    if (failed(r)) throw new Error(`RK_SCOPE_CLOSURE: cannot read ${file} of commit ${commit}: ${why(r)}`);
    return text(r);
  };
  const relative = (file) => posix(path.relative(root, file));
  const readFile = (file) => readCommitted(relative(file));
  const exists = (file) => { const rel = relative(file); return fileSet.has(rel) || files.some((f) => f.startsWith(`${rel}/`)); };
  let fixtures = [];
  if (fileSet.has(GATE_CONFIG)) {
    const config = JSON.parse(readCommitted(GATE_CONFIG));
    if (Array.isArray(config.fixtures)) fixtures = config.fixtures.filter((d) => typeof d === "string");
  }
  const tools = await import("../app-closure.mjs");
  const sourceMetadata = tools.cargoMetadataFromManifests({ manifests: tracked("Cargo.toml").filter((m) => !fixtures.some((d) => m.startsWith(`${d.replace(/\/$/, "")}/`))), readFile: readCommitted });
  const inventory = discoverRustWorkspaces({ root, tracked, fixtures, readFile, metadata: sourceMetadata });
  const npm = discoverNpmUnits({ root, tracked, readFile, exists });
  const closure = tools.closureOf({ scopeDirs, npmUnits: npm, rustUnits: inventory.units, readFile: readCommitted });
  const extra = extraWorkspaces.filter((dir) => fileSet.has(dir === "." ? "Cargo.toml" : `${dir}/Cargo.toml`));
  const workspaces = [...new Set([...inventory.units.filter((u) => closure.rust.has(u.name)).map((u) => u.cargoDir), ...extra])].sort();
  o.out(`rightkit-gate: Cargo output scope ${scopeDirs.join(", ")}: ${workspaces.length} workspace(s) (${workspaces.join(", ") || "none"}); dependency directories ${closure.dependencyDirs.join(", ")}`);
  return { manifests: workspaces.map((dir) => path.posix.join(dir, "Cargo.toml")), hasCargo: allManifests.length > 0 };
}

async function cargoOutputPinForScope(options) {
  try { return cargoOutputPin({ ...options, manifests: (await committedCargoManifests(options)).manifests }); }
  catch (error) { return { refusal: error.message }; }
}

export function seamLockFor({ o, root, snapshotsAt, commit, snap, tag }) {
  if (!/^[0-9a-f]{40}$/.test(String(commit))) return { lock: {}, body: null };
  const identity = processIdentity(process.pid, { platform: o.platform, spawnSync: (c, a, opts) => o.spawn(c, a, opts), memoSelf: true });
  let executorKind = null; let client = null;
  try { const ex = (o.resolveExecutor ?? gateResolveExecutor)({ env: o.env, platform: o.platform, exists: o.exists, which: whichIn(o), readFile: o.readFile }); executorKind = ex?.kind ?? null; client = brokerClientOf(o, ex) ?? null; } catch { executorKind = null; client = null; }
  if (!identity && executorKind === "broker") return { refusal: `${tag} BLOCKED: RK_SEAM_IDENTITY: this process's birth identity could not be read (ps), so the snapshot lock the broker requires cannot be written; nothing ran` };
  if (executorKind !== "broker") {
    if (!identity) o.err(`${tag} note: this process's birth identity could not be read; the snapshot lock is the legacy one (no broker on this host)`);
    return { lock: {}, body: null };
  }
  const snapshotPath = path.join(snapshotsAt, snap.repositoryOf(root).key);
  const judge = snapshotReclaimJudge({ o, client, snapshotPath });
  const body = snapshotLockBody({ identity, commit });
  return { lock: { body, judge }, body };
}

function releaseSeamLock({ o, release, seamBody, tag }) {
  try {
    if (!release) return;
    if (!seamBody || (seamRunState.unsettled === 0 && seamRunState.open === 0)) release();
    else o.err(`${tag} note: the snapshot lock ${release.lockFile ?? ""} is kept: ${seamRunState.unsettled} seam row(s) of this run ended without a settled result and ${seamRunState.open} seam run(s) or stage(s) ended before counting theirs (killed, timed out, cancelled or failed), so a broker job may still be finishing; the lock is reclaimed on the broker's proof`);
  } catch {  }
}

async function takeRunLock({ o, checkout, snapshotsAt, commit, snap, tag, route = "door", kind = route === "check" ? "check" : "run" }) {
  const refuse = (message, created) => { o.err(route === "check" ? `${tag} RK_CHECK_ERROR: ${message}; nothing ran${created === false ? ", nothing created" : ""}` : `${tag} BLOCKED: ${message}; nothing ran${created === false ? ", nothing created" : ""}`); return { exit: route === "check" ? 2 : 1 }; };
  const taken = seamLockFor({ o, root: checkout, snapshotsAt, commit, snap, tag });
  if (taken.refusal) { o.err(taken.refusal); return { exit: route === "check" ? 2 : 1 }; }
  let release;
  try {
    release = await (o.takeSnapshotLock ?? snap.takeSnapshotLock)({ checkout, root: snapshotsAt, lock: taken.lock, run: { kind, commit } });
  }
  catch (e) {
    if (e.code === "busy") return refuse(e.message);
    if (e.code === "refused") return refuse(e.message, false);
    if (e.code === "error") { o.err(`${tag} RK_CHECK_ERROR: snapshot lock ${e.message}; nothing ran`); return { exit: 2 }; }
    throw e;
  }
  o.out(`${tag} snapshot lock held ${release.token}${release.coHeld ? ` (co-held at ${release.lockFile})` : release.reclaimed ? ` (reclaimed from ${release.reclaimed.from}: ${release.reclaimed.proof})` : ""}`);
  return { release, body: taken.body, view: snap.lockView(release) };
}

async function bindUnitCargo({ o, git, root, ds, executor, which, scopeDirs, extraWorkspaces = [], onlyWorkspaces = null }) {
  let selection;
  try { selection = await committedCargoManifests({ o, git, root, commit: ds.commit, scopeDirs, extraWorkspaces }); }
  catch (error) { return { refusal: error.message }; }
  const { manifests, hasCargo } = selection;
  if (!hasCargo) return { env: {}, note: null, cleanup() {} };
  let checkoutReal = root; try { checkoutReal = fs.realpathSync.native(root); } catch {  }
  const targetDirs = {};
  if (executor.kind === "broker") {
    const tracked = new Set(manifests);
    const bodies = new Map();
    const declaresWorkspace = (m) => {
      if (!bodies.has(m)) { const r = git("show", `${ds.commit}:${m}`); bodies.set(m, failed(r) ? null : text(r)); }
      return bodies.get(m);
    };
    for (const m of manifests) {
      let dir = path.posix.dirname(m); let nearest = null; let found = null;
      for (;;) {
        const candidate = dir === "." ? "Cargo.toml" : `${dir}/Cargo.toml`;
        if (tracked.has(candidate)) {
          nearest ??= dir;
          const body = declaresWorkspace(candidate);
          if (body === null) return { refusal: `cannot read ${candidate} of ${ds.commit.slice(0, 12)}` };
          if (/^\s*\[workspace(?:\.[^\]]*)?\]/m.test(body)) { found = dir; break; }
        }
        if (dir === ".") break;
        dir = path.posix.dirname(dir);
      }
      targetDirs[found ?? nearest ?? path.posix.dirname(m)] = null;
    }
  }
  if (executor.kind !== "broker") {
    const resolved = cargoOutputPin({ o, git, root, commit: ds.commit, executor, snapshot: ds.path, manifests });
    if (resolved.refusal) return { refusal: resolved.refusal };
    const relOf = (w) => { for (const base of [root, checkoutReal]) { const r = path.relative(base, w); if (!r.startsWith("..") && !path.isAbsolute(r)) return posix(r) || "."; } return posix(w); };
    for (const [workspaceRoot, target] of resolved.workspaces ?? []) targetDirs[relOf(workspaceRoot)] = target;
  }
  const workspaces = Object.keys(targetDirs);
  if (o.platform === "win32" && executor.kind !== "broker") {
    if (workspaces.length === 0) return { refusal: "the selected closure has no Cargo workspace; a direct Windows host cannot wrap undeclared Cargo calls" };
    const only = Array.isArray(onlyWorkspaces) ? workspaces.filter((w) => onlyWorkspaces.includes(w)) : [];
    if (workspaces.length > 1 && only.length === 1) return { targetDirs, env: { CARGO_TARGET_DIR: targetDirs[only[0]] }, note: `output directory for the Cargo workspace ${only[0]}: ${targetDirs[only[0]]} (the checkout's); this stage builds no other workspace (${workspaces.filter((w) => w !== only[0]).join(", ")})`, cleanup() {} };
    if (workspaces.length > 1) return { refusal: `the commit holds ${workspaces.length} Cargo workspaces (${workspaces.join(", ")}) and a direct Windows host has no per-call wrapper to bind each to its own target directory` };
    return { targetDirs, env: { CARGO_TARGET_DIR: Object.values(targetDirs)[0] }, note: `output directory for the Cargo workspace: ${Object.values(targetDirs)[0]} (the checkout's)`, cleanup() {} };
  }
  const shimModule = await import("../cargo-target-shim.mjs");
  let broker = null; let realCargo = null;
  if (executor.kind === "broker") {
    let sb;
    try { sb = await seamBrokerFor({ o, root, ds, executor, which }); } catch (error) { return { refusal: `the broker client of the seam cannot be resolved (${error.code ?? "error"}: ${error.message})` }; }
    broker = { checkoutDirs: Object.fromEntries(workspaces.map((w) => [w, path.join(checkoutReal, ...(w === "." ? [] : w.split("/")))])), section: sb };
    realCargo = directCargoBinOf(o);
  } else {
    realCargo = realCargoOf(which("cargo"));
    if (!realCargo) return { refusal: "no cargo on PATH to wrap for the unit stages" };
  }
  let installed; let dir = null;
  try { installed = (o.installCargoShim ?? shimModule.installCargoShim)({ base: os.tmpdir(), snapshotRoot: ds.path, targetDirs, broker, realCargo, platform: o.platform, onDir: (d) => { dir = d; } }); }
  catch (error) { if (dir) fs.rmSync(dir, { recursive: true, force: true }); return { refusal: `the runtime cargo wrapper cannot be installed (${error.message})` }; }
  const scan = shimModule.shimScanEnv(o.env, installed);
  const delta = Object.fromEntries(Object.entries(scan).filter(([k, v]) => o.env[k] !== v));
  const { CARRIED_CARGO_MAP_ENV, settlePendingSeam } = await import("../stage-seam.mjs");
  const { readLedgerDir } = await import("../cargo-ledger.mjs");
  const seamCounted = installed.mode === "broker";
  if (seamCounted) seamRunState.open += 1;
  let counted = false;
  return {
    targetDirs,
    env: { ...delta, ...(installed.mode === "broker" ? { [CARRIED_CARGO_MAP_ENV]: installed.mapFile } : {}) }, note: `runtime cargo wrapper ${installed.shim} (${installed.mode}): each cargo call a unit stage reaches binds its workspace's checkout target directory or is refused`,
    check: async () => { settlePendingSeam(installed.ledgerDir, { env: o.env }); return readLedgerDir(installed.ledgerDir).problems ?? []; },
    cleanup: () => {
      if (seamCounted && !counted) {
        counted = true;
        try { settlePendingSeam(installed.ledgerDir, { env: o.env }); const { entries, malformed } = readLedgerDir(installed.ledgerDir); seamRunState.unsettled += entries.filter((e) => e.mode === "seam" && e.settled !== true).length + malformed; }
        catch { seamRunState.unsettled += 1;  }
        seamRunState.open -= 1;
      }
      fs.rmSync(installed.dir ?? dir, { recursive: true, force: true });
    },
  };
}

async function runUnitSnapshot(o, args, root, git, io, option) {
  const tag = "rightkit-gate:";
  const selector = option("--unit");
  if (o.env.TAURI_CONFIG !== undefined) { o.err(`${tag} BLOCKED: RK_TAURI_CONFIG_OVERRIDE: TAURI_CONFIG is set in the environment; a commit-only build refuses it; nothing ran`); return 1; }
  const match = /^(?:npm:@rightkit\/([a-z0-9-]+)|cargo:(rightkit-[a-z0-9-]+))$/.exec(selector);
  const manifest = match && (match[1] ? `packages/${match[1]}/package.json` : `crates/${match[2]}/Cargo.toml`);
  if (!manifest) { o.err(`${tag} BLOCKED: unit needs npm:@rightkit/<name> or cargo:rightkit-<name>`); return 1; }
  const toolRun = option("--to") === "tool";
  if (toolRun) {
    const { toolPlan } = await import("../tool-build.mjs");
    try { toolPlan({ selector, platform: o.platform }); } catch (e) { o.err(`${tag} BLOCKED: ${e.message}; nothing ran`); return 1; }
  }
  const snap = await import("../snapshot.mjs");
  let selected;
  try { selected = snap.resolveCommit(root, option("--commit") ?? "HEAD"); }
  catch (e) { o.err(`${tag} cannot resolve ${option("--commit") ?? "HEAD"} to a commit: ${e.message}`); return 2; }
  const commit = selected.commit;
  for (const file of [".rightkit-local-build.json", manifest]) if (failed(git("cat-file", "-e", `${commit}:${file}`))) { o.err(`${tag} BLOCKED: unit and local grant must be tracked canonical files of ${commit.slice(0, 12)} (${file} is not)`); return 1; }
  const which = (cmd) => { const r = o.spawn(o.platform === "win32" ? "where" : "which", [cmd]); return failed(r) ? [] : text(r).split(/\r?\n/).map((l) => l.trim()).filter(Boolean); };
  const executor = (o.resolveExecutor ?? gateResolveExecutor)({ env: o.env, platform: o.platform, exists: o.exists, which, readFile: o.readFile }); applyExecutorEnv(o, executor);
  if (executor.kind === "refuse") { o.err(`${tag} BLOCKED: ${executor.problem}`); return 1; }
  if (option("--ci-proof-out") && executor.kind !== "broker") { o.err(`${tag} BLOCKED: --ci-proof-out requires the managed snapshot broker`); return 1; }
  { const decided = routePlan(o, { to: option("--to"), stages: [], executor });
    if (decided.refusal?.code === "RK_BROKER_CAPABILITY_MISSING") { o.err(`${tag} BLOCKED: ${decided.refusal.code}: ${decided.refusal.message}; nothing ran`); return 1; } }
  const common = git("rev-parse", "--git-common-dir");
  if (failed(common) || !text(common).trim()) { o.err(`${tag} cannot read the git directory`); return 2; }
  const buildSnapshotsAt = o.snapshotRoot ?? snap.snapshotRoot({ platform: o.platform, env: o.env });
  { const mismatch = await declaredSnapshotRootRefusal(o, executor, buildSnapshotsAt); if (mismatch) { o.err(`${tag} BLOCKED: ${mismatch.code}: ${mismatch.message}; nothing ran`); return 1; } }
  const snapshotsAt = option("--to") === "check" ? snap.classASnapshotRoot(buildSnapshotsAt) : buildSnapshotsAt;
  const taken = io.unitListLock ?? await takeRunLock({ o, checkout: root, snapshotsAt, commit, snap, tag, kind: `${option("--to")} ${option("--unit") ?? "(unit)"}` });
  if (taken.exit !== undefined) return taken.exit;
  let started = false;
  try {
    let synced;
    try { synced = (o.syncSnapshot ?? snap.syncSnapshot)({ checkout: root, rev: commit, root: snapshotsAt, lock: { held: taken.view } }); }
    catch (e) { o.err(`${tag} ${e.code === "error" ? "RK_CHECK_ERROR" : "BLOCKED"}: snapshot ${e.message}; nothing ran`); return e.code === "error" ? 2 : 1; }
    started = true;
    o.out(`${tag} snapshot ${synced.path} is commit ${synced.commit} tree ${synced.tree} (written=${synced.written} removed=${synced.removed} unchanged=${synced.unchanged})${synced.removedPaths?.length ? ` removed: ${synced.removedPaths.join(", ")}` : ""}${synced.coHeld ? " (co-held: verified without mutating)" : ""}`);
    if (synced.preservedDirs?.length) o.out(`${tag} preserved same-commit staged output dir(s): ${synced.preservedDirs.join(", ")}`);
    if (synced.identity) o.out(`${tag} source identity ${synced.identity.file}: ${synced.identity.written ? "written" : synced.identity.kept ? "kept" : `not written (${synced.identity.reason})`}`);
    const initialUnitLedger = Array.isArray(synced.preservedEntries) && synced.preservedEntries.length
      ? synced.preservedEntries.map((e) => ({ ...e, kind: "generated", producer: { stage: "preserved", step: "sync" } }))
      : [];
    const ds = { lock: taken.view, path: synced.path, commit: synced.commit, tree: synced.tree, root: snapshotsAt, ledger: { entries: initialUnitLedger } };
    if (io[UNIT_LIST_UNION]) return await runUnionSnapshot({ o, io, root, git, ds, union: io[UNIT_LIST_UNION], unitListClassA: io.unitListClassA });
    let privateUnit;
    try { privateUnit = privateUnitManifest({ selector, content: o.readFile(path.join(ds.path, manifest)) }); }
    catch (e) { o.err(`${tag} BLOCKED: ${e.message}; nothing ran`); return 1; }
    if (privateUnit.private && !["check", "compile"].includes(option("--to"))) { o.err(`${tag} BLOCKED: ${selector} is private and cannot be packaged, qualified or published`); return 1; }
    let consumerScope = [];
    if (match[2] && !toolRun) {
      try { consumerScope = [...new Set((JSON.parse(fs.readFileSync(path.join(ds.path, "ci", "gate.config.json"), "utf8")).rust?.[match[2]]?.consumerRows ?? []).map((row) => path.posix.dirname(String(row.manifestPath))))]; }
      catch { consumerScope = []; }
    }
    if (selector === "npm:@rightkit/release" && o.platform === "darwin") consumerScope = [...new Set([...consumerScope, "."])];
    const bound = option("--to") === "check" || privateUnit.private ? { env: {}, cleanup() {} } : await bindUnitCargo({ o, git, root, ds, executor, which, scopeDirs: [path.posix.dirname(manifest)], extraWorkspaces: consumerScope, ...(toolRun ? { onlyWorkspaces: [path.posix.dirname(manifest)] } : {}) });
    if (bound.refusal) { o.err(`${tag} BLOCKED: RK_SNAPSHOT_OUTPUT_UNPINNED: ${bound.refusal}; nothing ran`); return 1; }
    if (bound.note) o.out(`${tag} ${bound.note}`);
    const envExtra = bound.env;
    try {
    let checkout = root; try { checkout = fs.realpathSync.native(root); } catch {  }
    const source = { checkout, commit: ds.commit, tree: ds.tree };
    const reportOut = option("--receipt-out");
    const { runUnitGate, resolveUnit } = await import("../unit-gate.mjs");
    const { localBuildGrantedAt } = await import("../local-publish.mjs");
    const stageGuard = { start: (stage) => openSnapshotStage({ o, ds, root, stage: `unit:${stage}`, tag }), end: async (stage) => {
        if (!(await closeSnapshotStage({ o, ds, root, stage: `unit:${stage}`, step: `unit:${stage}`, tag })).ok) return false;
        const calls = bound.check ? await bound.check() : [];
        for (const p of calls.slice(0, 10)) o.err(`${tag} RK_CHECK_ERROR: [unit:${stage}] a cargo call the unit stage made did not complete: ${typeof p === "string" ? p : JSON.stringify(p)}`);
        return calls.length === 0;
      } };
    const unitDir = path.posix.dirname(manifest);
    const shared = io.unitListClassA?.dirs?.includes(unitDir) ? io.unitListClassA : null;
    const unitEnvExtra = { ...envExtra, ...(executor.kind === "broker" ? { RUSTRIGHT_GATE_COMMIT: ds.commit, RUSTRIGHT_CLASS_A: path.join(path.dirname(path.dirname(path.resolve(ds.path))), "class-a-verdicts", verdictFileName({ commit: ds.commit, scope: shared ? shared.dirs : [unitDir], workspace: "." })), ...gateLockFileEnv(ds.lock?.lockFile) } : {}) };
    const runCheck = async (tier) => {
      const memoKey = `${ds.commit}:${tier}`;
      if (shared && shared.memo.has(memoKey)) { const remembered = shared.memo.get(memoKey); o.out(`${tag} class A (${tier} tier) of this unit list already ${remembered === 0 ? "passed" : `failed (exit ${remembered})`} on ${ds.commit.slice(0, 12)}: not run again`); return remembered; }
      const scopes = shared ? shared.dirs : [unitDir];
      const code = await (o.runCheck ?? (() => main(["check", "--commit", ds.commit, "--full-a", "--snapshot", ds.path, "--rule-tier", tier, ...scopes.flatMap((d) => ["--scope", d])], { ...io, cwd: root, snapshotLock: ds.lock, snapshotLedger: ds.ledger?.entries ?? [] })))(tier);
      if (shared) shared.memo.set(memoKey, code);
      return code;
    };
    if (privateUnit.private) {
      if (!localBuildGrantedAt(source)) { o.err(`${tag} BLOCKED: ${selector} requires the committed local-build grant`); return 1; }
      if (option("--to") === "compile") {
        try {
          const { knownRedEntry } = await import("../unit-gate.mjs");
          const red = knownRedEntry({ unit: privateUnit, root: ds.path, platform: o.platform });
          if (red) { o.err(`${tag} BLOCKED: ${selector} is known red (${red.host}: ${red.reason}); nothing compiled`); return 1; }
        } catch (e) { o.err(`${tag} BLOCKED: ${e.message}; nothing compiled`); return 1; }
      }
      const report = { schema: "rightkit.unit-gate-report/1", unit: privateUnit, commit: ds.commit, tree: ds.tree, executor: executor.kind, stages: {} };
      const save = () => { if (reportOut) o.writeFile(path.resolve(o.cwd, reportOut), `${JSON.stringify(report, null, 2)}\n`); };
      for (const stage of option("--to") === "compile" ? ["check", "compile"] : ["check"]) {
        let code = 1;
        if (await openSnapshotStage({ o, ds, root, stage, tag })) {
          try {
            code = stage === "check" ? await runCheck("compile") : await main(["--all", "--commit", ds.commit, "--snapshot", ds.path, "--scope", unitDir], {
              ...io, cwd: root, readStdin: () => "", snapshotLock: ds.lock, classAEarlier: true, snapshotLedger: ds.ledger?.entries ?? [],
              onCompileLedger: (entries) => { ds.compileAdmitted = entries; }, [PRIVATE_SCOPED_COMPILE]: { selector, unitDir },
            });
          } catch (e) { o.err(`${tag} ${selector} ${stage}: ${e.message}`); code = 1; }
          if (!(await closeSnapshotStage({ o, ds, root, stage, step: `unit:${stage}`, tag })).ok) code = 1;
        }
        report.stages[stage] = { ok: code === 0, code }; save();
        if (code !== 0) return code;
      }
      return 0;
    }
    if (toolRun) {
      const { runUnitTool } = await import("../tool-build.mjs");
      return await runUnitTool({ selector, root: ds.path, commonDir: path.resolve(root, text(common).trim()), commit: ds.commit, tree: ds.tree, executor, env: o.env, platform: o.platform, source, envExtra: unitEnvExtra, targetDirs: bound.targetDirs ?? {},
        resolve: (sel, r) => resolveUnit(sel, r, { granted: () => localBuildGrantedAt(source) }),
        ...(o.toolBuildDeps ?? {}),
        stageGuard, check: runCheck, out: o.out, err: o.err,
        ...(reportOut ? { writeReport: (report) => o.writeFile(path.resolve(o.cwd, reportOut), `${JSON.stringify(o.brokerException ? { ...report, brokerException: o.brokerException } : report, null, 2)}\n`) } : {}),
      });
    }
    return await runUnitGate({ selector, to: option("--to"), root: ds.path, commonDir: path.resolve(root, text(common).trim()), commit: ds.commit, tree: ds.tree, executor, env: o.env, platform: o.platform, source, envExtra: unitEnvExtra, ciProofOut: option("--ci-proof-out") ?? null,
      resolve: (sel, r) => resolveUnit(sel, r, { granted: () => localBuildGrantedAt(source) }),
      ...(o.loadUnitOwner ? { loadOwner: o.loadUnitOwner } : {}),
      ...(o.unitGateDeps ?? {}),
      stageGuard, check: runCheck, out: o.out, err: o.err,
      ...(reportOut ? { writeReport: (report) => o.writeFile(path.resolve(o.cwd, reportOut), `${JSON.stringify(o.brokerException ? { ...report, brokerException: o.brokerException } : report, null, 2)}\n`) } : {}),
    });
    } finally { bound.cleanup(); }
  } finally {
    if (io.unitListLock) { if (started) io.unitListLock.started = true; }
    else releaseSeamLock({ o, release: taken.release, seamBody: started ? taken.body : null, tag });
  }
}

async function runUnionSnapshot({ o, io, root, git, ds, union, unitListClassA }) {
  const tag = "rightkit-gate:";
  const { localBuildGrantedAt, consumerRows } = await import("../local-publish.mjs");
  const { knownRedEntry } = await import("../unit-gate.mjs");
  const source = { checkout: root, commit: ds.commit, tree: ds.tree };
  if (!localBuildGrantedAt(source)) { o.err(`${tag} BLOCKED: unit list requires the committed local-build grant`); return 1; }
  let config;
  try {
    config = JSON.parse(o.readFile(path.join(ds.path, "ci/gate.config.json")));
    union.consumerDirs = [];
    for (const row of union.selected) {
      const file = row.selector.startsWith("cargo:") ? `${row.dir}/Cargo.toml` : `${row.dir}/package.json`;
      if (failed(git("cat-file", "-e", `${ds.commit}:${file}`))) throw new Error(`${file} is absent from the selected commit`);
      const unit = privateUnitManifest({ selector: row.selector, content: o.readFile(path.join(ds.path, file)) });
      const red = knownRedEntry({ unit, root: ds.path, platform: o.platform });
      if (red) throw new Error(`${row.selector} is known red (${red.host}: ${red.reason})`);
      if (unit.kind === "cargo") for (const consumer of consumerRows(unit.name, config.rust?.[unit.name] ?? {})) {
        for (const required of [consumer.manifestPath, consumer.manifestPath.replace(/Cargo\.toml$/, "Cargo.lock")]) if (failed(git("cat-file", "-e", `${ds.commit}:${required}`))) throw new Error(`${required} is absent from the selected commit`);
        const dir = path.posix.dirname(consumer.manifestPath);
        union.consumerDirs.push(dir); unitListClassA.dirs.push(dir);
      }
    }
    unitListClassA.dirs = [...new Set(unitListClassA.dirs)];
  } catch (error) { o.err(`${tag} BLOCKED: cannot prepare unit-list scope: ${error.message}`); return 1; }
  if (!await openSnapshotStage({ o, ds, root, stage: "check", tag })) return 1;
  let check = 1;
  try { check = await (o.runCheck ?? (() => main(["check", "--commit", ds.commit, "--full-a", "--snapshot", ds.path, "--rule-tier", "compile", ...unitListClassA.dirs.flatMap((dir) => ["--scope", dir])], { ...io, cwd: root, snapshotLock: ds.lock, snapshotLedger: ds.ledger?.entries ?? [], [UNIT_LIST_UNION]: union, ...((ds.ledger?.entries ?? []).length === 0 ? { snapshotProvedBefore: ds.path } : {}) })))("compile"); }
  catch (error) { o.err(`${tag} unit-list check: ${error.message}`); }
  if (!(await closeSnapshotStage({ o, ds, root, stage: "check", tag })).ok || check !== 0) return check || 1;
  if (!await openSnapshotStage({ o, ds, root, stage: "compile", tag })) return 1;
  let code = 1;
  let together = null;
  try {
    const ex = (o.resolveExecutor ?? gateResolveExecutor)({ env: o.env, platform: o.platform, exists: o.exists, which: whichIn(o), readFile: o.readFile });
    if (ex?.kind === "broker" && union.selected.every((row) => row.selector.startsWith("cargo:"))) together = { client: brokerClientOf(o, ex) };
  } catch { together = null; }
  if (together) {
    try {
      const { compileTogether } = await import("../gate/compile.mjs");
      const verdictFile = path.join(path.dirname(path.dirname(path.resolve(ds.path))), "class-a-verdicts", verdictFileName({ commit: ds.commit, scope: unitListClassA.dirs, workspace: "." }));
      const run = await compileTogether({
        snapshot: path.resolve(ds.path), commit: ds.commit, crates: union.selected.map((row) => row.selector.slice("cargo:".length)), rustConfig: config.rust ?? {},
        platform: o.platform, client: together.client ?? "rustright", env: { ...o.env, ...gateLockFileEnv(ds.lock?.lockFile) }, verdictFile, storeDir: `${path.resolve(ds.path)}.calls`,
        out: (line) => o.out(`${tag} ${line}`), onUnsettled: () => { seamRunState.unsettled += 1; },
        gitDir: (() => { const c = git("rev-parse", "--git-common-dir"); return failed(c) ? null : path.resolve(root, text(c).trim()); })(),
      });
      union.fresh = { ...run, tree: ds.tree, platform: o.platform };
      code = run.code;
    } catch (error) { o.err(`${tag} unit-list compile (together): ${error.stack ?? error.message}`); code = 1; }
    const closedTogether = await closeSnapshotStage({ o, ds, root, stage: "compile", tag });
    union.verified = closedTogether.ok;
    return closedTogether.ok ? code : 1;
  }
  try {
    code = await main(["--all", "--commit", ds.commit, "--snapshot", ds.path, ...unitListClassA.dirs.flatMap((dir) => ["--scope", dir])], {
      ...io, cwd: root, readStdin: () => "", snapshotLock: ds.lock, classAEarlier: true, snapshotLedger: ds.ledger?.entries ?? [],
      onCompileLedger: (entries) => { ds.compileAdmitted = entries; }, [UNIT_LIST_UNION]: union,
      verifyUnionSnapshot: async () => { await verifyDoorSnapshot(o, ds, root, { ledger: ds.ledger?.entries ?? [] }); return true; },
    });
  } catch (error) { o.err(`${tag} unit-list compile: ${error.message}`); }
  const closed = await closeSnapshotStage({ o, ds, root, stage: "compile", tag });
  union.verified = closed.ok && union.completed === true && union.sharedClean === true;
  return closed.ok ? code : 1;
}

export function snapshotRouteSelected(o) {
  return o.env?.GITHUB_ACTIONS !== "true";
}

export function snapshotAppRootOf(snapshotDir, appDir = ".") {
  return appDir === "." ? snapshotDir : path.join(snapshotDir, ...appDir.split("/"));
}

function sourceSplitOf({ root, ds, appDir }) {
  let checkout = root;
  try { checkout = fs.realpathSync.native(root); } catch {  }
  return { checkout, snapshot: ds.path, commit: ds.commit, tree: ds.tree, appDir };
}

export function snapshotRouteRefusal(o) {
  const which = (cmd) => { const r = o.spawn(o.platform === "win32" ? "where" : "which", [cmd]); return failed(r) ? [] : text(r).split(/\r?\n/).map((l) => l.trim()).filter(Boolean); };
  const executor = (o.resolveExecutor ?? gateResolveExecutor)({ env: o.env, platform: o.platform, exists: o.exists, which, readFile: o.readFile });
  if (executor.kind === "refuse") return { code: "RK_SNAPSHOT_BROKER_UNAVAILABLE", message: executor.problem };
  return null;
}

export const ROUTE_REFUSAL_CODES = Object.freeze(["RK_TAURI_CONFIG_OVERRIDE", "RK_STAGE_HOST_MISMATCH", "RK_SNAPSHOT_BROKER_UNAVAILABLE", "RK_BROKER_CAPABILITY_MISSING", "RK_BROKER_UNAVAILABLE",
  ...SIGNING_REFUSAL_CODES,
  "NATIVE_HELPERS_INVALID"]);
export const ROUTE_PROBE_STAGES = Object.freeze(["check", "compile", "package"]);
export const ROUTE_SCHEMA = "rightkit-gate.route/1";


export function sealedProviderOf(sealed, { readFile = (f) => fs.readFileSync(f) } = {}) {
  if (!sealed?.manifest) return null;
  try {
    const bytes = readFile(sealed.manifest);
    if (createHash("sha256").update(bytes).digest("hex") !== sealed.digest) return null;
    const provider = JSON.parse(String(bytes)).distribution?.provider;
    return typeof provider === "string" ? provider : null;
  } catch { return null; }
}

export function routePlan(o, { to, stages, executor, appConfig = null, stagePlatform = null }) {
  const refuse = (code, stage, message) => ({ code, stage, message });
  const hosted = o.env.GITHUB_ACTIONS === "true";
  const snapshot = !hosted && snapshotRouteSelected(o);
  const route = hosted ? "hosted" : "snapshot";
  if (snapshot) {
    if (o.env.TAURI_CONFIG !== undefined) return { route, refusal: refuse("RK_TAURI_CONFIG_OVERRIDE", to, "TAURI_CONFIG is set in the environment; it would replace the commit's Tauri configuration (externalBin included) for every build below, so a commit-only build refuses it") };
    const hostNeeded = STAGE_NATIVE_HOST[stagePlatform];
    if (stagePlatform && stages.includes("package") && hostNeeded && o.platform !== hostNeeded) {
      return { route, refusal: refuse("RK_STAGE_HOST_MISMATCH", to, `--to ${to} --platform ${stagePlatform} builds the ${stagePlatform} artifact, which is constructed only on a ${hostNeeded === "darwin" ? "Mac" : "Windows"} host (this host is ${o.platform}); a Mac or Windows artifact is never cross-built from another platform, so nothing was started`) };
    }
    const refused = to === "check" ? null : snapshotRouteRefusal(o);
    if (refused) return { route, refusal: refuse(refused.code, to, refused.message) };
  }
  if (snapshot && appConfig?.config && o.platform === "darwin") {
    const macRun = stages.includes("package") && stagePlatform === "mac";
    if (macRun) {
      const problem = nativeHelpersRefusalText(appConfig.config);
      if (problem) return { route, refusal: refuse("NATIVE_HELPERS_INVALID", to, problem) };
    }
  }
  if (executor?.kind === "refuse") return { route, refusal: refuse("RK_BROKER_UNAVAILABLE", to, executor.problem) };
  return { route, refusal: null };
}

export function nativeHelpersRefusalText(config) {
  try { nativeHelpersFromConfig(config); return null; }
  catch (error) { if (error?.code === "NATIVE_HELPERS_INVALID") return String(error.message); throw error; }
}

export function routeAppConfig({ git, commit, appDir = ".", platform = null }) {
  if (!commit) return null;
  const show = (rel) => { const r = git("show", `${commit}:${path.posix.normalize(appDir === "." ? rel : `${appDir}/${rel}`)}`); return failed(r) ? null : text(r); };
  const raw = show("right-release.config.json");
  if (raw === null) return null;
  let config;
  try { config = JSON.parse(raw); } catch { return null; }
  const list = (c, rel) => { const r = git("ls-tree", "-r", "--name-only", c, "--", rel); return failed(r) ? null : text(r).split(/\r?\n/).filter(Boolean); };
  return { config, readFile: show, listFiles: gitListRustFiles(list, commit, appDir), devPlatform: platform === "mac" || platform === "win" ? platform : null, nativePlatform: platform ?? null };
}

export function devTestPlatform(args) {
  const at = args.indexOf("--");
  const find = (list) => { const i = list.lastIndexOf("--platform"); return i < 0 ? null : list[i + 1] ?? null; };
  return (at >= 0 ? find(args.slice(at + 1)) : null) ?? find(at >= 0 ? args.slice(0, at) : args);
}

async function runRouteProbe(o, args, root, git, { to, platform, stages, appDir }) {
  const tag = "rightkit-gate: --route:";
  const option = (name) => { const i = args.indexOf(name); return i < 0 ? undefined : args[i + 1]; };
  const snap = await import("../snapshot.mjs");
  let selected;
  try { selected = snap.resolveCommit(root, option("--commit") ?? "HEAD"); }
  catch (e) { o.err(`${tag} cannot resolve ${option("--commit") ?? "HEAD"} to a commit: ${e.message}`); return 2; }
  const which = (cmd) => { const r = o.spawn(o.platform === "win32" ? "where" : "which", [cmd]); return failed(r) ? [] : text(r).split(/\r?\n/).map((l) => l.trim()).filter(Boolean); };
  const executor = (o.resolveExecutor ?? gateResolveExecutor)({ env: o.env, platform: o.platform, exists: o.exists, which, readFile: o.readFile });
  let plan;
  try { plan = routePlan(o, { to, stages, executor, stagePlatform: platform, appConfig: to !== "check" ? routeAppConfig({ git, commit: selected.commit, appDir, platform: devTestPlatform(args) }) : null }); }
  catch (e) { o.err(`${tag} ${e.message}`); return 2; }
  if (!plan.refusal && plan.route === "snapshot") {
    let at = null; try { at = o.snapshotRoot ?? snap.snapshotRoot({ platform: o.platform, env: o.env }); } catch { at = null; }
    const mismatch = at ? await declaredSnapshotRootRefusal(o, executor, at) : null;
    if (mismatch) plan = { ...plan, refusal: { code: mismatch.code, stage: to, message: mismatch.message } };
  }
  const dirty = o.spawn("git", ["status", "--porcelain", "--untracked-files=no"], { cwd: root, env: { ...o.env, GIT_OPTIONAL_LOCKS: "0" } });
  const version = JSON.parse(fs.readFileSync(new URL("../package.json", import.meta.url), "utf8")).version;
  o.out(JSON.stringify({
    schema: ROUTE_SCHEMA, gate: version, to, platform: platform ?? null, host: o.platform, app: appDir, commit: selected.commit,
    executor: executor.kind, route: plan.route,
    stages, refusal: plan.refusal, checkoutClean: failed(dirty) ? null : !text(dirty).trim(),
  }));
  return 0;
}

export function carriedEnv(carrier, base, extra = {}) {
  if (!carrier.carried) return { ...base, ...carrier.env, ...extra };
  const strip = (env) => {
    const out = { ...env };
    for (const key of Object.keys(out)) {
      if (/^(CARGO_TARGET_DIR|CARGO_BUILD_TARGET_DIR)$/i.test(key)) delete out[key];
    }
    return out;
  };
  return { ...strip(base), ...carrier.env, ...strip(extra) };
}

export const LINUX_SNAPSHOT_ROOT_MISMATCH = "RK_LINUX_BROKER_SNAPSHOT_ROOT_MISMATCH";
const ANSWERING_ROOTS_TIMEOUT_MS = 10_000;

export function readAnsweringRoots({ endpoint, identity, connect = (target) => net.connect({ path: target }), timeoutMs = ANSWERING_ROOTS_TIMEOUT_MS }) {
  return new Promise((resolve) => {
    let settled = false; let conn = null; let timer = null; let buffer = "";
    const finish = (result) => { if (settled) return; settled = true; clearTimeout(timer); try { conn?.destroy(); } catch {  } resolve(result); };
    const problem = (why) => finish({ ok: false, problem: why });
    try { conn = connect(endpoint); } catch (e) { problem(`cannot connect to the broker at ${endpoint} (${e?.code ?? e?.message ?? e})`); return; }
    timer = setTimeout(() => setImmediate(() => problem(`the broker at ${endpoint} reported no roots within ${timeoutMs} ms`)), timeoutMs);
    conn.on("connect", () => { try { conn.write(`${JSON.stringify({ type: "STATUS", protocol: BUILD_CONTROL_PROTOCOL, runtime: identity, id: HANDSHAKE_PROBE_ID })}\n`); } catch (e) { problem(`cannot send the probe to the broker at ${endpoint} (${e?.message ?? e})`); } });
    conn.on("data", (chunk) => {
      buffer += String(chunk);
      if (buffer.length > (1 << 21)) { problem("the broker's reply is too large"); return; }
      for (let at = buffer.indexOf("\n"); at >= 0; at = buffer.indexOf("\n")) {
        const line = buffer.slice(0, at); buffer = buffer.slice(at + 1);
        let event; try { event = JSON.parse(line); } catch { problem("the broker's reply is not JSON"); return; }
        if (event?.type === "STATUS" && event.roots && typeof event.roots === "object") {
          const root = event.roots.dataRoot;
          if (event.roots.schema !== "rustright.answering-roots.v1" || typeof root !== "string" || !path.isAbsolute(root)) { problem("the broker's STATUS roots are not rustright.answering-roots.v1 with an absolute dataRoot"); return; }
          finish({ ok: true, dataRoot: root }); return;
        }
        if (event?.type !== "HANDSHAKE" && event?.type !== "STATUS") { problem(`the broker answered ${event?.type ?? "something"} to the roots probe`); return; }
      }
    });
    const closed = () => problem(`the broker at ${endpoint} closed without reporting its roots (a broker that predates the answering roots)`);
    conn.on("error", (e) => problem(`the broker connection at ${endpoint} failed (${e?.code ?? e?.message ?? e})`));
    conn.on("close", closed); conn.on("end", closed);
  });
}

export async function queryBrokerDataRoot(o, executor) {
  try {
    const exe = resolveBrokerClient(executor.client, { platform: o.platform, readFile: o.readFile }).file;
    let real = exe; try { real = fs.realpathSync.native(exe); } catch { real = exe; }
    const identity = parseRuntimeIdentity(fs.readFileSync(path.join(path.dirname(real), RUNTIME_MANIFEST_FILE), "utf8"));
    if (!identity.ok) return { ok: false, problem: identity.problem };
    return await readAnsweringRoots({ endpoint: executor.socket, identity: identity.identity, ...(o.connectBroker ? { connect: o.connectBroker } : {}) });
  } catch (e) { return { ok: false, problem: e.message }; }
}

export async function declaredSnapshotRootRefusal(o, executor, snapshotsAt) {
  if (executor?.kind !== "broker" || executor.route !== LINUX_BROKER_ROUTE) return null;
  const answered = await (o.queryBrokerDataRoot ?? queryBrokerDataRoot)(o, executor);
  let dataRoot; let basis;
  if (answered?.ok) { dataRoot = answered.dataRoot; basis = "the broker reports its data root"; }
  else {
    dataRoot = envNamed(o.env, "DATA_ROOT") || envNamed(o.env, "MANAGED_ROOT") || envNamed(o.env, "EXTERNAL_ROOT");
    basis = `the broker did not report its roots (${answered?.problem ?? "no answer"}), so the DECLARED data root from the environment is the comparison (a declaration, not the broker's word)`;
  }
  if (!dataRoot) return null;
  const real = (p) => { try { return fs.realpathSync.native(p); } catch { return path.resolve(p); } };
  const expected = path.join(dataRoot, "snapshots");
  if (real(expected) === real(snapshotsAt)) return null;
  return { code: LINUX_SNAPSHOT_ROOT_MISMATCH, message: `the gate's snapshot root is ${snapshotsAt}, but the declared Linux broker admits snapshots only under ${expected} (${basis}); set "snapshotRoot": ${JSON.stringify(expected)} in ~/.config/rightkit/gate.json (the gate host configuration), then run again. Nothing was synced and no snapshot lock was taken` };
}

const brokerClientOf = (o, executor) => (executor?.route === LINUX_BROKER_ROUTE && executor.kind === "broker" ? executor.client : whichIn(o)("rustright").find((c) => path.isAbsolute(c)));
const brokerEnvOf = (o, executor) => (executor?.route === LINUX_BROKER_ROUTE && executor.env ? { ...o.env, ...executor.env } : o.env);
const whichIn = (o) => (cmd) => { const r = o.spawn(o.platform === "win32" ? "where" : "which", [cmd]); return failed(r) ? [] : text(r).split(/\r?\n/).map((l) => l.trim()).filter(Boolean); };

function seamBrokerOf({ o, root, executor = null, commit, snapshot, which = whichIn(o) }) {
  const found = executor?.route === LINUX_BROKER_ROUTE && executor.kind === "broker" ? executor.client : which("rustright").find((c) => path.isAbsolute(c));
  if (typeof found !== "string" || !(o.platform === "win32" ? path.win32 : path).isAbsolute(found)) throw Object.assign(new Error("a broker snapshot compile needs the RustRight client (`rustright`) by absolute path"), { code: "RK_SNAPSHOT_BROKER" });
  let client;
  try { client = resolveBrokerClient(found, { platform: o.platform }).file; } catch (e) { throw Object.assign(new Error(e.message), { code: e.code ?? "RK_BROKER_CLIENT_UNRESOLVED" }); }
  return {
    client, commit: { sha: commit.sha, tree: commit.tree }, snapshot: { path: snapshot.path, expectedTree: snapshot.expectedTree }, checkout: fs.realpathSync.native(root),
    outputRoots: [path.join(resolveManagedRoots({ env: o.env, platform: o.platform }).buildControl, "ws")], platform: o.platform,
  };
}
async function seamBrokerFor({ o, root, ds, executor = null, which = whichIn(o) }) {
  if (ds.seamBroker) return ds.seamBroker;
  ds.seamBroker = seamBrokerOf({ o, root, executor, commit: { sha: ds.commit, tree: ds.tree }, snapshot: { path: ds.path, expectedTree: ds.tree }, which });
  return ds.seamBroker;
}

async function snapshotCargoWorkspaces({ git, ds, root }) {
  const listed = git("ls-tree", "-r", "--name-only", "-z", ds.commit);
  if (failed(listed)) throw new Error(`cannot list the files of ${ds.commit.slice(0, 12)}: ${why(listed)}`);
  const manifests = text(listed).split("\0").filter((f) => f === "Cargo.toml" || f.endsWith("/Cargo.toml"));
  const { locateWorkspaceByWalk } = await import("../cargo-target-shim.mjs");
  let checkout = root; try { checkout = fs.realpathSync.native(root); } catch {  }
  const dirs = {};
  for (const m of manifests) {
    const file = path.join(ds.path, ...m.split("/"));
    let rel;
    try { rel = posix(path.relative(ds.path, path.dirname(locateWorkspaceByWalk(file, path.dirname(file))))) || "."; } catch { rel = posix(path.dirname(m)); }
    if (rel === ".." || rel.startsWith("../")) rel = posix(path.dirname(m)) || ".";
    dirs[rel] = path.join(checkout, ...(rel === "." ? [] : rel.split("/")));
  }
  return dirs;
}

function seamStageEnvOf({ ds, executor, appDir = "." }) {
  if (!ds || executor?.kind !== "broker" || !/^[0-9a-f]{40}$/.test(String(ds.commit))) return {};
  return {
    RUSTRIGHT_GATE_COMMIT: ds.commit,
    RUSTRIGHT_CLASS_A: path.join(path.dirname(path.dirname(path.resolve(ds.path))), "class-a-verdicts", verdictFileName({ commit: ds.commit, scope: appDir === "." ? null : [appDir], workspace: "." })),
    ...gateLockFileEnv(ds.lock?.lockFile),
  };
}

async function carrierForChildren({ o, ds, root, git, executor, stage, tag = "rightkit-gate:", appDir = "." }) {
  const none = { env: {}, carried: false, refusal: null, async finish() { return true; }, cleanup() {} };
  if (!ds || executor?.kind !== "broker") return none;
  let base = null;
  try {
    if (!git) throw new Error("the gate's git reader is missing");
    const { installStageCarrier } = await import("../stage-seam.mjs");
    const sb = await seamBrokerFor({ o, root, ds, executor });
    const checkoutDirs = await snapshotCargoWorkspaces({ git, ds, root });
    base = fs.mkdtempSync(path.join(os.tmpdir(), "rk-carrier-"));
    const installed = (o.installCarrier ?? installStageCarrier)({ base, snapshotRoot: ds.path, checkoutDirs, section: sb, known: Object.fromEntries(ds.carriedOutputs ?? []), platform: o.platform, env: o.env });
    o.out(`${tag} [${stage}] carrier (${installed.mode}): ${Object.keys(checkoutDirs).length} workspace(s); each right-release cargo call and each pnpm, node or QA step is one seam call filed in the stage ledger, with the broker's receipt read for it`);
    let finished = false;
    const cleanup = () => { try { installed.cleanup?.(); } catch {  } fs.rmSync(base, { recursive: true, force: true }); };
    seamRunState.open += 1;
    return {
      env: { ...installed.env, ...seamStageEnvOf({ ds, executor, appDir }) }, carried: true, refusal: null, cleanup,
      // A carrier installed before the compile stage ran learns the output directories that stage proved before its child goes on.
      know(known) {
        if (!installed.mapFile) return;
        const map = JSON.parse(fs.readFileSync(installed.mapFile, "utf8"));
        if (Object.keys(known).length) map.knownOutputDirs = known; else delete map.knownOutputDirs;
        writeFileAtomic(installed.mapFile, `${JSON.stringify(map, null, 2)}\n`, { mode: 0o644 });
      },
      async finish({ stage: at = stage } = {}) {
        if (finished) return true;
        finished = true;
        let problems; let counted = false;
        try {
          problems = await installed.problems();
          seamRunState.unsettled += installed.seamUnsettled?.() ?? 0;
          seamRunState.open -= 1; counted = true;
          for (const dir of installed.outputDirs?.() ?? []) ((ds.carriedByStage ??= {})[at] ??= new Set()).add(dir);
          for (const [root, dir] of installed.outputsByWorkspace?.() ?? []) (ds.carriedOutputs ??= new Map()).set(root, dir);
        } catch (error) { problems = [`the cargo ledger cannot be read (${error.message})`]; seamRunState.unsettled += 1;  if (!counted) seamRunState.open -= 1; } finally { cleanup(); }
        for (const p of problems.slice(0, 10)) o.err(`${tag} RK_CHECK_ERROR: [${at}] a broker call the right-release child made did not complete: ${typeof p === "string" ? p : JSON.stringify(p)}`);
        return problems.length === 0;
      },
    };
  } catch (error) {
    if (base) fs.rmSync(base, { recursive: true, force: true });
    return { ...none, refusal: `${error.code ?? "RK_CARGO_CARRIER"}: the stage's cargo carrier cannot be installed (${error.message})` };
  }
}

export function cargoOutputPin({ o, git, root, commit, executor, snapshot, manifests: selectedManifests }) {
  const listed = git("ls-tree", "-r", "--name-only", "-z", commit);
  if (failed(listed)) return { refusal: `cannot list the files of ${commit.slice(0, 12)}: ${why(listed)}` };
  const trackedManifests = text(listed).split("\0").filter((f) => f === "Cargo.toml" || f.endsWith("/Cargo.toml"));
  if (selectedManifests && selectedManifests.some((m) => !trackedManifests.includes(m))) return { refusal: "the scoped Cargo output map names a manifest outside the selected commit" };
  const manifests = selectedManifests ?? trackedManifests;
  if (manifests.length && (typeof snapshot !== "string" || !path.isAbsolute(snapshot))) return { refusal: "the output directory is resolved in the commit's snapshot and none was given" };
  const cargo = executor.cargo ?? ["cargo"];
  const snapshots = [path.resolve(snapshot ?? "/")];
  try { snapshots.push(fs.realpathSync.native(snapshot)); } catch {  }
  const toCheckout = (p) => {
    for (const base of snapshots) { const rel = path.relative(base, p); if (rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel))) return path.join(root, rel); }
    return p;
  };
  const workspaces = new Map();
  for (const m of manifests) {
    const file = path.join(snapshot, ...m.split("/"));
    const r = o.spawn(cargo[0], [...cargo.slice(1), "metadata", "--offline", "--format-version", "1", "--no-deps", "--manifest-path", file], { cwd: path.dirname(file), env: o.env });
    let doc = null;
    try { doc = failed(r) ? null : JSON.parse(text(r)); } catch { doc = null; }
    if (!doc || typeof doc.target_directory !== "string" || !path.isAbsolute(doc.target_directory) || typeof doc.workspace_root !== "string") return { refusal: `cargo metadata in the snapshot reported no absolute target_directory for ${m}${failed(r) ? ` (${why(r)})` : ""}` };
    workspaces.set(path.resolve(toCheckout(path.resolve(doc.workspace_root))), path.resolve(toCheckout(path.resolve(doc.target_directory))));
  }
  if (workspaces.size > 1) return { dir: null, workspaces, dirs: [...workspaces.values()] };
  return { dir: workspaces.size ? [...workspaces.values()][0] : null, workspaces, dirs: [...workspaces.values()] };
}

function buildNumberOf({ o, git, commit, tag }) {
  const shallow = git("rev-parse", "--is-shallow-repository");
  const count = failed(shallow) || text(shallow).trim() === "true" ? null : git("rev-list", "--count", commit);
  if (count && !failed(count) && /^[1-9][0-9]*$/.test(text(count).trim())) return { RIGHT_BUILD_NUMBER: text(count).trim() };
  o.out(`${tag} note: no build number for ${commit.slice(0, 12)} (the checkout is shallow or cannot count its history); an app that stamps CFBundleVersion will refuse with ASSEMBLY_VERSION_UNAVAILABLE`);
  return {};
}

function applyExecutorEnv(o, executor) {
  if (executor?.env && o.env) Object.assign(o.env, executor.env);
  if (o.brokerException && o.env && executor?.kind === "direct") o.env[NO_BROKER_ENV] = o.brokerException.exceptionId;
  if (executor?.note && o.out) o.out(`rightkit-gate: ${executor.note}`);
}

export function doorPath(o, gateFile = o.gateFile ?? fileURLToPath(import.meta.url), platform = o.platform ?? process.platform) {
  const bin = path.resolve(path.dirname(gateFile), "..", "..", "..", ".bin");
  const shim = path.join(bin, platform === "win32" ? "right-release.cmd" : "right-release");
  if (!(o.exists ?? fs.existsSync)(shim)) return {};
  const key = platform === "win32" ? Object.keys(o.env ?? {}).find((k) => k.toUpperCase() === "PATH") ?? "Path" : "PATH";
  return { [key]: `${bin}${path.delimiter}${(o.env ?? {})[key] ?? ""}` };
}

const STAGE_VALUE_FLAGS = Object.freeze(["--to", "--platform", "--tier", "--commit", "--receipt-in", "--receipt-out", "--unit", "--units-file", "--all-units-exception", "--receipt-dir", "--base", "--ci-proof-out", "--app-dir", "--qa-receipt"]);
const STAGE_BOOLEAN_FLAGS = Object.freeze(["--route", "--changed"]);

export function stageArgsProblem(args) {
  const at = args.indexOf("--");
  const gate = at < 0 ? args : args.slice(0, at);
  const seen = new Set();
  for (let i = 0; i < gate.length; i += 1) {
    const a = gate[i];
    if (STAGE_BOOLEAN_FLAGS.includes(a)) continue;
    if (STAGE_VALUE_FLAGS.includes(a)) {
      const value = gate[i + 1];
      if (value === undefined || value.startsWith("--")) return a === "--to" ? `--to needs a stage (${STAGES.join("|")})` : `${a} needs a value`;
      if (seen.has(a)) return `${a} was given twice`;
      seen.add(a); i += 1; continue;
    }
    return a.startsWith("-") ? `unknown option ${JSON.stringify(a)} (a value follows its flag as the next word: \`--commit <rev>\`, not \`--commit=<rev>\`)` : `unexpected argument ${JSON.stringify(a)}`;
  }
  return null;
}

export async function cargoProfileRuleLines({ tracked, snapshotDir, label }) {
  let rightkitRepo = false;
  if (tracked.includes(RIGHTKIT_IDENTITY_FILE)) { try { rightkitRepo = isRightKitIdentity(fs.readFileSync(path.join(snapshotDir, ...RIGHTKIT_IDENTITY_FILE.split("/")), "utf8")); } catch { rightkitRepo = false; } }
  if (rightkitRepo) return [];
  const appRoots = [...new Set(tracked.filter((f) => /(^|\/)right-release\.config\.(json|mjs)$/.test(f)).map((f) => path.posix.dirname(f)))].sort();
  const { scanCargoProfileContract, formatCargoProfileFindings } = await import("../cargo-profile-contract.mjs");
  return appRoots.flatMap((dir) => formatCargoProfileFindings(scanCargoProfileContract(path.join(snapshotDir, ...(dir === "." ? [] : dir.split("/"))), { sources: false }).filter((f) => f.rule === "profile-extra" && /^\[profile\.[^\]]+\] is not allowed/.test(f.message)), dir === "." ? label : dir));
}

export function cargoHomeOf(env, { realpath = fs.realpathSync, homedir = os.homedir } = {}) {
  let home = env.CARGO_HOME || path.join(env.USERPROFILE || env.HOME || homedir(), ".cargo");
  try { home = realpath(home); } catch {  }
  return home;
}

export const GATE_SELF = Symbol.for("rightkit-gate.self-call");
export const PROTECTED_RECORD_REF = "refs/remotes/origin/main";
export function genuineGithubRun({ env = {}, platform = process.platform, exists = fs.existsSync } = {}) {
  if (env.GITHUB_ACTIONS !== "true" || !env.GITHUB_RUN_ID || !env.RUNNER_OS) return false;
  const runtime = platform === "win32" ? "D:\\.rustright\\runtime" : platform === "darwin" ? "/Volumes/D/.rustright/runtime" : null;
  return !(runtime && exists(runtime));
}
export function callerRefusal({ args, env = {}, platform = process.platform, exists = fs.existsSync, selfCall = false }) {
  if (selfCall) return null;
  if (args.includes("--worktree")) return "--worktree is refused: the gate checks and builds the selected commit only, never the working folder (GC-A27 NN01)";
  const own = ["--class-a", "--all", "--snapshot"].filter((f) => args.includes(f));
  if (own.length) return `${own.join(", ")} ${own.length > 1 ? "are" : "is"} the gate's own call of itself and cannot be passed by a caller; run a stage with --to`;
  const github = genuineGithubRun({ env, platform, exists });
  if (env.GITHUB_ACTIONS === "true" && !github) return "GITHUB_ACTIONS=true is refused outside a genuine GitHub-hosted run (GITHUB_RUN_ID and RUNNER_OS set, no managed broker on the host): the hosted route builds the working checkout";
  if (args.includes("--receipt-in") && !github) return "--receipt-in is refused outside the publisher's GitHub run: a stage receipt is not taken from a caller on this host";
  return null;
}
export function ignoredCallerVariable(name, platform = process.platform, github = false) {
  const n = String(name).toUpperCase();
  if (n === "RIGHTKIT_SCRATCH_ROOT" || n === "RIGHTKIT_STAGE_SIDECAR_ALLOW_NESTED" || n === "RUSTRIGHT_OPERATION_DEADLINE_MS") return true;
  return !github && (platform === "win32" || platform === "darwin") && /^(RUSTRIGHT|RIGHTKIT)_(DATA_ROOT|MANAGED_ROOT|EXTERNAL_ROOT|GATE_ROOT|CONTROL_ROOT|RUNTIME_ROOT)$/.test(n);
}
export const QUIET_NOTICE_MS = 10_000;
const quietClock = { last: 0 };
export function withQuietNotice(write, { now = () => Date.now(), clock = quietClock, afterMs = QUIET_NOTICE_MS } = {}) {
  return (m) => {
    const t = now();
    if (clock.last && t - clock.last >= afterMs) write(`rightkit-gate: ${Math.round((t - clock.last) / 1000)} s passed since the gate's own last line`);
    clock.last = t;
    write(m);
  };
}
export async function main(argv, io = {}) {
  const o = {
    spawn: defaultSpawn, exists: fs.existsSync, readFile: (f) => fs.readFileSync(f, "utf8"), writeFile: fs.writeFileSync, mkdir: fs.mkdirSync, chmod: fs.chmodSync, readdir: fs.readdirSync,
    readStdin: () => { try { return process.stdin.isTTY ? "" : fs.readFileSync(0, "utf8"); } catch { return ""; } },
    out: withQuietNotice((m) => console.log(m)), err: withQuietNotice((m) => console.error(m)), cwd: process.cwd(), env: process.env, platform: process.platform,
    gateFile: fileURLToPath(import.meta.url), ...io,
  };
  const args = [...argv];
  const selfCall = io[GATE_SELF] === true;
  io = { ...io, [GATE_SELF]: true };
  {
    const refused = callerRefusal({ args, env: o.env, platform: o.platform, exists: o.exists, selfCall });
    if (refused) { o.err(`rightkit-gate: ${refused}`); return 2; }
    const github = genuineGithubRun({ env: o.env, platform: o.platform, exists: o.exists });
    const dropped = Object.keys(o.env ?? {}).filter((k) => ignoredCallerVariable(k, o.platform, github));
    if (dropped.length) { o.env = Object.fromEntries(Object.entries(o.env).filter(([k]) => !ignoredCallerVariable(k, o.platform, github))); if (!selfCall) o.err(`rightkit-gate: note: ignored from the environment: ${dropped.join(", ")} (the gate's roots and guards are fixed on this host)`); }
  }
  if (args.includes("--ci-proof-out")) {
    try {
      const problem = stageArgsProblem(args);
      if (problem) throw new Error(problem);
      const value = (flag) => { const i = args.indexOf(flag); return i < 0 ? null : args[i + 1]; };
      if (args.some((arg, i) => i % 2 === 0 && !["--to", "--unit", "--commit", "--receipt-out", "--ci-proof-out"].includes(arg)) || value("--to") !== "compile" || value("--unit") !== "cargo:rightkit-decimal") throw new Error("--ci-proof-out requires the single cargo:rightkit-decimal snapshot compile route");
      if (o.doorSnapshot || !snapshotRouteSelected(o) || !["darwin", "win32"].includes(o.platform)) throw new Error("--ci-proof-out requires the managed Mac or Windows snapshot broker route");
      const paths = o.platform === "win32" ? path.win32 : path.posix;
      const scratch = o.platform === "win32" ? "D:\\scratch" : "/Volumes/D/scratch";
      const file = value("--ci-proof-out");
      if (!file || !paths.isAbsolute(file)) throw new Error("--ci-proof-out needs an absolute path inside D scratch");
      const scratchReal = fs.realpathSync.native(scratch);
      const parentReal = fs.realpathSync.native(paths.dirname(file));
      const relative = paths.relative(scratchReal, parentReal);
      if (relative === ".." || relative.startsWith(`..${paths.sep}`) || paths.isAbsolute(relative)) throw new Error("--ci-proof-out parent is outside D scratch");
      try { fs.lstatSync(file); throw new Error("--ci-proof-out already exists"); }
      catch (error) { if (error.code !== "ENOENT") throw error; }
    } catch (error) { o.err(`rightkit-gate: ${error.message}`); return 2; }
  }
  if (args.includes("--cargo-jobs")) { o.err("rightkit-gate: --cargo-jobs is retired: the broker decides how many cargo processes run and no result key carries a width; run again without it"); return 2; }
  const stampsLines = (args.includes("--to") || args.includes("--full-a") || args.includes("--all"))
    && !args.some((a) => ["--route", "--list", "--print-baseline", "--json", "--plan", "--version", "-v", "--help", "-h"].includes(a));
  if (stampsLines) {
    const stamped = (write) => (m) => { if (/^rightkit-gate: verdict deterministic/.test(String(m))) return write(m); const at = new Date().toISOString(); return write(String(m).split("\n").map((l) => `${at} ${l}`).join("\n")); };
    o.out = stamped(o.out); o.err = stamped(o.err);
    stampChildLines = true;
  }
  if (args.includes("--no-cache") || (io.env ?? process.env).RK_GATE_CACHE === "0") {
    (io.err ?? console.error)("rightkit-gate: --no-cache and RK_GATE_CACHE=0 are retired: results are reused only under a key naming every input they read, so a changed input always reruns (GC-T14)");
    return 2;
  }
  const option = (name) => { const i = args.indexOf(name); return i < 0 ? undefined : args[i + 1]; };
  if (!selfCall && l16Gated(args)) {
    const problem = l16Refusal({ o, args, cwd: option("--repo") ? path.resolve(o.cwd, option("--repo")) : o.cwd });
    if (problem) { o.err(`rightkit-gate: BLOCKED: ${problem}; nothing ran`); return 2; }
  }
  if (args[0] === "candidate-receipt") return (await import("../candidate-receipt-command.mjs")).candidateReceiptCommand(o, args.slice(1));
  if (args[0] === "clippy") return (await import("../clippy-route.mjs")).clippyCommand(o, args.slice(1), { main, io, absoluteEnv: SNAPSHOT_ABSOLUTE_ENV, seamLockFor });
  if (args.includes("--version") || args.includes("-v")) {
    o.out(JSON.parse(fs.readFileSync(new URL("../package.json", import.meta.url), "utf8")).version);
    return 0;
  }
  if (args.includes("--help") || args.includes("-h")) { o.out(USAGE); return 0; }
  if (args.includes("--pre-push")) { o.err(`rightkit-gate: unknown option "--pre-push"\n${USAGE}`); return 2; }
  if (args[0] === "snapshot") {
    const sc = await import("../snapshot-check.mjs");
    const snapMod = await import("../snapshot.mjs");
    return snapMod.snapshotCommand(o, args.slice(1), {
      environmentDigest: ({ checkout, dir, commit }) => classAEnvironmentDigest({ root: dir, gatePackage: o.gatePackage, files: sc.commitFiles(checkout, commit, o.spawn).files, spawn: o.spawn }),
      lockFor: ({ checkout, commit, root: snapshotsAt }) => seamLockFor({ o, root: checkout, snapshotsAt, commit, snap: snapMod, tag: "rightkit-gate:" }),
    });
  }
  if (args[0] === "live-scans") return (await import("../snapshot-check.mjs")).liveScansCommand(o, args.slice(1), { discoverPnpmRoots, discoverNpmUnits });
  const sub = args[0] && !args[0].startsWith("-") ? args[0] : null;
  if (sub && sub !== "install-hook" && sub !== "check" && sub !== "stage" && sub !== "env-digest") { o.err(`rightkit-gate: unknown command ${JSON.stringify(sub)}\n${USAGE}`); return 2; }
  const commitCheck = sub === "check"
    && !["--snapshot", "--worktree", "--plan", "--list", "--print-baseline", "--only"].some((f) => args.includes(f)) && o.classA !== false && snapshotRouteSelected(o);
  if (commitCheck) {
    const sc = await import("../snapshot-check.mjs");
    const snap = await import("../snapshot.mjs");
    const at = option("--repo") ? path.resolve(o.cwd, option("--repo")) : o.cwd;
    const top0 = o.spawn("git", ["rev-parse", "--show-toplevel"], { cwd: at });
    if (failed(top0) || !text(top0).trim()) { o.err("rightkit-gate: not inside a git repository"); return 2; }
    let view = o.snapshotLock ?? null; let taken = null; let started = false;
    try {
      const checkout = fs.realpathSync.native(path.resolve(text(top0).trim()));
      const selected = sc.commitOf(checkout, option("--commit") ?? "HEAD", o.spawn);
      const buildSnapshotsAt = o.snapshotRoot ?? snap.snapshotRoot({ platform: o.platform, env: o.env });
      const snapshotsAt = view ? buildSnapshotsAt : snap.classASnapshotRoot(buildSnapshotsAt);
      if (!view) {
        taken = await takeRunLock({ o, checkout, snapshotsAt, commit: selected.commit, snap, tag: "rightkit-gate:", route: "check" });
        if (taken.exit !== undefined) return taken.exit;
        view = taken.view;
      }
      let synced;
      try { synced = (o.syncSnapshot ?? snap.syncSnapshot)({ checkout, rev: selected.commit, root: snapshotsAt, lock: { held: view } }); }
      catch (e) { o.err(`rightkit-gate: ${e.code === "error" ? sc.CHECK_ERROR : "BLOCKED"}: snapshot ${e.message}; nothing ran`); return e.code === "error" ? 2 : 1; }
      o.out(`rightkit-gate: snapshot ${synced.path} is commit ${synced.commit} tree ${synced.tree} (written=${synced.written} removed=${synced.removed} unchanged=${synced.unchanged})${synced.removedPaths?.length ? ` removed: ${synced.removedPaths.join(", ")}` : ""}${synced.coHeld ? " (co-held: verified without mutating)" : ""}`);
      if (synced.preservedDirs?.length) o.out(`rightkit-gate: preserved same-commit staged output dir(s): ${synced.preservedDirs.join(", ")}`);
      if (synced.identity) o.out(`rightkit-gate: source identity ${synced.identity.file}: ${synced.identity.written ? "written" : synced.identity.kept ? "kept" : `not written (${synced.identity.reason})`}`);
      const next = [...argv]; const ci = next.indexOf("--commit");
      if (ci >= 0) next.splice(ci, 2, "--commit", synced.commit); else next.push("--commit", synced.commit);
      next.push("--snapshot", synced.path);
      started = true;
      const preservedLedger = Array.isArray(synced.preservedEntries) && synced.preservedEntries.length ? synced.preservedEntries : o.snapshotLedger;
      return await main(next, { ...io, snapshotLock: view, ...(preservedLedger ? { snapshotLedger: preservedLedger } : {}) });
    } catch (e) { if (e instanceof sc.CheckError) { o.err(`rightkit-gate: ${sc.CHECK_ERROR}: ${e.message}`); return 2; } throw e; }
    finally { if (taken) releaseSeamLock({ o, release: taken.release, seamBody: started ? taken.body : null, tag: "rightkit-gate:" }); }
  }
  if ((sub === "check" || (!sub && args.includes("--all"))) && args.includes("--snapshot") && !o.snapshotLock) {
    const snap = await import("../snapshot.mjs");
    const checkoutHere = option("--repo") ? path.resolve(o.cwd, option("--repo")) : o.cwd;
    let key; let checkout;
    try { const repo = snap.repositoryOf(checkoutHere); key = repo.key; checkout = repo.checkout; }
    catch (e) { o.err(`rightkit-gate: RK_CHECK_ERROR: the repository whose snapshot lock this check takes cannot be identified: ${e.message}; nothing ran`); return 2; }
    const buildRootHere = o.snapshotRoot ?? snap.snapshotRoot({ platform: o.platform, env: o.env });
    // A Class A snapshot (rightkit#2089) is checked under its own lock; a build snapshot under the build lock.
    const snapshotRootHere = path.resolve(o.cwd, path.dirname(option("--snapshot") ?? "")) === path.resolve(o.cwd, snap.classASnapshotRoot(buildRootHere)) ? snap.classASnapshotRoot(buildRootHere) : buildRootHere;
    if (path.basename(option("--snapshot") ?? "") !== key || path.resolve(o.cwd, path.dirname(option("--snapshot"))) !== path.resolve(o.cwd, snapshotRootHere)) { o.err(`rightkit-gate: RK_CHECK_ERROR: --snapshot ${option("--snapshot")} is not the snapshot of repository ${key} (its directory name must be the repository key, inside the snapshot root ${snapshotRootHere}); nothing ran`); return 2; }
    let commit = null; try { commit = snap.resolveCommit(checkout, option("--commit") ?? "HEAD").commit; } catch { commit = null; }
    const taken = await takeRunLock({ o, checkout, snapshotsAt: snapshotRootHere, commit, snap, tag: "rightkit-gate:", route: "check" });
    if (taken.exit !== undefined) return taken.exit;
    try { return await main(argv, { ...io, snapshotLock: taken.view }); }
    finally { releaseSeamLock({ o, release: taken.release, seamBody: taken.body, tag: "rightkit-gate:" }); }
  }
  if (sub === "check") {
    let snapshotDir = null; let snapshotCommit = null; let snapshotCheckout = null; let sc = null;
    if (args.includes("--snapshot")) {
      sc = await import("../snapshot-check.mjs");
      try {
        const at = option("--repo") ? path.resolve(o.cwd, option("--repo")) : o.cwd;
        const top0 = o.spawn("git", ["rev-parse", "--show-toplevel"], { cwd: at });
        if (failed(top0) || !text(top0).trim()) throw new sc.CheckError(`${at} is not a git checkout`);
        snapshotCheckout = fs.realpathSync.native(path.resolve(text(top0).trim()));
        snapshotDir = sc.snapshotOption(args, { checkout: snapshotCheckout });
        snapshotCommit = sc.commitOf(snapshotCheckout, option("--commit"), o.spawn);
        if (o.snapshotProvedBefore === snapshotDir) o.out(`rightkit-gate: snapshot ${snapshotDir} is commit ${snapshotCommit.commit} tree ${snapshotCommit.tree} (proved by the door before the check)`);
        else {
          sc.verifySnapshotDir({ checkout: snapshotCheckout, dir: snapshotDir, ...snapshotCommit, when: "before the check", ...(Array.isArray(o.snapshotLedger) && o.snapshotLedger.length ? { ledger: o.snapshotLedger } : o.snapshotLock?.coHeld ? { admitNew: true } : {}) });
          o.out(`rightkit-gate: snapshot ${snapshotDir} is commit ${snapshotCommit.commit} tree ${snapshotCommit.tree} (verified before the check)`);
        }
      } catch (e) { o.err(`rightkit-gate: ${sc.CHECK_ERROR}: ${e.message}`); return 2; }
    }
    if (args.filter((arg) => arg === "--rule-tier").length > 1 || (args.includes("--rule-tier") && option("--rule-tier") === undefined)) {
      o.err("rightkit-gate: check requires exactly one value for --rule-tier"); return 2;
    }
    const requestedTier = option("--rule-tier") ?? "compile";
    if (!["compile", "release"].includes(requestedTier)) { o.err(`rightkit-gate: check --rule-tier must be compile or release, not ${JSON.stringify(requestedTier)}`); return 2; }
    const fullAdmission = args.includes("--full-a") && !args.includes("--list") && !args.includes("--print-baseline") && !args.includes("--only");
    const stripSnapshot = (list) => { const i = list.indexOf("--snapshot"); return i < 0 ? list : [...list.slice(0, i), ...list.slice(i + 2)]; };
    const scopeForward = args.flatMap((a, i) => a === "--scope" ? [a, args[i + 1]] : []);
    const withoutScope = args.slice(1).filter((a, i, list) => a !== "--scope" && list[i - 1] !== "--scope");
    const appArgs = stripSnapshot(withoutScope.filter((a) => a !== "--full-a"));
    if (fullAdmission && !appArgs.includes("--rule-tier")) appArgs.push("--rule-tier", requestedTier);
    // The release tier holds the app this run builds to the package's source switch inventory (app-check G31), so it names
    // that app: the --scope directories a package run passes, or the repository root.
    if (appArgs.includes("--rule-tier") && appArgs[appArgs.indexOf("--rule-tier") + 1] === "release" && !appArgs.includes("--release-app")) {
      for (const dir of scopeForward.length ? scopeForward.filter((_, i) => i % 2 === 1) : ["."]) appArgs.push("--release-app", dir);
    }
    let history;
    if (fullAdmission && snapshotDir && !o.runScans && o.classA !== false) {
      try {
        const commonDir = o.spawn === defaultSpawn ? sealedRepoInfo(snapshotCheckout).commonDir : (() => { const common = o.spawn("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"], { cwd: snapshotCheckout }); if (failed(common) || !text(common).trim()) throw new Error("cannot identify Class A cache location"); return text(common).trim(); })();
        const storeDir = path.join(commonDir, "rightkit-gate-cache-v4");
        history = openClassAHistory({ historyRoot: path.join(gateRunsRoot({ env: o.env, platform: o.platform }), "rightkit-class-a-history"), storeDir, onRestart: cacheRestartNote(o) });
      } catch (error) { o.err(`rightkit-gate: BLOCKED: ${error.message}`); return 1; }
    }
    const ruleCache = snapshotDir && snapshotCommit && !args.includes("--worktree") && !o.appCheck ? ruleVerdictCache({ checkout: snapshotCheckout, spawn: o.spawn }) : null;
    const appKey = ruleCache ? ruleCache.key({ rule: "app-check", tree: snapshotCommit.tree, args: appArgs, gate: appRuleGateIdentity(o.gatePackage) }) : null;
    const appStored = appKey ? ruleCache.passed(appKey, { needRules: true }) : null; const appCached = Boolean(appStored);
    let appRules = null;
    const appOut = (m) => { const hit = /^(?:\S+Z )?check: [0-9a-f]{12} passed (\d+) rules \(/m.exec(String(m)); if (hit) appRules = Number(hit[1]); return o.out(m); };
    let appCheck = appCached
      ? (o.out(`check: ${snapshotCommit.commit.slice(0, 12)} passed ${appStored.rules} rules (${option("--rule-tier") ?? "compile"} tier) in 0s (cached pass, tree ${snapshotCommit.tree.slice(0, 12)})`), 0)
      : await (o.appCheck ?? (await import("../app-check.mjs")).main)(appArgs, { out: appOut, err: o.err, label: "check", cwd: o.cwd, ...(snapshotDir && !args.includes("--worktree") ? { snapshot: snapshotDir } : {}) });
    if (!appCached && appCheck === 0 && fullAdmission && snapshotDir && snapshotCommit && !o.appCheck) {
      try {
        const listed = o.spawn("git", ["ls-tree", "-r", "--name-only", "-z", snapshotCommit.commit], { cwd: snapshotCheckout });
        if (failed(listed)) throw new Error(`cannot list commit ${snapshotCommit.commit}`);
        const lines = await cargoProfileRuleLines({ tracked: text(listed).split("\0").filter(Boolean), snapshotDir, label: path.basename(snapshotCheckout) });
        if (lines.length) { for (const line of lines) o.err(`check: ${line}`); appCheck = 1; }
      } catch (error) { o.err(`rightkit-gate: BLOCKED: the Cargo profile rule (GC-A15) could not be judged: ${error.message}`); return 1; }
    }
    if (appKey && appCheck === 0) ruleCache.pass(appKey, appRules);
    if (appKey && appCheck === 0 && fullAdmission && snapshotDir && snapshotCommit && !args.includes("--worktree") && !appArgs.includes("--baseline")) {
      const tierNow = appArgs.includes("--rule-tier") ? appArgs[appArgs.indexOf("--rule-tier") + 1] : "compile";
      ruleCache.pass(ruleCache.key({ rule: "app-check-entry", tree: snapshotCommit.tree, args: ["--commit", snapshotCommit.commit, "--rule-tier", tierNow], gate: appRuleGateIdentity(o.gatePackage) }));
    }
    if (args.includes("--list") || args.includes("--print-baseline") || args.includes("--only") || o.classA === false) {
      if (args.includes("--list") || args.includes("--print-baseline")) return appCheck;
      o.err("rightkit-gate: PARTIAL: app rules only (--only); no class A scan ran, so this is not a class A result");
      return appCheck === 0 ? PARTIAL_EXIT : appCheck;
    }
    if (appCheck !== 0) {
      o.err("rightkit-gate: BLOCKED: app rules failed; no further scans ran");
      return appCheck;
    }
    const repoArg = option("--repo");
    const checkCwd = repoArg ? path.resolve(o.cwd, repoArg) : o.cwd;
    const ruleTier = requestedTier;
    const classA = await main(["--class-a", "--rule-tier", ruleTier, ...(args.includes("--full-a") ? ["--full-a"] : []), ...(args.includes("--worktree") ? ["--worktree"] : ["--commit", snapshotCommit?.commit ?? option("--commit") ?? "HEAD"]), ...(snapshotDir ? ["--snapshot", snapshotDir] : []), ...scopeForward], { ...io, cwd: checkCwd, [CLASS_A_HISTORY]: history });
    let selfRules = 0;
    const root = snapshotCheckout ?? (() => { const top = o.spawn("git", ["rev-parse", "--show-toplevel"], { cwd: checkCwd }); return failed(top) ? null : path.resolve(text(top).trim()); })();
    const self = o.selfPath ?? fileURLToPath(import.meta.url);
    const canon = (p) => { let c; try { c = fs.realpathSync.native(p); } catch { c = path.resolve(p); } return process.platform === "win32" ? c.toLowerCase() : c; };
    const selfRoot = snapshotDir ?? root;
    const rightkitRepository = root && (() => {
      try { return isRightKitIdentity(o.readFile(path.join(selfRoot, ...RIGHTKIT_IDENTITY_FILE.split("/")))); }
      catch { return false; }
    })();
    if (rightkitRepository && (!o.exists(path.join(selfRoot, "scripts", "preflight.mjs")) || !o.exists(path.join(selfRoot, "scripts", "ci", "exports-import-effects.mjs")))) {
      o.err("rightkit-gate: BLOCKED: RightKit's preflight or exports check is missing");
      selfRules = 1;
    }
    if (root && selfRules === 0 && snapshotDir && rightkitRepository && appCheck === 0 && classA === 0) {
      const launch = o.spawnInherit ?? inheritLaunch;
      const effects = path.join(snapshotDir, "scripts", "ci", "exports-import-effects.mjs");
      const probes = o.exists(effects) && scopeForward.length === 0 && fullAdmission;
      let selfKey = null;
      if (ruleCache) { try { selfKey = ruleCache.key({ rule: "rightkit-self-rules", tree: snapshotCommit.tree, scope: scopeForward, installed: installedDependencyDigest({ root: snapshotDir, files: sc.commitFiles(snapshotCheckout, snapshotCommit.commit, o.spawn).files, includeCaches: false }), effects: probes }); } catch { selfKey = null; } }
      const selfCached = Boolean(selfKey && ruleCache.passed(selfKey));
      if (selfCached) o.out(`preflight: ${snapshotCommit.commit.slice(0, 12)} cached pass (tree ${snapshotCommit.tree.slice(0, 12)}, same installed dependencies)`);
      const r = selfCached ? { status: 0 } : launch(process.execPath, [path.join(snapshotDir, "scripts", "preflight.mjs"), "--repo", root, "--commit", snapshotCommit.commit], { cwd: root, env: { ...o.env, RK_PREFLIGHT_COMPILE_TIER_PASSED: snapshotCommit.commit, RK_RELEASE_PACKAGE_ROOT: (() => { try { return fs.realpathSync(path.resolve(path.dirname(process.argv[1] ?? ""), "..")); } catch { return path.resolve(path.dirname(process.argv[1] ?? ""), ".."); } })() } });
      selfRules = r.status === 0 ? 0 : 1;
      if (!selfCached && selfRules === 0 && o.exists(effects) && scopeForward.length === 0 && !fullAdmission) {
        o.out("exports-import-effects: not run by this content check (it installs no dependencies into the snapshot); run the check with --full-a, or any --to stage, to probe the exports");
      }
      if (!selfCached && selfRules === 0 && probes) {
        const common = o.spawn("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"], { cwd: root });
        const report = path.join(failed(common) ? path.join(root, ".git") : text(common).trim(), "rightkit-gate", "import-effects", `snapshot-${snapshotCommit.commit}.json`);
        const e = launch(process.execPath, [effects, "--root", snapshotDir, "--no-export", "--report", report], { cwd: snapshotDir, env: o.env });
        if (e.status !== 0) selfRules = 1;
      }
      if (selfKey && !selfCached && selfRules === 0) ruleCache.pass(selfKey);
    } else if (root && selfRules === 0 && !snapshotDir && (rightkitRepository || canon(self).startsWith(canon(root) + path.sep)) && o.exists(path.join(root, "scripts", "preflight.mjs")) && appCheck === 0 && classA === 0) {
      const launch = o.spawnInherit ?? inheritLaunch;
      const selector = args.includes("--worktree") ? ["--worktree"] : ["--commit", option("--commit") ?? "HEAD"];
      const r = launch(process.execPath, [path.join(root, "scripts", "preflight.mjs"), "--repo", root, ...selector], { cwd: root, env: { ...o.env, RK_RELEASE_PACKAGE_ROOT: (() => { try { return fs.realpathSync(path.resolve(path.dirname(process.argv[1] ?? ""), "..")); } catch { return path.resolve(path.dirname(process.argv[1] ?? ""), ".."); } })() } });
      selfRules = r.status === 0 ? 0 : 1;
      const effects = path.join(root, "scripts", "ci", "exports-import-effects.mjs");
      if (selfRules === 0 && o.exists(effects)) {
        const requested = args.includes("--worktree") ? null : option("--commit") ?? "HEAD";
        const at = (rev) => { const v = o.spawn("git", ["rev-parse", "--verify", "--quiet", `${rev}^{commit}`], { cwd: root }); return failed(v) ? null : text(v).trim(); };
        const dirty = () => { const st = o.spawn("git", ["status", "--porcelain", "--untracked-files=all"], { cwd: root }); return failed(st) || text(st).trim() !== ""; };
        if (requested !== null && at(requested) !== at("HEAD")) {
          o.err(`rightkit-gate: BLOCKED: the exports import check probes the checkout's HEAD (${String(at("HEAD")).slice(0, 12)}), not the requested ${requested}; check out that commit to check it`);
          selfRules = 1;
        } else {
          const worktreeProbe = requested === null && dirty();
          const common = o.spawn("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"], { cwd: root });
          const report = path.join(failed(common) ? path.join(root, ".git") : text(common).trim(), "rightkit-gate", "import-effects", "report.json");
          const e = launch(process.execPath, [effects, "--report", report, ...(worktreeProbe ? ["--worktree"] : [])], { cwd: root, env: o.env });
          if (e.status !== 0) selfRules = 1;
        }
      }
    }
    if (snapshotDir) {
      try { sc.verifySnapshotDir({ checkout: snapshotCheckout, dir: snapshotDir, ...snapshotCommit, when: "after the check" }); }
      catch (e) { o.err(`rightkit-gate: ${sc.CHECK_ERROR}: ${e.message}; the result covers no known bytes`); return 2; }
      o.out(`rightkit-gate: snapshot ${snapshotDir} is still tree ${snapshotCommit.tree} after the check`);
    }
    return Math.max(appCheck, classA, selfRules);
  }
  const classAOnly = args.includes("--class-a");
  const fullA = classAOnly && args.includes("--full-a");
  const snapshotA = classAOnly ? (option("--snapshot") ?? null) : null;
  const snapshotB = !classAOnly && args.includes("--all") ? (option("--snapshot") ?? null) : null;
  if (snapshotB && !option("--commit")) { o.err(`${tag} --all --snapshot <dir> needs --commit <sha>`); return 2; }
  let hostedCommitA = null;
  if (fullA && !args.includes("--worktree") && !snapshotA) {
    const at = (...a) => o.spawn("git", a, { cwd: o.cwd });
    const want = at("rev-parse", "--verify", `${option("--commit") ?? "HEAD"}^{commit}`), head = at("rev-parse", "--verify", "HEAD^{commit}");
    const dirty = at("status", "--porcelain", "--untracked-files=all");
    if (failed(want) || failed(head) || text(want).trim() !== text(head).trim()) { o.err("rightkit-gate: --full-a checks a commit only when it is HEAD of this checkout: the repository's checks run on the live tree"); return 2; }
    if (failed(dirty) || text(dirty).trim()) { o.err("rightkit-gate: --full-a on a commit needs a clean checkout (the live tree must be exactly that commit); commit or remove the changes"); return 2; }
    if (!snapshotRouteSelected(o)) {
      const tree = at("rev-parse", "--verify", `${text(want).trim()}^{tree}`);
      if (failed(tree) || !text(tree).trim()) { o.err("rightkit-gate: RK_CHECK_ERROR: cannot identify hosted CI commit tree"); return 2; }
      hostedCommitA = { commit: text(want).trim(), tree: text(tree).trim() };
      const i = args.indexOf("--commit"); if (i >= 0) args.splice(i, 2, "--commit", hostedCommitA.commit); else args.push("--commit", hostedCommitA.commit);
    } else {
      const i = args.indexOf("--commit"); if (i >= 0) args.splice(i, 2);
      args.push("--worktree");
    }
  }
  const classACommit = classAOnly && !args.includes("--worktree") ? (option("--commit") ?? "HEAD") : null;
  const scopeDirs = args.flatMap((a, i) => a === "--scope" ? [args[i + 1]] : []);
  if (scopeDirs.length) {
    const bad = scopeDirs.find((d) => typeof d !== "string" || !d || d.startsWith("--") || path.isAbsolute(d) || /^[A-Za-z]:/.test(d) || /(^|[\\/])\.\.([\\/]|$)/.test(d));
    const scopeForm = fullA ? Boolean(snapshotA || hostedCommitA) : (classAOnly && !args.includes("--worktree")) || Boolean(snapshotB && (o[PRIVATE_SCOPED_COMPILE] || o[UNIT_LIST_UNION]) && o.classAEarlier && o.snapshotLock) || Boolean(snapshotB && o.classAEarlier && o.snapshotLock && Array.isArray(o.seamScope) && o.seamScope.length);
    if (!scopeForm || bad !== undefined || scopeDirs.some((d) => d === undefined)) { o.err("rightkit-gate: --scope needs full Class A of a snapshot or committed hosted CI checkout & repository-relative directories"); return 2; }
  }
  if (args.includes("--base") && (!option("--base") || option("--base").startsWith("--"))) { o.err("rightkit-gate: --base needs a ref"); return 2; }

  const top = o.spawn("git", ["rev-parse", "--show-toplevel"], { cwd: o.cwd });
  if (failed(top) || !text(top).trim()) { o.err("rightkit-gate: not inside a git repository"); return 2; }
  const root = path.resolve(text(top).trim());
  const headMemo = new Map();
  const git = (...a) => {
    const key = a[0] === "rev-parse" && (a[1] === "HEAD" || a[1] === "--abbrev-ref") ? a.join("\0") : null;
    if (key && headMemo.has(key)) return headMemo.get(key);
    const r = o.spawn("git", a, { cwd: root });
    if (key && !failed(r)) headMemo.set(key, r);
    return r;
  };
  if (hostedCommitA) {
    try { await verifyCommittedCheckout({ git, root, ...hostedCommitA, when: "before class A discovery" }); }
    catch (error) { o.err(`rightkit-gate: RK_CHECK_ERROR: ${error.message}; nothing scanned`); return 2; }
  }
  if (sub === "install-hook") return await installHook(o, root);
  if (sub === "env-digest") {
    if (args.includes("--snapshot")) {
      const sc = await import("../snapshot-check.mjs");
      try {
        const dir = option("--snapshot"); const rev = option("--commit");
        if (!dir || !path.isAbsolute(dir) || !rev || rev.startsWith("--")) throw new sc.CheckError("env-digest --snapshot needs an absolute directory and --commit <sha>");
        const checkout = fs.realpathSync.native(root);
        const { commit, tree } = sc.commitOf(checkout, rev, o.spawn);
        const real = fs.realpathSync.native(dir);
        sc.verifySnapshotDir({ checkout, dir: real, commit, tree, when: "for env-digest" });
        o.out(`env=${classAEnvironmentDigest({ root: real, gatePackage: o.gatePackage, files: sc.commitFiles(checkout, commit, o.spawn).files, spawn: o.spawn })}`);
        return 0;
      } catch (e) { o.err(`rightkit-gate: ${e.code === sc.CHECK_ERROR ? `${sc.CHECK_ERROR}: ` : "env-digest: "}${e.message}`); return 2; }
    }
    const listed = git("ls-files", "-z", "--cached", "--others", "--exclude-standard");
    if (failed(listed)) { o.err(`rightkit-gate: env-digest cannot list the working tree: ${why(listed)}`); return 2; }
    try { const files = text(listed).split("\0").filter(Boolean).map(posix); o.out(`env=${classAEnvironmentDigest({ root, gatePackage: o.gatePackage, files, spawn: o.spawn })}`); }
    catch (error) { o.err(`rightkit-gate: env-digest: ${error.message}`); return 2; }
    return 0;
  }
  if (args.includes("--plan") && option("--to") !== undefined) { o.err("rightkit-gate: --plan plans the class A scans and runs nothing; it takes no --to stage (Astra, second pass)"); return 2; }
  const separator = args.indexOf("--");
  const unitFlag = args.includes("--unit") && (separator < 0 || args.indexOf("--unit") < separator);
  const gateFlag = (name) => args.includes(name) && (separator < 0 || args.indexOf(name) < separator);
  const unitsFileFlag = gateFlag("--units-file"); const allUnitsFlag = gateFlag("--all-units-exception"); const changedFlag = gateFlag("--changed");
  let unitList = null;
  if (unitsFileFlag || allUnitsFlag || changedFlag) {
    const flag = unitsFileFlag ? "--units-file" : changedFlag ? "--changed" : "--all-units-exception";
    if (option("--to") === undefined) { o.err(`rightkit-gate: ${flag} applies to a --to stage\n${USAGE}`); return 2; }
    if ([unitFlag, unitsFileFlag, allUnitsFlag, changedFlag].filter(Boolean).length > 1) { o.err("rightkit-gate: name the unit once: --unit, --changed, --units-file or --all-units-exception, not several"); return 2; }
    if (!changedFlag && (!option(flag) || option(flag).startsWith("--"))) { o.err(`rightkit-gate: ${flag} needs a value\n${USAGE}`); return 2; }
    if (unitsFileFlag) {
      try { unitList = readUnitList((f) => o.readFile(path.resolve(o.cwd, f)), option("--units-file")); }
      catch (e) { o.err(`rightkit-gate: ${e.message}`); return 2; }
    }
  }
  if (option("--to") !== undefined && gateFlag("--base") && !changedFlag) { o.err("rightkit-gate: --base on a --to stage selects the diff base of --changed; pass --changed or drop --base"); return 2; }
  const noBrokerAt = args.indexOf("--no-broker");
  if (noBrokerAt >= 0 && (separator < 0 || noBrokerAt < separator)) {
    const brokerId = args[noBrokerAt + 1];
    if (option("--to") === undefined) { o.err(`rightkit-gate: ${BROKER_EXCEPTION_ERRORS.usage}: --no-broker <exception-id> applies to a --to stage\n${USAGE}`); return 2; }
    args.splice(noBrokerAt, typeof brokerId === "string" && !brokerId.startsWith("--") ? 2 : 1);
    let granted;
    try {
      let record = null; let inRightKit = true;
      if (typeof brokerId === "string" && !brokerId.startsWith("--")) {
        const pinned = (await import("../snapshot.mjs")).resolveCommit(root, option("--commit") ?? "HEAD");
        const shown = git("show", `${PROTECTED_RECORD_REF}:${BROKER_EXCEPTIONS_FILE}`);
        record = failed(shown) ? null : text(shown);
        inRightKit = rightkitIdentityAt(git, pinned.commit);
      }
      const selected = unitFlag ? unitsOfSelector(option("--unit")) : unitList ? unitList.flatMap((u) => unitsOfSelector(u)) : unitsOfSelector(undefined);
      granted = authorizeNoBroker({ id: brokerId, record, platform: o.platform, units: selected, now: o.now ? o.now() : Date.now(), inRightKit });
    } catch (e) {
      if (!e.code?.startsWith("RK_BROKER_EXCEPTION_")) { o.err(`rightkit-gate: cannot resolve ${option("--commit") ?? "HEAD"} to a commit: ${e.message}`); return 2; }
      o.err(`rightkit-gate: BLOCKED: ${e.message}; nothing ran`); return e.code === BROKER_EXCEPTION_ERRORS.usage ? 2 : 1;
    }
    const brokerResolver = o.resolveExecutor ?? gateResolveExecutor;
    o.resolveExecutor = (a) => brokerResolver({ ...a, forceDirect: true });
    o.brokerException = granted;
    io = { ...io, resolveExecutor: o.resolveExecutor, brokerException: granted };
    o.out(`rightkit-gate: BROKER EXCEPTION ${describeBrokerException(granted)}`);
  }
  if (!sub && !unitFlag && args.some((a) => a === "--to" || a.startsWith("--to="))) {
    const problem = stageArgsProblem(args);
    if (problem) { o.err(`rightkit-gate: ${problem}\n${USAGE}`); return 2; }
  }
  const requestedTo = option("--to");
  const unitPublishStage = unitFlag && (requestedTo === "qualify" || requestedTo === "release");
  if (REMOVED_GATE_STAGES.has(requestedTo) && !unitPublishStage) {
    o.err(removedStageRefusalMessage(requestedTo));
    return 2;
  }
  const gateArgs = separator < 0 ? args : args.slice(0, separator);
  if (gateArgs.includes("--route")) {
    const routeTo = option("--to");
    const clash = ["--unit", "--units-file", "--all-units-exception", "--changed", "--receipt-in", "--receipt-out"].filter((f) => gateArgs.includes(f));
    if (routeTo === undefined) { o.err(`rightkit-gate: --route needs --to ${ROUTE_PROBE_STAGES.join("|")}\n${USAGE}`); return 2; }
    if (clash.length) { o.err(`rightkit-gate: --route runs nothing and takes no ${clash.join(" or ")}`); return 2; }
    o.routeProbe = true;
  }
  if (option("--to") !== undefined && unitFlag) {
    const selector = option("--unit");
    const validArgs = args.length % 2 === 0 && args.every((a, i) => i % 2 ? !a.startsWith("--") : ["--to", "--unit", "--receipt-out", "--commit", "--ci-proof-out"].includes(a)) && ["--to", "--unit", "--receipt-out", "--commit", "--ci-proof-out"].every((flag) => args.filter((a) => a === flag).length <= 1);
    if (!validArgs || !selector) {
      o.err("rightkit-gate: unit stages take only --to, --unit and optional --receipt-out, --commit and --ci-proof-out"); return 2;
    }
    if (!o.doorSnapshot && snapshotRouteSelected(o)) return await runUnitSnapshot(o, args, root, git, io, option);
    if (option("--commit") !== undefined) { o.err("rightkit-gate: BLOCKED: --commit selects a commit for the snapshot route; hosted CI builds the runner's checkout, which is the commit"); return 2; }
    const head = git("rev-parse", "HEAD"), treeResult = git("rev-parse", "HEAD^{tree}"), common = git("rev-parse", "--git-common-dir"), dirty = git("status", "--porcelain", "--untracked-files=all");
    const commit = text(head).trim(), tree = text(treeResult).trim();
    if (failed(head) || failed(treeResult) || failed(common) || !text(common).trim() || !/^[0-9a-f]{40}$/.test(commit) || !/^[0-9a-f]{40}$/.test(tree) || failed(dirty) || text(dirty).trim()) { o.err("rightkit-gate: BLOCKED: unit stages need clean committed HEAD and tree"); return 1; }
    const match = /^(?:npm:@rightkit\/([a-z0-9-]+)|cargo:(rightkit-[a-z0-9-]+))$/.exec(selector);
    const manifest = match && (match[1] ? `packages/${match[1]}/package.json` : `crates/${match[2]}/Cargo.toml`);
    if (!manifest || failed(git("ls-files", "--error-unmatch", "--", ".rightkit-local-build.json", manifest))) { o.err("rightkit-gate: BLOCKED: unit and local grant must be tracked canonical files"); return 1; }
    const which = (cmd) => { const r = o.spawn(o.platform === "win32" ? "where" : "which", [cmd]); return failed(r) ? [] : text(r).split(/\r?\n/).map((l) => l.trim()).filter(Boolean); };
    const executor = (o.resolveExecutor ?? gateResolveExecutor)({ env: o.env, platform: o.platform, exists: o.exists, which, readFile: o.readFile }); applyExecutorEnv(o, executor);
    if (executor.kind === "refuse") { o.err(`rightkit-gate: BLOCKED: ${executor.problem}`); return 1; }
    const reportOut = option("--receipt-out");
    const { runUnitGate } = await import("../unit-gate.mjs");
    return await runUnitGate({ selector, to: option("--to"), root, commonDir: path.resolve(root, text(common).trim()), commit, tree, executor, env: o.env, platform: o.platform,
      check: async (tier) => {
        await verifyCommittedCheckout({ git, root, commit, tree, when: "before unit:check" });
        const result = await main(["check", "--commit", commit, "--full-a", "--rule-tier", tier, "--scope", path.posix.dirname(manifest)], { ...io, cwd: root });
        await verifyCommittedCheckout({ git, root, commit, tree, when: "after unit:check" });
        return result;
      }, out: o.out, err: o.err,
      ...(reportOut ? { writeReport: (report) => o.writeFile(path.resolve(o.cwd, reportOut), `${JSON.stringify(report, null, 2)}\n`) } : {}),
    });
  }
  if (unitFlag) { o.err("rightkit-gate: --unit requires --to"); return 2; }
  if (option("--to") !== undefined) {
    const door = await rightkitDoorRule(o, args, root, git, io, { unitsFileFlag, allUnitsFlag, unitList, changedFlag });
    if (door.exit !== undefined) return door.exit;
    return await runStages(o, args, root, git, io);
  }
  if (sub === "stage") return stageForPublisher(o, args, root, git);

  const planOnly = args.includes("--plan");
  let base = option("--base") ?? "origin/main";
  const tag = "rightkit-gate:";

  let deletionsOnly = false;
  if (!planOnly && !classAOnly) {
    const head = text(git("rev-parse", "HEAD")).trim();
    const parsed = parsePushLines(o.readStdin());
    if (parsed.malformed.length) {
      o.err(`${tag} BLOCKED: pre-push stdin line ${parsed.malformed[0].number} is not "<local ref> <local sha> <remote ref> <remote sha>" (four fields separated by single spaces), so the pushed refs cannot all be read and the pushed commit cannot be compared with HEAD; push a plain ref (git push <remote> HEAD:<branch>)`);
      return 1;
    }
    deletionsOnly = parsed.lines.length > 0 && parsed.lines.every((l) => ZERO.test(l.localSha));
    if (deletionsOnly) { o.out(`${tag} only deletions are pushed; nothing to check, nothing planned`); return 0; }
    for (const { localSha, remoteRef, remoteSha } of parsed.lines) {
      if (ZERO.test(localSha)) continue;
      if (localSha !== head) {
        o.err(`${tag} BLOCKED: pushing ${localSha.slice(0, 10)} to ${remoteRef}, but HEAD is ${head.slice(0, 10)}; broker scans read the checkout, so check the pushed commit out first (git checkout --detach ${localSha.slice(0, 10)}), push HEAD:<branch>, then return`);
        return 1;
      }
      if (!ZERO.test(remoteSha) && !failed(git("cat-file", "-e", `${remoteSha}^{commit}`))) base = remoteSha;
    }
  }

  const which = (cmd) => { const r = o.spawn(o.platform === "win32" ? "where" : "which", [cmd]); return failed(r) ? [] : text(r).split(/\r?\n/).map((l) => l.trim()).filter(Boolean); };
  const executor = (o.resolveExecutor ?? gateResolveExecutor)({ env: o.env, platform: o.platform, exists: o.exists, which, readFile: o.readFile }); applyExecutorEnv(o, executor);
  const cargoCommand = executor.cargo ?? ["cargo"];
  const declaredClient = executor.kind === "broker" && executor.route === LINUX_BROKER_ROUTE && typeof executor.client === "string" ? executor.client : null;
  const planCargoCommand = declaredClient ? ["rustright", ...cargoCommand.slice(1)] : cargoCommand;
  const withDeclaredClient = (spawn) => (declaredClient
    ? (command, args, opts = {}) => (command === "rustright" ? spawn(declaredClient, args, { ...opts, env: { ...(opts.env ?? o.env), ...(executor.env ?? {}) } }) : spawn(command, args, opts))
    : spawn);
  if (snapshotB && executor.kind === "refuse") { o.err(`${tag} BLOCKED: ${executor.problem}; nothing ran`); return 1; }
  const allFilesMode = classAOnly || args.includes("--all");
  const snapshot = planOnly ? null : classAOnly ? classACommit : snapshotB ? option("--commit") : "HEAD";
  if (snapshot && !classAOnly && !o.classAEarlier) {
    const appArgv = ["--repo", root, "--commit", snapshot, "--rule-tier", option("--rule-tier") ?? "compile"];
    const appTree = o.appCheck ? null : git("rev-parse", `${snapshot}^{tree}`);
    const appCache = appTree && !failed(appTree) ? ruleVerdictCache({ checkout: root, spawn: o.spawn }) : null;
    const appRulesKey = appCache ? appCache.key({ rule: "app-check-entry", tree: text(appTree).trim(), args: appArgv.slice(2), gate: appRuleGateIdentity(o.gatePackage) }) : null;
    const appRules = appRulesKey && appCache.passed(appRulesKey)
      ? (o.out(`check: ${String(snapshot).slice(0, 12)} app rules (${option("--rule-tier") ?? "compile"} tier): cached pass (tree ${text(appTree).trim().slice(0, 12)})`), 0)
      : await (o.appCheck ?? (await import("../app-check.mjs")).main)(appArgv, { out: o.out, err: o.err, label: "check", cwd: o.cwd });
    if (appRulesKey && appRules === 0) appCache.pass(appRulesKey);
    if (appRules !== 0) { const id = git("rev-parse", String(snapshot)); o.err(`${tag} BLOCKED: the app rules are red for ${(failed(id) ? String(snapshot) : text(id).trim()).slice(0, 12)}; no scan was planned or run`); return appRules; }
  }

  const ac = o.abort ?? new AbortController();
  let snapshotGitConfig = null;
  let cargoShimDir = null;
  const cleanup = () => {
    if (cargoShimDir) fs.rmSync(cargoShimDir, { recursive: true, force: true });
    void snapshotGitConfig;
  };
  const signals = [];
  try {
    let repo = root;
    let snapshotBCommit = null;
    let snapshotGitView = null;
    let snapshotSpawn = withDeclaredClient((c, a, opts) => o.spawn(c, a, opts));
    let discoveryBroker = null;
    let scanSpawn = null;
    const guardCargoDiscovery = fullA && Boolean(snapshotA) && !o.runScans;
    const cargoMetadata = guardCargoDiscovery ? await import("../snapshot-metadata.mjs") : null;
    let authenticateCargoWorkspace = null;
    let classACargoPath = null;
    if (snapshot && snapshotB) {
      repo = snapshotB;
    } else if (snapshot && snapshotA) {
      repo = snapshotA;
      const origin = o.spawn("git", ["config", "--get", "remote.origin.url"], { cwd: root });
      const originUrl = failed(origin) ? "" : text(origin).trim();
      if (originUrl && !o.exists(path.join(repo, ".git"))) {
        o.mkdir(path.join(repo, ".git"), { recursive: true });
        snapshotGitConfig = path.join(repo, ".git", "config");
        o.writeFile(snapshotGitConfig, `[remote "origin"]\n\turl = ${originUrl}\n`);
      }
    } else if (snapshot) {
      if (classAOnly && snapshotRouteSelected(o)) { o.err(`${tag} BLOCKED: class A of a commit reads the gate's warm snapshot of it, never the checkout; run \`rightkit-gate check --commit <sha>\` (it selects the snapshot) or pass \`--snapshot <dir>\``); return 2; }
      const want = git("rev-parse", "--verify", `${snapshot}^{commit}`); const head = git("rev-parse", "--verify", "HEAD^{commit}");
      if (snapshot !== "HEAD" && (failed(want) || failed(head) || text(want).trim() !== text(head).trim())) {
        o.err(`${tag} BLOCKED: ${snapshot} is not HEAD of this checkout, and this run has no gate-owned snapshot of it: only the commit the checkout already is can be scanned in place (hosted CI's runner checkout); check another commit with \`check --commit <sha>\` on a host with the gate's warm snapshot`);
        return 2;
      }
    }
    const listed = snapshot ? git("ls-tree", "-r", "--name-only", "-z", snapshot) : git("ls-files", "-z", "--cached", ...(classAOnly ? ["--others", "--exclude-standard"] : []));
    if (failed(listed)) { o.err(`${tag} cannot list the files of ${snapshot ?? "the working tree"}: ${why(listed)}`); return 2; }
    const files = text(listed).split("\0").filter(Boolean).map(posix);
    const tracked = (name) => files.filter((f) => f === name || f.endsWith(`/${name}`));
    const readSnap = (f) => o.readFile(f);

    let rust; let npm; let npmRoots = []; let installRoots = []; let manifests = []; let closure = null; let closureTools = null;
    try {
      manifests = tracked("Cargo.toml");
      if (executor.kind === "refuse" && manifests.length) { o.err(`${tag} BLOCKED: ${executor.problem}`); return 1; }
      let fixtures = [];
      try { const f = JSON.parse(o.readFile(path.join(repo, GATE_CONFIG))).fixtures; if (Array.isArray(f)) fixtures = f.filter((d) => typeof d === "string"); } catch {  }
      if (o[UNIT_LIST_UNION]?.consumerDirs?.length) fixtures = fixtures.filter((d) => !o[UNIT_LIST_UNION].consumerDirs.some((c) => c === d.replace(/\/$/, "") || c.startsWith(`${d.replace(/\/$/, "")}/`)));
      const untracked = () => {
        if (snapshot) return [];
        const r = git("ls-files", "-z", "--others", "--exclude-standard", "--", ":(glob)**/Cargo.toml");
        return failed(r) ? [] : text(r).split("\0").filter(Boolean).map(posix);
      };
      if (executor.kind === "broker" && snapshot && (snapshotA || snapshotB) && manifests.length) {
        const snapshotCheck = await import("../snapshot-check.mjs");
        const snapshotCommitOf = () => snapshotCheck.commitOf(fs.realpathSync.native(root), String(snapshot), o.spawn);
        try {
          {
            const sc = snapshotCommitOf();
            discoveryBroker = seamBrokerOf({ o, root, executor, commit: { sha: sc.commit, tree: sc.tree }, snapshot: { path: repo, expectedTree: sc.tree }, which });
          }
        } catch (error) { o.err(`${tag} BLOCKED: ${error.code ?? "RK_SNAPSHOT_BROKER"}: ${error.message}; nothing compiled`); return 1; }
        const { directReadSpawn } = await import("../snapshot-metadata.mjs");
        const pathKey = o.platform === "win32" ? (Object.keys(o.env).find((k) => k.toUpperCase() === "PATH") ?? "Path") : "PATH";
        const direct = directCargoPath({ env: { ...o.env, PATH: o.env[pathKey] }, exists: o.exists, platform: o.platform, gateWrappers: true });
        classACargoPath = direct.cargo;
        const readOpts = { cargoCommand: planCargoCommand, snapshotRoot: repo, directPath: direct.path, pathKey, tmpRoot: gateTmpRoot({ env: o.env, platform: o.platform, exists: o.exists }), env: o.env, err: o.err };
        const readMemo = new Map();
        const served = !guardCargoDiscovery && o.spawn === defaultSpawn && direct.cargo ? await (async () => {
          const { snapshotCargoMetadata } = await import("../gate-serve.mjs");
          const { snapshotRoot: snapshotRootOf } = await import("../snapshot.mjs");
          let rootDir = null; try { rootDir = snapshotRootOf({ env: o.env }); } catch { rootDir = null; }
          if (!rootDir) return null;
          const servedEnv = { ...o.env, [pathKey]: direct.path };
          return ({ cwd, args }) => { const r = snapshotCargoMetadata({ cwd, args, cargo: direct.cargo, env: servedEnv, snapshotRootDir: rootDir, run: () => ({ status: null }) }); return r.served ? r : null; };
        })() : null;
        snapshotSpawn = directReadSpawn({ spawn: withDeclaredClient((c, a, opts) => o.spawn(c, a, opts)), ...readOpts, memo: readMemo, served });
        scanSpawn = directReadSpawn({ spawn: withDeclaredClient(defaultSpawnAsync), ...readOpts, memo: readMemo, isAsync: true, served });
      }
      npm = discoverNpmUnits({ root: repo, tracked, readFile: readSnap, exists: o.exists });
      npmRoots = discoverPnpmRoots({ root: repo, tracked, exists: o.exists });
      let metadata = null;
      if (scopeDirs.length || (guardCargoDiscovery && manifests.length)) {
        closureTools = await import("../app-closure.mjs");
        const committed = new Set(files);
        const readCommitted = (file) => {
          if (!committed.has(file)) throw new Error(`${file} is absent from the committed tree`);
          return readSnap(path.join(repo, file));
        };
        const sourceMetadata = closureTools.cargoMetadataFromManifests({ manifests: manifests.filter((m) => !fixtures.some((d) => m.startsWith(`${d.replace(/\/$/, "")}/`))), readFile: readCommitted });
        if (scopeDirs.length) {
          const inventory = discoverRustWorkspaces({ root: repo, tracked, fixtures, readFile: readSnap, metadata: sourceMetadata });
          closure = closureTools.closureOf({ scopeDirs, npmUnits: npm, rustUnits: inventory.units, readFile: readCommitted });
          const selectedWorkspaces = new Set(inventory.units.filter((u) => closure.rust.has(u.name)).map((u) => u.cargoDir));
          metadata = (dir) => {
            const source = sourceMetadata(dir);
            return !guardCargoDiscovery && selectedWorkspaces.has(source.cargoDir) ? workspaceMetadata({ root: repo, spawn: snapshotSpawn, cargoCommand: planCargoCommand, dir, realpath: fs.realpathSync }) : source;
          };
        } else {
          metadata = sourceMetadata;
        }
        if (guardCargoDiscovery) {
          const shape = (facts) => canonicalJson(facts.members.filter((m) => committed.has(m.manifest))
            .map(({ name, dir, manifest, publish }) => ({ name, dir, manifest, publish }))
            .sort((a, b) => a.manifest < b.manifest ? -1 : a.manifest > b.manifest ? 1 : 0));
          authenticateCargoWorkspace = (scan, result, stored) => {
            const dir = scan.cwd ?? ".";
            const observed = result && !result.truncated ? cargoMetadata.cargoWorkspaceFacts({ root: repo, stdout: result.stdout }) : stored;
            if (observed?.cargoDir !== dir || !Array.isArray(observed.members) || shape(observed) !== shape(sourceMetadata(dir))) {
              throw new Error("RK_CARGO_DISCOVERY: " + scan.id + " has no matching authentic Cargo workspace & member inventory");
            }
            return observed;
          };
        }
      }
      rust = discoverRustWorkspaces({ root: repo, spawn: snapshotSpawn, cargoCommand: planCargoCommand, tracked, untracked, fixtures, readFile: readSnap, ...(metadata ? { metadata } : {}) });
      if (closure) {
        closure = closureTools.closureOf({ scopeDirs, npmUnits: npm, rustUnits: rust.units, readFile: (file) => { if (!files.includes(file)) throw new Error(`${file} is absent from the committed tree`); return readSnap(path.join(repo, file)); } });
        installRoots = [...new Set(npm.filter((u) => closure.npm.has(u.name)).map((u) => u.root ?? "."))].sort();
      } else installRoots = npmRoots;
    } catch (e) { o.err(`${tag} BLOCKED: cannot discover the repository's units: ${e.message}`); return 1; }
    for (const k of rust.skipped) o.out(`${tag} note: ${k.manifest} is skipped, not scanned: ${k.why}`);
    {
      let rightkitHere = false;
      if (files.includes(RIGHTKIT_IDENTITY_FILE)) { try { rightkitHere = isRightKitIdentity(readSnap(path.join(repo, ...RIGHTKIT_IDENTITY_FILE.split("/")))); } catch { rightkitHere = false; } }
      if (!rightkitHere) {
        try { checkCargoWorkspaceList({ discovered: rust.workspaces.map((w) => w.cargoDir), record: files.includes(CARGO_WORKSPACE_LIST_FILE) ? readSnap(path.join(repo, CARGO_WORKSPACE_LIST_FILE)) : null }); }
        catch (e) {
          if (!e.code?.startsWith("RK_CARGO_WORKSPACE_LIST_")) throw e;
          if (args.includes("--plan")) o.out(`${tag} note: a run would be refused: ${e.message}`);
          else { o.err(`${tag} BLOCKED: ${e.message}; nothing ran`); return 1; }
        }
      }
    }

    let targetDirs = null; let cargoShim = null; let snapshotBroker = null;
    let outputResolution = {}; let directDeclared = []; let directDeclaredNotes = [];
    const directTiming = { bindStart: 0, bindEnd: 0, cargoStart: 0, cargoEnd: 0, afterStart: 0, afterEnd: 0, diagnostics: 0 };
    const bindCargoWrapper = async (wrapRoot, wrapBroker) => {
      targetDirs = {};
      const inScope = (ws) => scopeDirs.some((d) => { const s = d.replace(/\/+$/, ""); return ws.cargoDir === s || ws.cargoDir.startsWith(`${s}/`) || s.startsWith(`${ws.cargoDir}/`); });
      const wrapped = closure ? rust.workspaces.filter((ws) => inScope(ws) || ws.units.some((u) => closure.rust.has(u.name))) : rust.workspaces;
      for (const ws of wrapBroker ? [] : wrapped) {
        const manifest = path.join(root, ws.cargoDir, "Cargo.toml");
        if (!o.exists(manifest)) { o.err(`${tag} BLOCKED: the checkout has no ${posix(path.relative(root, manifest))}, so the output directory of workspace ${ws.cargoDir} cannot be resolved; nothing compiled`); return 1; }
        let resolved;
        try { resolved = resolveTargetDirectory({ spawn: (c, a, opts) => o.spawn(c, a, opts), cargoCommand, manifest, env: o.env, checkoutRoot: root, snapshotRoot: wrapRoot, workspace: ws.cargoDir }); }
        catch (error) { o.err(`${tag} BLOCKED: ${error.message}; nothing compiled`); return 1; }
        targetDirs[ws.cargoDir] = resolved.dir; outputResolution[ws.cargoDir] = resolved.inputs;
        o.out(`${tag} output directory for workspace ${ws.cargoDir}: ${targetDirs[ws.cargoDir]} (the checkout's)`);
      }
      const relativeEnv = SNAPSHOT_ABSOLUTE_ENV.filter((name) => typeof o.env[name] === "string" && o.env[name] !== "" && !path.isAbsolute(o.env[name]));
      if (relativeEnv.length) { o.err(`${tag} BLOCKED: ${relativeEnv.map((n) => `${n}=${o.env[n]}`).join(", ")} ${relativeEnv.length > 1 ? "are" : "is"} relative; a snapshot compile inherits CARGO_HOME, sccache and temp only as absolute paths, never resolved inside the snapshot; nothing compiled`); return 1; }
      if (o.platform !== "win32" && rust.workspaces.length) {
        const directCargoBin = () => directCargoBinOf(o);
        const realCargo = wrapBroker ? (directCargoBin() ?? undefined) : realCargoOf(which("cargo"));
        if (!realCargo && !wrapBroker) { o.err(`${tag} BLOCKED: no cargo on PATH to wrap for the snapshot compile; nothing compiled`); return 1; }
        try {
          const shimModule = await import("../cargo-target-shim.mjs");
          let broker = null;
          if (wrapBroker) {
            const checkoutRoot = fs.realpathSync.native(root);
            const checkoutDirs = Object.fromEntries(rust.workspaces.map((ws) => [ws.cargoDir, path.join(checkoutRoot, ...(ws.cargoDir === "." ? [] : ws.cargoDir.split("/")))]));
            broker = { checkoutDirs, section: wrapBroker };
          }
          const shimBase = fs.mkdtempSync(path.join(os.tmpdir(), "rk-gate-shim-"));
          cargoShimDir = shimBase;
          cargoShim = shimModule.installCargoShim({ base: shimBase, snapshotRoot: wrapRoot, targetDirs, broker, realCargo: realCargo ?? null, platform: o.platform });
          cargoShim.scanEnv = shimModule.shimScanEnv(o.env, cargoShim);
        } catch (error) { o.err(`${tag} BLOCKED: the runtime cargo wrapper cannot be installed (${error.message}); nothing compiled`); return 1; }
        o.out(`${tag} runtime cargo wrapper ${cargoShim.shim} (identity ${cargoShim.identity.slice(0, 16)}, ${cargoShim.mode}) -> ${cargoShim.mode === "broker" ? "the RustRight broker, one carried request per call" : realCargo}: each cargo invocation ${cargoShim.mode === "broker" ? "is carried with its own receipt, verified by the gate," : "binds its workspace's checkout target directory"} or is refused`);
      }
      return 0;
    };
    if (snapshotB) {
      const sc = await import("../snapshot-check.mjs");
      try {
        const checkout = fs.realpathSync.native(root);
        directTiming.bindStart = Date.now();
        snapshotBCommit = sc.commitOf(checkout, String(snapshot), o.spawn);
        sc.verifySnapshotDir({ checkout, dir: snapshotB, ...snapshotBCommit, when: "before the compile", ...(o.snapshotLedger ? { ledger: o.snapshotLedger } : {}) });
        directTiming.bindEnd = Date.now();
        // App test scripts read git (ls-files, show HEAD:) as in a checkout; the snapshot holds no repository, so local scans get a
        // gate-owned view of exactly this commit, outside the snapshot (snapshot-git-view.mjs; Pulse Tier 1 t7, test:npm:pulse).
        try {
          const { seatSnapshotGitView } = await import("../snapshot-git-view.mjs");
          const originUrl = () => { const origin = o.spawn("git", ["config", "--get", "remote.origin.url"], { cwd: root }); return failed(origin) ? "" : text(origin).trim(); };
          snapshotGitView = seatSnapshotGitView({ checkout, snapshot: snapshotB, commit: snapshotBCommit.commit, viewRoot: path.join(path.dirname(path.dirname(path.resolve(snapshotB))), "snapshot-git"), originUrl, env: o.env });
          o.out(`${tag} snapshot git view for local scans: GIT_DIR ${snapshotGitView.dir}, HEAD ${snapshotBCommit.commit.slice(0, 12)}, ${snapshotGitView.files} tracked file(s), ${snapshotGitView.reused ? "seated earlier in this gate process, no git command" : `${snapshotGitView.ms} ms`}`);
        } catch (e) { o.err(`${tag} note: no snapshot git view (${e.message}); a local scan that reads git sees no repository`); }
        {
          const inputsModule = await import("../compile-inputs.mjs");
          const judged = inputsModule.judgeCompileInputs(snapshotB);
          const refused = judged.malformed ? [judged.malformed] : judged.findings.filter((f) => !judged.missing.includes(f));
          if (refused.length) throw Object.assign(new Error(`the snapshot's declared compile inputs are refused: ${refused.join("; ")}`), { code: "RK_COMPILE_INPUTS" });
          if (!o.preSidecarFastDiag) for (const f of judged.missing) o.out(`${tag} declared compile input: ${f}`);
          if (executor.kind === "direct") {
            directDeclared = judged.inputs;
            directDeclaredNotes = judged.missing.map((f) => `declared compile input: ${f}`);
          }
        }
        o.out(`${tag} snapshot ${snapshotB} is commit ${snapshotBCommit.commit} tree ${snapshotBCommit.tree} (verified before the compile)`);
        const installedB = sc.installSnapshotDependencies({ checkout, snapshot: snapshotB,...snapshotBCommit, ...(o.snapshotLedger !== undefined ? { ledger: o.snapshotLedger } : {}), roots: installRoots, ...(closure ? { packageDirs: npm.filter((u) => closure.npm.has(u.name)).map((u) => u.dir) } : {}), env: o.env, spawn: o.spawn });
        for (const r of installedB) o.out(`${tag} ${sc.describeInstall(r)}`);
        // Tell the door that every install root of the whole app was installed, so right-release prepare steps need not run pnpm install again.
        if (!closure && installedB.length && installedB.every((r) => !r.skipped)) o.onDependenciesInstalled?.(snapshotB);
      } catch (error) { o.err(`${tag} ${error.code === "RK_CHECK_ERROR" ? "RK_CHECK_ERROR" : "BLOCKED"}: ${error.message}`); return error.code === "RK_CHECK_ERROR" ? 2 : 1; }
      if (executor.kind === "broker" && manifests.length) {
        try {
          snapshotBroker = discoveryBroker ?? seamBrokerOf({ o, root, executor, commit: { sha: snapshotBCommit.commit, tree: snapshotBCommit.tree }, snapshot: { path: snapshotB, expectedTree: snapshotBCommit.tree }, which });
        } catch (error) { o.err(`${tag} BLOCKED: ${error.code ?? "RK_SNAPSHOT_BROKER"}: ${error.message}; nothing compiled`); return 1; }
        o.out(`${tag} broker snapshot compile: the seam, client ${snapshotBroker.client}, snapshot ${snapshotB}`);
      }
      { const rc = await bindCargoWrapper(snapshotB, snapshotBroker); if (rc) return rc; }
    }

    if (!planOnly && fullA && snapshotA && rust.workspaces.length) {
      const rc = await bindCargoWrapper(snapshotA, executor.kind === "broker" ? discoveryBroker : null);
      if (rc) return rc;
    }

    if (!planOnly && !classAOnly && !snapshotB) {
      const npmRootFiles = ["package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml", ".npmrc", ...ESLINT_CONFIG_FILES, ...BIOME_CONFIG_FILES];
      const inputs = [...new Set([...rust.units.map((u) => u.dir), ...npm.map((u) => u.dir), ...rust.workspaces.map((w) => w.cargoDir), "ci", "scripts", "vendor",
        ...(rust.workspaces.some((w) => w.cargoDir === ".") ? ["Cargo.toml", "Cargo.lock", "deny.toml"] : []),
        ".cargo", "rust-toolchain.toml", "rust-toolchain", "clippy.toml", "rustfmt.toml", ...npmRootFiles, ...npmRoots.filter((r) => r !== ".").flatMap((r) => npmRootFiles.map((f) => `${r}/${f}`))])];
      const dirtyRuns = pathspecBatches(inputs).map((batch) => git("status", "--porcelain", "--untracked-files=all", "--", ...batch));
      const dirtyFailed = dirtyRuns.find((r) => failed(r));
      const dirtyFiles = dirtyFailed ? [`git status failed: ${why(dirtyFailed)}`] : dirtyRuns.flatMap((r) => text(r).split(/\r?\n/)).filter(Boolean).filter((l) => !l.includes("node_modules"));
      if (dirtyFiles.length) {
        o.err(`${tag} BLOCKED: the checkout differs from HEAD where compile scans read it; commit or stash first:`);
        for (const l of dirtyFiles.slice(0, 20)) o.err(`  ${l}`);
        return 1;
      }
    }

    const diff = allFilesMode ? null : git("diff", "--name-only", "--diff-filter=ACMR", `${base}...HEAD`);
    if (diff && failed(diff)) { o.err(`${tag} cannot diff against ${base}: ${why(diff)}; pass --base <ref> or --all`); return 2; }
    const changed = allFilesMode ? files : [...new Set(text(diff).split(/\r?\n/).map((f) => f.trim()).filter(Boolean))].filter((f) => o.exists(path.join(repo, f)));
    if (allFilesMode) base = snapshot ?? "the working tree";

    let crateFeatures = {}; let packageFeatures = {}; let swiftPackages = {};
    try { const gateConfig = JSON.parse(o.readFile(path.join(repo, "ci/gate.config.json"))); crateFeatures = gateConfig.rust ?? {}; packageFeatures = gateConfig.npm ?? {}; swiftPackages = gateConfig.swift && typeof gateConfig.swift === "object" ? gateConfig.swift : {}; } catch {  }
    let e2eCrateDirs = null;
    if (rust.units.length) {
      try { const { e2eCrates } = await import("../app-check.mjs"); e2eCrateDirs = new Set(e2eCrates(repo, files).crates.map((c) => c.dir)); }
      catch (e) { o.err(`${tag} BLOCKED: cannot tell which crates are end-to-end crates (${e.message}); their tests would run as class B unit tests, so nothing is planned`); return 1; }
    }
    const rustLocks = {}; const scopeNames = new Set(); let restricted = false;
    for (const ws of rust.workspaces) {
      const lockPath = ws.cargoDir === "." ? "Cargo.lock" : `${ws.cargoDir}/Cargo.lock`;
      try { rustLocks[ws.cargoDir] = parseLock(o.readFile(path.join(repo, lockPath))); } catch { if (ws.units.length) o.out(`${tag} note: no ${lockPath}; reverse dependents are not checked`); }
      const nameOf = new Map(ws.units.map((u) => [u.crate, u.name]));
      const scope = ws.units.length ? lockScope({
        changed, cargoDir: ws.cargoDir, unitNames: new Set(nameOf.keys()),
        showBase: (f) => { const r = git("show", `${base}:${f}`); return failed(r) ? null : text(r); },
        readLock: () => o.readFile(path.join(repo, lockPath)),
        readManifest: () => o.readFile(path.join(repo, ws.cargoDir === "." ? "Cargo.toml" : `${ws.cargoDir}/Cargo.toml`)),
      }) : null;
      if (scope === null) for (const u of ws.units) scopeNames.add(u.name);
      else { restricted = true; for (const crate of scope) if (nameOf.has(crate)) scopeNames.add(nameOf.get(crate)); }
    }
    const rustScope = restricted ? scopeNames : null;

    let cargoLiveRoot = null;
    if (executor.kind === "broker" && manifests.length && snapshot && (snapshotA || snapshotB)) cargoLiveRoot = root;
    let crateDependents = null; let externalInputs = null;
    const crateUnits = rust.units.filter((u) => u.cargoDir === `crates/${u.crate}` && u.name === u.crate);
    if (crateUnits.length) {
      try {
        const { crateWorkspaces, pathDependencies, reverseDependents } = await import("../crate-workspaces.mjs");
        const io = { readFile: (f) => o.readFile(f), exists: (f) => o.exists(f), readdir: (d) => o.readdir(d) };
        const known = new Set(crateUnits.map((u) => u.name));
        const graph = new Map();
        for (const [name, set] of pathDependencies(repo, io, crateWorkspaces(repo, io))) if (known.has(name)) graph.set(name, new Set([...set].filter((d) => known.has(d))));
        crateDependents = (names) => reverseDependents([...names].filter((n) => known.has(n)), graph);
        externalInputs = vendorOwners(crateUnits, (u) => o.readFile(path.join(repo, u.dir, "Cargo.toml")));
      } catch (e) { o.err(`${tag} BLOCKED: cannot read the path dependencies between the crate workspaces (${e.message}); their reverse dependents would go unchecked, so nothing is planned`); return 1; }
    }
    let fullPlan;
    fullPlan = planScans({
      changed, contentRoot: repo, liveRoot: (classAOnly && snapshot) || snapshotB ? repo : root, trustedRoot: snapshotA ?? snapshotB ?? root, includeTests: true, rustScope, cargoCommand: planCargoCommand, targetDirs, cargoShim: Boolean(cargoShim),
      tier: option("--rule-tier") ?? (fullA ? "release" : "compile"), cargoLiveRoot,
      quietTests: fullA || o.env.RK_GATE_QUIET_TESTS === "local" ? "local" : "ci", packageFeatures, liveExecution: (fullA && (args.includes("--worktree") || Boolean(snapshotA))) || Boolean(snapshotB),
      e2eCrateDirs, swiftPackages,
      rustUnits: rust.units, npmUnits: npm, npmRoots, cargoDir: ".", rustLocks, crateFeatures, crateDependents, externalInputs,
      classBBatching: !o[PRIVATE_SCOPED_COMPILE], shardSolo: shardSoloOf(o, repo),
      localCompile: true,
      brokerAdmissionProbe: executor.kind === "broker",
      preSidecarFastDiag: Boolean(o.preSidecarFastDiag),
      exists: o.exists, readFile: o.readFile, platform: o.platform,
    });
    if (executor.kind === "refuse" && fullPlan.scans.some((x) => x.class === "B" || (x.kind === "test" && (!classAOnly || fullA)))) { o.err(`${tag} BLOCKED: ${executor.problem}`); return 1; }
    let plan = fullPlan;
    if (closure) {
      let kept;
      try {
        if (o[PRIVATE_SCOPED_COMPILE] && fullPlan.scans.some((scan) => scan.class === "B" && Array.isArray(scan.batch?.units))) throw new Error("scoped private compilation cannot admit pre-grouped Class B scans; use ungrouped planning");
        kept = closureTools.scopeScans(fullPlan.scans, closure, { rustUnits: rust.units, npmUnits: npm });
        plan = closureTools.scopedPlan(fullPlan, kept.scans, closure);
        if (o[PRIVATE_SCOPED_COMPILE]) {
          const { selector, unitDir } = o[PRIVATE_SCOPED_COMPILE];
          const npmUnit = npm.find((u) => u.dir === unitDir);
          const rustUnit = rust.units.find((u) => u.dir === unitDir);
          const owner = selector.startsWith("npm:") ? npmUnit?.name : rustUnit?.name;
          const names = selector.startsWith("npm:") ? [`test:npm:${owner}`] : [`check:${owner}`, `check-features:${owner}`, `clippy:${owner}`];
          if (!owner || !plan.scans.some((scan) => scan.class === "B" && names.some((prefix) => scan.id === prefix || scan.id.startsWith(`${prefix}:`)))) throw new Error(`${selector}: no unit-specific Class B compile or test scan was planned; declare an executable unit test or compile route`);
        }
      } catch (error) { o.err(`${tag} BLOCKED: ${error.message}`); return 1; }
      plan.notes = plan.notes.filter((n) => !n.includes("every Rust unit is in scope") && !n.startsWith("class B batching:"));
      const batchCandidates = plan.scans.filter((scan) => scan.class === "B" && scan.batchable);
      const batchCounts = new Map();
      for (const scan of batchCandidates) batchCounts.set(scan.batchable.key, (batchCounts.get(scan.batchable.key) ?? 0) + 1);
      const sharedGroups = [...batchCounts.values()].filter((count) => count > 1);
      if (batchCandidates.length) plan.notes.push(`class B batching: scoped plan has ${batchCandidates.length} eligible scan(s), including ${sharedGroups.reduce((sum, count) => sum + count, 0)} in ${sharedGroups.length} compatible group(s); actual batches depend on readiness and execution`);
      const classA = plan.scans.filter((s) => s.class === "A");
      const executing = classA.filter((s) => closureTools.isExecutingScan(s)).length;
      const cargoRun = classA.filter((s) => closureTools.isCargoScan(s)).length;
      const cargoExcluded = kept.dropped.filter((s) => closureTools.isCargoScan(s)).length;
      o.out(`${tag} scope ${closure.dirs.join(", ")}: dependency directories ${closure.dependencyDirs.join(", ")}; ${closure.npm.size} npm & ${closure.rust.size} Rust unit(s); Class A ${executing} executing scan(s) (${cargoRun} Cargo), ${classA.length - executing} repository file-only scan(s); ${kept.dropped.length} unrelated executing scan(s) excluded (${cargoExcluded} Cargo); ${plan.scans.length - classA.length} closure Class B scan(s) do not run in this check; install roots ${installRoots.join(", ") || "none"}; scope digest ${plan.scopeDigest}`);
    }
    const cargoMetadataTopologies = new Map();
    if (authenticateCargoWorkspace) {
      const cargoHome = cargoHomeOf(o.env);
      for (const row of plan.scans.filter((scan) => scan.class === "A" && /^cargo-metadata(:|$)/.test(scan.id))) {
        const proof = classACargoPath && cargoMetadata.cargoWorkspaceTopology({ root: repo, dir: row.cwd ?? ".", cargoHome });
        if (proof) cargoMetadataTopologies.set(row.id, proof);
        else row.cargoWorkspaceUncacheable = true;
      }
    }
    const unionContext = o[UNIT_LIST_UNION];
    if (unionContext && snapshotB) {
      try {
        const { publisherRequirementsForUnits, runPublisherSecretRequirement, proveWorkspaceCwd } = await import("../local-publish.mjs");
        const requirements = publisherRequirementsForUnits({ selected: unionContext.selected, snapshot: repo, rustUnits: rust.units, npmUnits: npm, platform: o.platform, env: o.env });
        unionContext.expected = new Map(requirements.map((entry) => [entry.selector, entry.requirements.length]));
        const external = []; const scoped = []; const owner = new Map(); const verdicts = new Map(); const initialFailures = new Set();
        const { directReadSpawn } = await import("../snapshot-metadata.mjs");
        const pathKey = o.platform === "win32" ? (Object.keys(o.env).find((k) => k.toUpperCase() === "PATH") ?? "Path") : "PATH";
        const direct = directCargoPath({ env: { ...o.env, PATH: o.env[pathKey] }, exists: o.exists, platform: o.platform, gateWrappers: true });
        const directSpawn = directReadSpawn({ spawn: withDeclaredClient((c, a, opts) => o.spawn(c, a, opts)), cargoCommand: planCargoCommand, snapshotRoot: repo, directPath: direct.path, pathKey, tmpRoot: gateTmpRoot({ env: o.env, platform: o.platform, exists: o.exists }), env: o.env, err: o.err });
        for (const entry of requirements) {
          const rows = []; verdicts.set(entry.selector, entry.verdict);
          for (const requirement of entry.requirements) {
            owner.set(requirement.id, entry.selector);
            if (requirement.internal === "scanCrateForSecrets") {
              const evidence = await runPublisherSecretRequirement({ requirement, snapshot: repo, commit: snapshotBCommit.commit, tree: snapshotBCommit.tree, verifySnapshot: o.verifyUnionSnapshot });
              unionContext.internal.push({ selector: entry.selector, id: requirement.id, coverageKey: requirement.coverageKey, status: evidence.status, evidenceHash: evidence.evidenceHash, ...(evidence.findings.length ? { findings: evidence.findings } : {}) });
              if (evidence.status !== "pass") { initialFailures.add(entry.selector); o.err(`${tag} ${entry.selector}: publisher secret scan failed (${evidence.findings.join(", ")})`); }
            } else if (requirement.executable === "cargo" && requirement.argv[0] === "fmt") {
              if (!await o.verifyUnionSnapshot()) throw new Error("snapshot changed before publisher fmt");
              const result = directSpawn(planCargoCommand[0], [...planCargoCommand.slice(1), ...requirement.argv], { cwd: path.join(repo, requirement.cwd), env: requirement.env });
              if (!await o.verifyUnionSnapshot()) throw new Error("snapshot changed after publisher fmt");
              const status = failed(result) ? "fail" : "pass";
              const evidence = { id: requirement.id, coverageKey: requirement.coverageKey, commit: snapshotBCommit.commit, tree: snapshotBCommit.tree, status };
              unionContext.internal.push({ selector: entry.selector, ...evidence, evidenceHash: createHash("sha256").update(JSON.stringify(evidence)).digest("hex") });
              if (status !== "pass") { initialFailures.add(entry.selector); o.err(`${tag} ${entry.selector}: publisher fmt failed: ${why(result)}`); }
            } else { external.push(requirement); rows.push(requirement); }
          }
          if (!rows.length) throw new Error(`${entry.selector}: no executable publisher compile requirements`);
          scoped.push({ selector: entry.selector, requirements: rows });
        }
        const normalizedCwds = new Map(); const cwdProofs = [];
        const toolchains = new Map();
        const fixedToolchain = /[\\/]toolchains[\\/]([^\\/]+)[\\/]bin[\\/]cargo(?:\.exe)?$/i.exec(String(direct.cargo ?? ""))?.[1] ?? null;
        const toolchainOf = (dir) => {
          if (fixedToolchain) return { toolchain: fixedToolchain };
          if (!toolchains.has(dir)) {
            const sep = o.platform === "win32" ? ";" : ":"; const exe = o.platform === "win32" ? "rustup.exe" : "rustup";
            const onPath = String(direct.path ?? "").split(sep).filter(Boolean).some((d) => o.exists(path.join(d, exe)));
            const home = o.env.CARGO_HOME || path.join(o.env.USERPROFILE || o.env.HOME || "", ".cargo");
            const rustupCmd = onPath ? "rustup" : (o.exists(path.join(home, "bin", exe)) ? path.join(home, "bin", exe) : "rustup");
            const result = o.spawn(rustupCmd, ["show", "active-toolchain"], { cwd: dir, env: { ...o.env, [pathKey]: direct.path }, timeout: 20000 });
            toolchains.set(dir, failed(result) ? { error: result?.error ? "spawn-error" : `exit-${Number.isInteger(result?.status) ? result.status : "unknown"}` } : { toolchain: text(result).trim().split(/\s+/)[0] });
          }
          return toolchains.get(dir);
        };
        for (const requirement of external) if (requirement.executable === "cargo" && ((requirement.phase === "compile" && ["check", "clippy", "doc"].includes(requirement.argv[0])) || (requirement.phase === "test" && requirement.argv[0] === "test"))) {
          const proof = proveWorkspaceCwd({ requirement, snapshot: repo, checkout: root, toolchainOf, exists: o.exists });
          if (proof.normalized) normalizedCwds.set(requirement.id, proof.cwd);
          cwdProofs.push({ id: requirement.id, cwd: proof.cwd, normalized: proof.normalized, reason: proof.reason });
        }
        unionContext.cwdProofs = cwdProofs;
        { const by = new Map(); for (const proof of cwdProofs) { const k = proof.normalized ? "moved" : proof.reason; by.set(k, (by.get(k) ?? 0) + 1); }
          o.out(`${tag} note: publisher working-directory proofs: ${[...by].map(([k, n]) => `${n} ${k}`).join("; ") || "none"}`); }
        const config = JSON.parse(o.readFile(path.join(repo, "ci/gate.config.json")));
        const dependencies = Object.fromEntries(unionContext.selected.map((unit) => [unit.selector, (unit.deps ?? []).filter((dep) => unionContext.selected.some((u) => u.selector === dep))]));
        const blocked = blockedUnitsOf({ dependencies, initialFailures });
        const solo = shardSoloOf(o, repo);
        const dirOf = new Map(unionContext.selected.map((unit) => [unit.selector, unit.dir]));
        const adapt = (requirement) => {
          const sel = owner.get(requirement.id);
          const unit = sel?.replace(/^cargo:/, "");
          const quiet = sel?.startsWith("cargo:") ? config.rust?.[unit]?.quietTests === true : false;
          const alone = sel?.startsWith("cargo:") && (sidecarBoundCrate({ dir: path.join(repo, dirOf.get(sel) ?? `crates/${unit}`), exists: o.exists, readFile: o.readFile }).bound);
          return publisherRequirementScan(requirement, { platform: o.platform, cargoCommand: planCargoCommand, cargoLiveRoot, targetDirs, quiet, allowIgnored: verdicts.get(sel)?.allowIgnored === true, batch: !alone });
        };
        const planned = planUnitListScans({ entries: scoped, planned: plan.scans, normalizedCwds, adapt, blocked });
        const provers = new Set(planned.provers);
        for (const [i, scan] of plan.scans.entries()) if (provers.has(scan.id)) plan.scans[i] = { ...scan, provesPublisher: true };
        for (const scan of planned.scans) plan.scans.push(scan);
        const publisherDigest = digestScanSet(planned.scans);
        { const keys = new Set(planned.scans.filter((x) => x.batchable).map((x) => x.batchable.key));
          o.out(`${tag} note: unit-list publisher scans: ${planned.scans.length} scan(s) for ${scoped.reduce((n, e) => n + e.requirements.length, 0)} external requirement(s) of ${scoped.length} unit(s); ${planned.scans.filter((x) => x.batchable).length} batchable in ${keys.size} configuration group(s) (runScans groups them); ${planned.providerOf.size} proved by a plan row (NN27); ${blocked.size} unit(s) blocked before any compile; publisher scan-set digest ${publisherDigest}`); }
        unionContext.publisher = { scoped, dependencies, blocked, scanOf: planned.scanOf, providerOf: planned.providerOf, scanIds: planned.scans.map((x) => x.id), scanSetDigest: publisherDigest, verify: async ({ row, member, attempts, requirement }) => {
          const verdict = verdicts.get(member.selector);
          const proof = { commit: snapshotBCommit.commit, tree: snapshotBCommit.tree, requirement: member.coverageKey, command: row?.command ?? null, attempts, snapshotEvidence: row?.snapshotEvidence ?? null, testRun: row?.testRun ?? null, results: row?.results ?? null };
          unionContext.commands.push({ selector: member.selector, id: member.id, ...proof });
          if (!row || row.status !== "pass" || (requirement.phase === "test" && (row.testRun?.outputTruncated || (!verdict.allowMissingAssets && (row.testRun?.skipMarkers ?? 0) > 0) || (!verdict.allowIgnored && (row.results?.skipped ?? 0) > 0)))) return { ok: false };
          if (executor.kind === "broker" && requirement.executable === "cargo" && !/^[0-9a-f]{64}$/.test(row.snapshotEvidence?.receiptSha256 ?? "")) return { ok: false };
          return { ok: true, evidenceHash: createHash("sha256").update(JSON.stringify(proof)).digest("hex") };
        } };
        unionContext.owner = owner;
      } catch (error) { o.err(`${tag} BLOCKED: cannot prepare canonical unit-list compile: ${error.message}`); return 1; }
    }
    o.onQualifyOwed?.((plan.qualifyOwed ?? []).filter((x) => x.kind !== "e2e-crate" || plan.scans.some((s) => s.id === x.id)));
    const defaultJobs = typeof os.availableParallelism === "function" ? os.availableParallelism() : os.cpus().length;
    const jobs = classAConcurrency({ cpus: defaultJobs, totalMemBytes: os.totalmem() });
    const brokerHost = executor.kind === "broker";
    const classBJobs = LOCAL_CLASS_B_JOBS;
    const executorClient = path.basename(String(cargoCommand[0] ?? "")).replace(/\.(exe|cmd|bat)$/i, "") === "rustright" ? (brokerClientOf(o, executor) ?? cargoCommand[0]) : null;
    const brokerClient = !brokerHost ? null : declaredClient ? "rustright" : managedRuntimeClient(o.env, o.platform, o.exists) ?? executorClient;
    const brokerWire = (() => {
      if (!brokerClient || o.spawn !== defaultSpawn) return null;
      try { const target = brokerControlTarget({ ...o, env: { ...o.env, ...(executor.env ?? {}) } }, { client: brokerClient }); return target.ok ? { endpoint: target.endpoint, protocol: BUILD_CONTROL_PROTOCOL, runtime: target.identity } : null; } catch { return null; }
    })();
    const brokerLive = brokerClient ? createBrokerLive({ client: brokerClient, env: { ...o.env, ...(executor.env ?? {}) }, spawn: withDeclaredClient(defaultSpawnAsync), platform: o.platform, wire: brokerWire }) : null;

    if (planOnly) {
      o.out(`${tag} plan: ${plan.scans.length} scan(s) for ${changed.length} changed file(s) vs ${base.slice(0, 12)} (reads the working tree; nothing runs)`);
      const wsList = rust.workspaces.filter((w) => !(w.units.length === 1 && w.units[0].name === w.units[0].crate && w.cargoDir === `crates/${w.units[0].crate}`)).map((w) => w.cargoDir);
      const wsNote = wsList.length === 1 ? (wsList[0] === "." ? "" : ` (workspace ${wsList[0]})`) : wsList.length > 1 ? ` (workspaces ${wsList.join(", ")})` : "";
      o.out(`${tag} rust units: ${rust.units.map((u) => `${u.name}=${u.dir}`).join(", ") || "none"}${wsNote}; npm units: ${npm.map((u) => `${u.name}=${u.dir}`).join(", ") || "none"}`);
      for (const s of plan.scans) o.out(`  [${s.class}] ${s.id} :: ${s.command}${plan.deferred.includes(s.id) ? " [deferred: no local compile grant]" : ""}`);
      for (const n of plan.notes) o.out(`${tag} note: ${n}`);
      return 0;
    }

    for (const n of plan.notes) o.out(`${tag} note: ${n}`);
    o.out(`${tag} executor: ${executor.kind}${executor.kind === "broker" ? ` (${cargoCommand.join(" ")})` : " (no broker on this host: cargo runs directly, through the same gates)"}`);
    const quietCount = plan.scans.filter((s) => s.quiet === true).length;
    o.out(`${tag} ${plan.scans.length} scan(s) for ${changed.length} changed file(s) vs ${base.slice(0, 12)}; class A scans ${jobs} at a time, ${brokerHost ? `class B: the broker queues and orders the carried scans of every component, no gate count (local test suites the broker does not see: ${classBJobs} at a time)` : `class B scans ${classBJobs} component(s) at a time`}${quietCount ? `, ${quietCount} quiet test scan(s) last under the broker's quiet lease` : ""}`);
    let signalCode = 0;
    for (const sig of ["SIGINT", "SIGTERM"]) {
      const handler = () => {
        if (ac.signal.aborted) process.exit(128 + (sig === "SIGINT" ? 2 : 15));
        signalCode = 128 + (sig === "SIGINT" ? 2 : 15);
        o.err(`${tag} ${sig}: stopping; running scans are being killed`);
        ac.abort();
      };
      process.on(sig, handler); signals.push([sig, handler]);
    }
    let cache = null;
    let classAHistory = null;
    let classBHistory = null;
    const nodeCheckRejects = new Map();
    let nodeCheckDiagnosticId = null; let nodeCheckDiagnosticState = "not-seen";
    const countNodeCheckRejection = (reason, scanId) => {
      if (!["setup-error", "row-shape", "runtime-path", "source-path", "shim-proof", "node-options", "node-environment", "loader-environment", "runtime-config-environment", "row-error"].includes(reason)) return;
      nodeCheckRejects.set(reason, (nodeCheckRejects.get(reason) ?? 0) + 1);
      if (scanId === nodeCheckDiagnosticId) nodeCheckDiagnosticState = `rejected:${reason}`;
    };
    const scanKeys = new Map();
    const keyErrors = new Map(); let cacheDisabled = null;
    const keyError = (scan, error) => keyErrors.set(scan.id, String(error?.message ?? error).slice(0, 300));
    const uncacheableReasons = new Map();
    const uncacheable = (scan, reason) => uncacheableReasons.set(scan.id, reason);
    const liveFullA = fullA && args.includes("--worktree");
    const snapFullA = fullA && Boolean(snapshotA);
    const hostedFullA = fullA && Boolean(hostedCommitA);
    const boundFullA = liveFullA || snapFullA || hostedFullA;
    const liveBase = snapFullA ? snapshotA : root;
    const liveTree = () => {
      const listed = git("ls-files", "-z", "--cached", "--others", "--exclude-standard");
      if (failed(listed)) throw new Error(`cannot list the working tree: ${why(listed)}`);
      const files = [...new Set(text(listed).split("\0").filter(Boolean).map(posix))].filter((f) => { try { return fs.statSync(path.join(root, f)).isFile(); } catch { return false; } }).sort();
      const ids = new Map();
      for (const batch of pathspecBatches(files, 60000)) {
        const r = o.spawn("git", ["hash-object", "--no-filters", "--stdin-paths"], { cwd: root, input: `${batch.join("\n")}\n` });
        if (failed(r)) throw new Error(`git hash-object failed: ${why(r)}`);
        const out = text(r).split(/\r?\n/).filter(Boolean);
        if (out.length !== batch.length) throw new Error("git hash-object returned a short list");
        batch.forEach((f, i) => ids.set(f, out[i]));
      }
      const digestOf = (list) => createHash("sha256").update(list.map((f) => `${f}\t${ids.get(f)}\n`).join("")).digest("hex");
      return { files, ids, digestOf, digest: digestOf(files) };
    };
    let live = null;
    if (liveFullA) {
      try { live = liveTree(); } catch (error) { o.err(`${tag} BLOCKED: cannot bind full class A to the working tree's bytes (${error.message})`); return 1; }
    }
    if (hostedFullA) {
      try {
        await verifyCommittedCheckout({ git, root, ...hostedCommitA, when: "before class A" });
        live = (await import("../snapshot-check.mjs")).commitFiles(root, hostedCommitA.commit, o.spawn);
      } catch (error) { o.err(`${tag} RK_CHECK_ERROR: ${error.message}; nothing scanned`); return 2; }
    }
    let snapshotCommitId = null;
    if (snapFullA) {
      const sc = await import("../snapshot-check.mjs");
      try {
        const checkout = fs.realpathSync.native(root);
        const ct = sc.commitOf(checkout, String(snapshot), o.spawn);
        snapshotCommitId = ct;
        sc.verifySnapshotDir({ checkout, dir: snapshotA, ...ct, when: "before class A" });
        live = sc.commitFiles(checkout, ct.commit, o.spawn);
        const unscopedRoots = npmRoots.filter((r) => !installRoots.includes(r));
        if (unscopedRoots.length) for (const r of sc.verifySnapshotStore({ checkout, snapshot: snapshotA, ...ct, roots: unscopedRoots, tmpRoot: gateTmpRoot({ env: o.env, platform: o.platform, exists: o.exists }), env: o.env, spawn: o.spawn })) o.out(`${tag} ${sc.describeStoreCheck(r)}`);
        const installed = sc.installSnapshotDependencies({ checkout, snapshot: snapshotA, ...ct, roots: installRoots, ...(closure ? { packageDirs: npm.filter((u) => closure.npm.has(u.name)).map((u) => u.dir) } : {}), env: o.env, spawn: o.spawn });
        for (const r of installed) o.out(`${tag} ${sc.describeInstall(r)}`);
      } catch (error) { o.err(`${tag} ${error.code === "RK_CHECK_ERROR" ? "RK_CHECK_ERROR" : "BLOCKED"}: ${error.message}`); return error.code === "RK_CHECK_ERROR" ? 2 : 1; }
    } else if (classAOnly && snapshotA && !planOnly && npmRoots.length) {
      const sc = await import("../snapshot-check.mjs");
      try {
        const checkout = fs.realpathSync.native(root);
        const ct = sc.commitOf(checkout, String(snapshot), o.spawn);
        for (const r of sc.verifySnapshotStore({ checkout, snapshot: snapshotA, ...ct, roots: npmRoots, tmpRoot: gateTmpRoot({ env: o.env, platform: o.platform, exists: o.exists }), env: o.env, spawn: o.spawn })) o.out(`${tag} ${sc.describeStoreCheck(r)}`);
      } catch (error) { o.err(`${tag} ${error.code === "RK_CHECK_ERROR" ? "RK_CHECK_ERROR" : "BLOCKED"}: ${error.message}`); return error.code === "RK_CHECK_ERROR" ? 2 : 1; }
    }
    const liveSnapshot = live?.digest ?? null;
    let envAtStart = null; let envStartWithCaches = null; let cachesAtStart = null; let rowEnvironment = null;
    if (boundFullA) {
      const orphans = orphanedPnpmStores({ root: liveBase, files: live.files });
      if (orphans.length) { o.err(`${tag} BLOCKED: orphaned nested pnpm store(s) ${orphans.join(", ")}: left by a standalone install in a workspace member; they can hold stale dependencies and make concurrent vitest runs clear their shared module cache under each other. Move them aside (or reinstall) and run again.`); return 1; }
      let pinFixtures = [];
      try { const f = JSON.parse(o.readFile(path.join(liveBase, GATE_CONFIG))).fixtures; if (Array.isArray(f)) pinFixtures = f.filter((d) => typeof d === "string"); } catch {  }
      const pinProblem = pnpmPinProblem({ root: liveBase, files: live.files, spawn: o.spawn, readFile: o.readFile, fixtures: pinFixtures, platform: o.platform });
      if (pinProblem) { o.err(`${tag} BLOCKED: ${pinProblem.message}; no class A row ran`); return 1; }
      try {
        envAtStart = classAEnvironmentDigest({ root: liveBase, gatePackage: o.gatePackage, files: live.files, spawn: o.spawn, includeCaches: false, onRowEnvironment: (value) => { rowEnvironment = value; } });
        envStartWithCaches = envAtStart;
        cachesAtStart = toolCacheManifest({ root: liveBase, files: live.files });
      }
      catch (error) { o.err(`${tag} BLOCKED: ${error.message}`); return 1; }
    }
    if (boundFullA) {
      try {
        const common = git("rev-parse", "--git-common-dir");
        if (failed(common)) throw new Error("no git directory");
        const { files, ids, digestOf } = live;
        let byDir = null;
        const under = (dir) => {
          if (dir === "." || dir === "") return files;
          if (!byDir) { byDir = new Map(); for (const f of files) { for (let at = f.indexOf("/"); at >= 0; at = f.indexOf("/", at + 1)) { const d = f.slice(0, at); const list = byDir.get(d); if (list) list.push(f); else byDir.set(d, [f]); } } }
          return byDir.get(dir) ?? (ids.has(dir) ? [dir] : []);
        };
        const objectIdMemo = new Map();
        const objectId = (p) => { if (ids.has(p)) return ids.get(p); if (!objectIdMemo.has(p)) objectIdMemo.set(p, under(p).length ? digestOf(under(p)) : null); return objectIdMemo.get(p); };
        const storeDir = path.join(path.resolve(root, text(common).trim()), "rightkit-gate-cache-v4");
        classAHistory = o[CLASS_A_HISTORY] ?? openClassAHistory({ historyRoot: path.join(gateRunsRoot({ env: o.env, platform: o.platform }), "rightkit-class-a-history"), storeDir, onRestart: cacheRestartNote(o) });
        const store = fileScanCache(storeDir);
        const listFiles = (dir) => under(dir);
        const readBlob = (p) => fs.readFileSync(path.join(liveBase, p), "utf8");
        const environment = rowEnvironment;
        const digest = buildCacheDigest({ objectId, headTree: digestOf(files), rustUnits: rust.units, npmUnits: npm, cargoDir: ".", rustLocks, crateFeatures, listFiles, readBlob, onKeyError: keyError, shellcheckRoot: liveBase, shellcheckEnv: o.env, onUncacheable: uncacheable, toolchainKey: resolvedToolchainKey(brokerToolchainOf(o, executor)) });
        const rowShape = (scan) => (scan.tscWorkspace ? `:tscws=${createHash("sha256").update(canonicalJson([...scan.tscWorkspace].sort())).digest("hex")}` : "");
        nodeCheckDiagnosticId = plan.scans.filter((scan) => scan.class === "A" && scan.id.startsWith("node-check:")).map((scan) => scan.id).sort()[0];
        const nodeCheckModule = null;
        const nodeCheckDigest = nodeCheckModule ? nodeCheckModule.createNodeCheckCacheDigest({ snapshot: liveBase, tree: digestOf(files), files, gateIdentity: gateCodeIdentity(), gatePackage: o.gatePackage, nodePath: process.execPath, onReject: countNodeCheckRejection, ...(o.env.RIGHTKIT_PREPARATION_DIAGNOSTIC_DIR && nodeCheckDiagnosticId ? { onDiagnostic: (record) => { nodeCheckDiagnosticState = "eligible"; nodeCheckModule.writeNodeCheckDiagnostic(o.env.RIGHTKIT_PREPARATION_DIAGNOSTIC_DIR, record); }, diagnosticScanId: nodeCheckDiagnosticId } : {}) }) : null;
        cache = { ...store, narrowNodeCheck: false, uncacheableReason: (scan) => uncacheableReasons.get(scan.id), entryNow: (p) => objectId(p), digest: (scan, context) => {
          if (/^(?:build-helpers|signing-notary-readiness|broker-admission-probe)(:|$)/.test(scan.id) || scan.uncacheable || scan.cargoWorkspaceUncacheable) {
            if (!uncacheableReasons.has(scan.id)) uncacheable(scan, "live host/broker readiness probe");
            return null;
          }
          const key = digest(scan);
          const topology = cargoMetadataTopologies.get(scan.id);
          const full = key === null ? null : key + ":" + (classAEnvironmentBound(scan) ? environment : CLASS_A_KEY_SCHEMA) + rowShape(scan) + (topology ? ":metadata=" + topology : "");
          scanKeys.set(scan.id, full);
          return full;
        } };
      } catch (error) {
        cacheDisabled = `class A cache preparation failed: ${error?.message ?? error}`;
        o.err(`${tag} BLOCKED: ${cacheDisabled}`);
        return 1;
      }
    }
    if (!classAOnly) {
      const needsForecast = !o.runScans;
      try {
        const named = option("--commit"); const headSha = snapshotBCommit?.commit ?? (/^[0-9a-f]{40}$/.test(named ?? "") ? named : text(git("rev-parse", "HEAD")).trim());
        const treeId = text(git("rev-parse", `${headSha}^{tree}`)).trim();
        const common = git("rev-parse", "--git-common-dir");
        if (headSha && treeId && !failed(common) && text(common).trim()) {
          let treeIds = null; let treeFiles = null;
          const loadTree = () => {
            if (treeIds) return;
            const r = git("ls-tree", "-r", "-t", "-z", headSha);
            if (failed(r)) throw new Error(`git ls-tree failed: ${why(r)}`);
            treeIds = new Map(); treeFiles = [];
            for (const entry of text(r).split("\0").filter(Boolean)) { const tab = entry.indexOf("\t"); const head = entry.slice(0, tab).split(/\s+/); const p = entry.slice(tab + 1); treeIds.set(p, head[2] ?? null); if (head[1] !== "tree") treeFiles.push(p); }
          };
          const objectId = (p) => {
            loadTree();
            const key = String(p).replaceAll("\\", "/").replace(/^\.\//, "").replace(/\/+$/, "");
            return key === "" || key === "." ? treeId : (treeIds.get(key) ?? null);
          };
          const keyFromSnapshot = Boolean(snapshotB && snapshotBCommit && snapshotBCommit.commit === headSha && !o.keyReadsFromGit);
          const storeDir = path.join(path.resolve(root, text(common).trim()), "rightkit-gate-cache-v4");
          if (needsForecast) classBHistory = openClassBHistory({ historyRoot: path.join(gateRunsRoot({ env: o.env, platform: o.platform }), "rightkit-class-a-history"), storeDir, onRestart: cacheRestartNote(o) });
          if (needsForecast && !classAHistory && !(snapshotB && o.classAEarlier === true)) classAHistory = o[CLASS_A_HISTORY] ?? openClassAHistory({ historyRoot: path.join(gateRunsRoot({ env: o.env, platform: o.platform }), "rightkit-class-a-history"), storeDir, onRestart: cacheRestartNote(o) });
          const store = fileScanCache(storeDir);
          const listFiles = (dir) => {
            if (keyFromSnapshot) {
              loadTree(); const d = posix(dir).replace(/^\.\//, "").replace(/\/+$/, "");
              return d === "" || d === "." ? [...treeFiles] : treeFiles.filter((p) => p === d || p.startsWith(`${d}/`));
            }
            const r = git("ls-tree", "-r", "--name-only", "-z", headSha, "--", dir);
            if (failed(r)) throw new Error(`git ls-tree failed: ${why(r)}`);
            return text(r).split("\0").filter(Boolean).map(posix);
          };
          const readBlob = (p) => {
            if (keyFromSnapshot) { try { return fs.readFileSync(path.join(snapshotB, ...posix(p).split("/")), "utf8"); } catch {  } }
            const r = git("show", `${headSha}:${p}`);
            if (failed(r)) throw new Error(`git show failed: ${why(r)}`);
            return text(r);
          };
          const rawRowDigest = buildCacheDigest({ objectId, headTree: treeId, rustUnits: rust.units, npmUnits: npm, cargoDir: ".", rustLocks, crateFeatures, listFiles, readBlob, onKeyError: keyError, toolchainKey: resolvedToolchainKey(brokerToolchainOf(o, executor)) });
          const rowDigest = (scan) => {
            const k = `${treeId}\0${canonicalJson({ id: scan.id, args: scan.args ?? null, env: scan.env ?? null, cwd: scan.cwd ?? null, root: scan.root ?? null, kind: scan.kind ?? null, coverageKey: scan.coverageKey ?? null, runOutside: scan.runOutside ?? null, batch: scan.batch ?? null, command: scan.command ?? null })}`;
            if (ROW_DIGEST_MEMO.has(k)) { ROW_DIGEST_STATS.hits += 1; return ROW_DIGEST_MEMO.get(k); }
            const t0 = performance.now(); const d = rawRowDigest(scan); ROW_DIGEST_STATS.ms += performance.now() - t0; ROW_DIGEST_STATS.misses += 1;
            if (d !== null && d !== undefined) ROW_DIGEST_MEMO.set(k, d);
            return d;
          };
          const gateIdentity = classBKeyIdentity(snapshotB && brokerHost ? "seam" : "direct");
          cache = { ...store, digest: (scan) => { const key = rowDigest(scan); const full = key === null ? null : `${key}:${gateIdentity}`; scanKeys.set(scan.id, full); for (const member of scan.batch?.members ?? []) scanKeys.set(member, full); return full; } };
        } else {
          cacheDisabled = `class B result cache disabled: ${!headSha ? "no commit" : !treeId ? "no tree id" : `git common dir unreadable (${why(common)})`}`;
          if (!needsForecast) o.err(`${tag} note: ${cacheDisabled}`);
        }
      } catch (error) {
        cache = null;
        cacheDisabled = `class B cache preparation failed: ${error?.message ?? error}`;
        if (!needsForecast) o.err(`${tag} note: ${cacheDisabled}`);
      }
      if (needsForecast && (!classBHistory || !cache)) { o.err(`${tag} RK_CACHE_DIVERGENCE: ${cacheDisabled}`); return 1; }
    }
    let scanTools;
    try {
      scanTools = await (o.loadScanToolPolicy ?? (async (q) => (await import("../scan-tool-enrolment.mjs")).loadScanToolPolicy(q)))({
        dataRoot: resolveManagedRoots({ env: o.env, platform: o.platform }).gateRoot, platform: o.platform, gateFile: callingGatePath(), checkout: root, fromPipeline: scanToolPolicyFromPipeline,
      });
    } catch (error) { o.err(`${tag} BLOCKED: ${error.code ?? "RK_SCAN_TOOLS"}: ${error.message}; no scan ran`); return 1; }
    const enrolledTools = Object.keys(scanTools?.policy ?? {});
    if (enrolledTools.length) o.out(`${tag} scan-tool policy: ${enrolledTools.map((name) => `${name} (${scanTools.sources?.[name] ?? "enrolled"})`).join(", ")}`);
    const classAEarlier = Boolean(snapshotB && o.classAEarlier === true);
    if (classAEarlier) o.out(`${tag} class A is not repeated: it ran once before the compile, under the cargo wrapper, on this snapshot`);
    let gateSeam = null;
    const seamSnapshot = snapshotB && snapshotBCommit ? { path: snapshotB, id: snapshotBCommit, what: "class B runs as rustright cargo in" } : snapFullA && snapshotA && snapshotCommitId ? { path: snapshotA, id: snapshotCommitId, what: "class A writes the verdict for" } : null;
    if (seamSnapshot && brokerHost) {
      try {
        const snapshotPath = path.resolve(seamSnapshot.path);
        const state = JSON.parse(o.readFile(`${snapshotPath}.state.json`));
        if (state?.schema !== "rightkit.snapshot-state/1" || state.commit !== seamSnapshot.id.commit || state.tree !== seamSnapshot.id.tree || typeof state.repoKey !== "string") throw new Error(`${snapshotPath}.state.json does not describe commit ${seamSnapshot.id.commit} tree ${seamSnapshot.id.tree}`);
        gateSeam = { commit: seamSnapshot.id.commit, tree: seamSnapshot.id.tree, repoKey: state.repoKey, snapshot: snapshotPath, verdictDir: path.join(path.dirname(path.dirname(snapshotPath)), "class-a-verdicts"), outputRoots: null , scope: scopeDirs.length ? scopeDirs : (classAEarlier && Array.isArray(o.seamScope) && o.seamScope.length ? o.seamScope : null) };
        o.out(`${tag} seam: ${seamSnapshot.what} ${snapshotPath}, commit ${seamSnapshot.id.commit.slice(0, 12)}; Class A verdicts under ${gateSeam.verdictDir}`);
      } catch (error) { o.err(`${tag} BLOCKED: RK_SEAM: ${error.message}; nothing ran`); return 1; }
    }
    directTiming.cargoStart = Date.now();
    const stageClasses = classAOnly ? ["A"] : classAEarlier ? ["B"] : ["A", "B"];
    const signingAgentHealth = typeof o.signingAgentHealth === "function" ? o.signingAgentHealth : (o.platform === "darwin" ? async () => {
      try { return await requestSigningAgent({ schema: 1, type: "probe" }); }
      catch (error) {
        if (error?.code === "MAC_SIGNING_AGENT_PROTOCOL") return requestSigningAgent({ schema: 1, type: "health" });
        throw error;
      }
    } : null);
    const brokerAdmissionProbe = typeof o.brokerAdmissionProbe === "function" ? o.brokerAdmissionProbe : (!brokerHost ? null : async () => {
      const target = brokerControlTarget({ ...o, env: { ...o.env, ...(executor.env ?? {}) } }, { client: brokerClient ?? executor?.client ?? cargoCommand[0] });
      if (!target.ok) return { ok: false, code: "RK_BROKER_ADMISSION_REFUSED", message: target.problem };
      const frame = await wireStatus({ endpoint: target.endpoint, protocol: BUILD_CONTROL_PROTOCOL, runtime: target.identity, id: HANDSHAKE_PROBE_ID });
      if (!frame) return { ok: false, code: "RK_BROKER_UNAVAILABLE", message: `no read-only STATUS answer from broker at ${target.endpoint}` };
      if (frame.status === "REJECTED" || frame.authorized === false || frame.leaseRights === false) {
        return { ok: false, code: frame.code ?? "RK_BROKER_ADMISSION_REFUSED", message: frame.message ?? frame.reason ?? "broker status refused admission" };
      }
      return { ok: true, dataRoot: frame.roots?.dataRoot ?? null, leaseRights: frame.leaseRights, sshCallerAllowed: frame.sshCallerAllowed, capabilities: frame.capabilities };
    });
    const scanOptions = {
      tier: option("--rule-tier") ?? (fullA ? "release" : "compile"),
      ...(o.dispatchGate ? { dispatchGate: o.dispatchGate } : {}),
      ...(o.onClassBSent ? { onClassBSent: o.onClassBSent } : {}),
      ...(snapshotGitView ? { snapshotGitEnv: snapshotGitView.env } : {}),
      ...(signingAgentHealth ? { signingAgentHealth } : {}),
      ...(brokerAdmissionProbe ? { brokerAdmissionProbe } : {}),
      ...(authenticateCargoWorkspace ? { cargoWorkspaceFactsFor: authenticateCargoWorkspace } : {}),
      ...(classACargoPath ? { classAToolPaths: { cargo: classACargoPath } } : {}),
      ...(() => { const bt = brokerToolchainOf(o, executor); return bt ? { brokerToolchain: bt } : {}; })(),
      ...(snapshot ? { trackedFiles: files } : {}),
      classes: stageClasses, ...(classAEarlier ? { classAEarlier: true } : {}), jobs, classBJobs, classBBatching: !o[PRIVATE_SCOPED_COMPILE], groupTests: true,
      classBPipeline: Number.POSITIVE_INFINITY, ...(brokerHost ? { brokerHost: true } : {}), ...(brokerLive ? { brokerLive } : {}), signal: ac.signal, ...(cache ? { cache } : {}),
      ...(brokerHost && cache ? { failureIdentity: `broker-protocol:${BUILD_CONTROL_PROTOCOL}` } : {}),
      ...(declaredClient && !scanSpawn ? { spawn: withDeclaredClient(defaultSpawnAsync) } : {}),
      ...(gateSeam ? { gateSeam } : {}),
      toolPolicy: scanTools?.policy ?? {},
      ...(scanSpawn ? { spawn: scanSpawn, tmpRoot: gateTmpRoot({ env: o.env, platform: o.platform, exists: o.exists }) } : {}),
      ...(!scanSpawn ? { cargoReadTargetRoot: gateTmpRoot({ env: o.env, platform: o.platform, exists: o.exists }) } : {}),
      ...(cargoShim
        ? { env: { ...cargoShim.scanEnv, ...gateLockFileEnv(o.snapshotLock?.lockFile) }, nodeCheckShimContext: { shim: cargoShim.shim, bin: cargoShim.bin, sentinel: cargoShim.sentinel, originalEnv: o.env }, ...(cargoShim.sentinel ? { cargoSentinel: cargoShim.sentinel } : {}), cargoLedger: { dir: cargoShim.ledgerDir } }
        : { env: { ...o.env, ...gateLockFileEnv(o.snapshotLock?.lockFile) } }),
      ...(classAOnly && !fullA ? { exclude: (s) => s.executes === true } : {}),
      quietLane: quietLeaseLane(o, { tag, executor, reason: `rightkit-gate-quiet-tests@${snapshotCommitId ? snapshotCommitId.commit.slice(0, 12) : snapshotBCommit ? snapshotBCommit.commit.slice(0, 12) : text(git("rev-parse", "--short", "HEAD")).trim()}` }),
      requireQuietLease: executor.kind === "broker",
      scanLogDir: (() => {
        try {
          const base = gateRunsRoot({ env: o.env, platform: o.platform });
          const stamp = new Date().toISOString().replace(/[:.]/g, "-");
          return path.join(base, "rightkit-gate-scan-logs", `${path.basename(root)}-${stamp}-${process.pid}`);
        } catch { return null; }
      })(),
      onResult: (row, p) => o.out(`${tag} [${p.done}/${p.total}] ${(row.cached ? (row.status === "pass" ? "cached" : "cached-fail") : row.status).padEnd(11)} ${row.id} (${p.seconds}s)${row.batchedWith ? ` [batch of ${row.batchedWith.units.length}]` : ""}${!row.cached && (row.status === "pass" || row.status === "fail") ? ` ${formatMissTag(row)}` : ""}${brokerTimesText(row)}${row.status === "fail" ? ` :: ${String(row.detail ?? "").slice(0, 300)}` : row.advice ? ` :: ${String(row.advice).slice(0, 300)}` : ""}`),
    };
    const historyByClass = { A: classAHistory, B: classBHistory };
    if (!o.runScans && cache) {
      const missingHistory = stageClasses.filter((cls) => !historyByClass[cls]);
      if (missingHistory.length) { o.err(`${tag} RK_CACHE_DIVERGENCE: cache forecast history unavailable for class ${missingHistory.join(", ")}; restore its verified history or select a new store for a declared cold run`); return 1; }
    }
    let scanResult;
    const decisionFiles = {};
    const activeHistories = stageClasses.filter((cls) => historyByClass[cls]);
    if (activeHistories.length) {
      try {
        for (const cls of activeHistories) {
          const history = historyByClass[cls];
          const stage = cls === "B" ? "class-b" : "class-a";
          const decisionFile = path.join(gateRunsRoot({ env: o.env, platform: o.platform }), `rightkit-${stage}-decisions`, randomUUID() + ".json");
          decisionFiles[cls] = decisionFile;
          const evidence = { stage, host: os.hostname(), commit: snapshotBCommit?.commit ?? snapshotCommitId?.commit ?? hostedCommitA?.commit ?? null, tree: snapshotBCommit?.tree ?? liveSnapshot, baseline: history.file };
          const forecasts = {};
          scanOptions[`class${cls}CacheForecast`] = (rows, { phase } = {}) => {
            const forecast = history.forecast(rows, { commit: evidence.commit, platform: o.platform });
            if (phase) forecasts[phase] = forecast;
            writeFileAtomic(decisionFile, JSON.stringify({ ...evidence, phase: "forecast", forecast, ...(phase ? { forecasts } : {}) }), { mode: 0o600 });
            return forecast;
          };
        }
        if (historyByClass.B) scanOptions.onClassBStored = ({ decision, entry }) => historyByClass.B.record({ fingerprints: decision.fingerprints, retained: [entry], mismatches: [] });
        if (historyByClass.A) scanOptions.onClassAStored = ({ decision, entry }) => historyByClass.A.record({ fingerprints: decision.fingerprints, retained: [entry], mismatches: [] });
        scanResult = await runScans(plan, scanOptions);
        let blocked = false;
        for (const cls of activeHistories) {
          const history = historyByClass[cls];
          const stage = cls === "B" ? "class-b" : "class-a";
          const decisionFile = decisionFiles[cls];
          const decision = scanResult[`class${cls}CacheDecision`];
          if (!decision) throw new Error(`Class ${cls} scanner returned no forecast decision`);
          const evidence = { stage, host: os.hostname(), commit: snapshotBCommit?.commit ?? snapshotCommitId?.commit ?? hostedCommitA?.commit ?? null, tree: snapshotBCommit?.tree ?? liveSnapshot, baseline: history.file };
          writeFileAtomic(decisionFile, JSON.stringify({ ...evidence, ...decision, phase: "observed" }), { mode: 0o600 });
          if (decision.mismatches.length) {
            blocked = true;
            for (const row of decision.mismatches) o.err(`${tag} RK_CACHE_DIVERGENCE ${JSON.stringify(row)}`);
            o.err(`${tag} BLOCKED: ${decision.dispatchedRows.length} row dispatches. Evidence: ${decisionFile}`);
          } else o.out(`${tag} Class ${cls} cache decision: ${decisionFile}`);
        }
        if (blocked) return 1;
      } catch (error) { o.err(`${tag} RK_CACHE_DIVERGENCE: ${error.message}`); return 1; }
    } else scanResult = await (o.runScans ?? runScans)(plan, scanOptions);
    if (nodeCheckRejects.size) o.out(`${tag} node-check cache misses: ${[...nodeCheckRejects].sort(([a], [b]) => a.localeCompare(b)).map(([reason, count]) => `${reason}=${count}`).join(", ")}`);
    if (snapFullA && o.env.RIGHTKIT_PREPARATION_DIAGNOSTIC_DIR && nodeCheckDiagnosticId) o.out(`${tag} node-check diagnostic row: ${nodeCheckDiagnosticState}`);
    if (unionContext) {
      const scanById = new Map(plan.scans.map((scan) => [scan.id, scan]));
      unionContext.rows = scanResult.scans.filter((row) => row.class === "B").map((row) => {
        const scan = scanById.get(row.id);
        const command = scan?.tool ? [scan.tool, ...(scan.args ?? [])].join(" ") : null;
        return { id: row.id, status: row.status, ...(command ? { command } : {}), ...(row.batchCommand ? { batchCommand: row.batchCommand } : {}), ...(row.batchedWith ? { batchedWith: row.batchedWith } : {}), ...(row.batchFailure ? { batchFailure: row.batchFailure } : {}), ...(row.batchAttempts ? { batchAttempts: row.batchAttempts } : {}), ...(row.individualStatus ? { individualStatus: row.individualStatus, ...(row.individualCode ? { individualCode: row.individualCode } : {}) } : {}), ...(row.authenticatedFailure ? { authenticatedFailure: row.authenticatedFailure } : {}), ...(row.snapshotEvidence ? { snapshotEvidence: row.snapshotEvidence } : {}), ...(row.testRun ? { testRun: row.testRun } : {}), ...(row.results ? { results: row.results } : {}), ...(unionContext.owner?.has(row.id) ? { publisherUnit: unionContext.owner.get(row.id) } : { sharedOrigin: true }) };
      });
    }
    if (unionContext?.publisher) {
      const rowById = new Map(scanResult.scans.map((row) => [row.id, row]));
      const { scoped, dependencies, blocked, scanOf, providerOf, verify } = unionContext.publisher;
      unionContext.coverage = await judgeUnitList({ entries: scoped, dependencies, blocked, scanOf, providerOf, rowOf: (id) => rowById.get(id), verify });
    }
    if (unionContext) unionContext.sharedClean = unionContext.rows.filter((row) => row.sharedOrigin).every((row) => row.status === "pass");
    directTiming.cargoEnd = Date.now();
    const freshness = null;
    directTiming.diagnostics = Date.now() - directTiming.cargoEnd;
    if (ac.signal.aborted) {
      const notRun = scanResult.scans.filter((r) => r.status !== "pass" && r.status !== "fail").map((r) => r.id);
      o.err(`${tag} CANCELLED (${signalCode || "aborted"}); ${notRun.length} scan(s) not run:`);
      for (const id of notRun) o.err(`  - ${id}`);
      for (const line of scanFailures(scanResult).filter((l) => !/\(not run\)/.test(l))) o.err(`  - ${line}`);
      return signalCode || 130;
    }
    const failures = scanFailures(scanResult);
    const deferrals = scanDeferrals(scanResult);
    for (const line of deferrals) failures.push(`DEFERRED ${line}`);
    for (const note of scanResult.notes) o.out(`${tag} ${note}`);
    if (o.onJourneyBinaries) {
      const planned = plan.scans.filter((x) => x.e2e === true).map((x) => x.id);
      const rows = new Map((scanResult.scans ?? []).map((r) => [r.id, r]));
      const binaries = planned.flatMap((id) => rows.get(id)?.executableProof?.binaries ?? []).filter((x) => typeof x?.executable === "string");
      o.onJourneyBinaries({ planned, binaries });
    }
    try {
      const report = buildCoverageReport({ plan, scanResult, keys: scanKeys, keyErrors, cacheDisabled, classes: classAOnly ? ["A"] : classAEarlier ? ["B"] : ["A", "B"], commit: snapshotBCommit?.commit ?? snapshotCommitId?.commit ?? hostedCommitA?.commit ?? null, startedAt: new Date(directTiming.cargoStart).toISOString(), endedAt: new Date(directTiming.cargoEnd).toISOString() });
      o.onLimitedEvidence?.(limitedEvidenceOf(report));
      const base = gateRunsRoot({ env: o.env, platform: o.platform });
      const file = (o.writeCoverage ?? writeCoverageReport)({ dir: path.join(base, "rightkit-gate-coverage"), name: `${path.basename(root)}-${new Date().toISOString().replace(/[:.]/g, "-")}-${process.pid}`, report });
      const otherPass = (report.scans ?? []).filter((s) => s.coverage === "skipped" && /is not part of this pass/.test(String(s.reason ?? ""))).length;
      o.out(`${tag} coverage report ${file}: ${report.totals.planned - otherPass} scan(s) in this pass (class ${classAOnly ? "A" : classAEarlier ? "B" : "A+B"}), ${report.totals.hit} hit, ${report.totals.ran} ran, ${report.totals.skipped - otherPass} skipped; ${otherPass} belong to the other pass; scans took ${seconds(directTiming.cargoEnd - directTiming.cargoStart)}`);
    } catch (error) { o.out(`${tag} note: the coverage report could not be written (${error.message})`); }
    const recordedHistories = new Set();
    const recordHistory = () => {
      for (const cls of activeHistories) {
        if (recordedHistories.has(cls)) continue;
        try { historyByClass[cls].record(scanResult[`class${cls}CacheDecision`]); recordedHistories.add(cls); }
        catch (error) { o.err(`${tag} BLOCKED: cannot record verified Class ${cls} cache outcomes: ${error.message}`); return false; }
      }
      return true;
    };
    const judgedBinding = async () => {
      if (hostedFullA) {
        try { await verifyCommittedCheckout({ git, root, ...hostedCommitA, when: "after class A" }); }
        catch (error) { return { prefix: "RK_CHECK_ERROR", exit: 2, problem: `${error.message}; the verdict covers no known bytes` }; }
      }
      if (liveFullA) {
        let digestNow = null;
        try { digestNow = liveTree().digest; } catch { digestNow = null; }
        if (digestNow !== liveSnapshot) return { prefix: "BLOCKED", exit: 1, problem: "the working tree changed while class A ran; the verdict does not cover the current bytes. Run again." };
      }
      if (snapFullA) {
        try { (await import("../snapshot-check.mjs")).verifySnapshotDir({ checkout: fs.realpathSync.native(root), dir: snapshotA, ...snapshotCommitId, when: "after class A", ...(Array.isArray(o.snapshotLedger) && o.snapshotLedger.length ? { ledger: o.snapshotLedger } : o.snapshotLock?.coHeld ? { admitNew: true } : {}) }); }
        catch (error) { return { prefix: "RK_CHECK_ERROR", exit: 2, problem: `${error.message}; the verdict covers no known bytes` }; }
      }
      if (!live) return { env: null, notes: [] };
      let envDigest; let envNoCaches;
      try { envDigest = classAEnvironmentDigest({ root: liveBase, gatePackage: o.gatePackage, files: live.files, spawn: o.spawn }); envNoCaches = envDigest; }
      catch (error) { return { prefix: "BLOCKED", exit: 1, problem: error.message }; }
      const notes = [];
      if (cachesAtStart !== null) {
        let drift;
        try { drift = toolCacheDrift(cachesAtStart, toolCacheManifest({ root: liveBase, files: live.files })); } catch (error) { return { prefix: "BLOCKED", exit: 1, problem: error.message }; }
        if (drift.changed.length) return { prefix: "BLOCKED", exit: 1, problem: `${drift.changed.length} tool cache file(s) that existed when class A started changed or vanished while it ran, so the checks may have read bytes the verdict cannot name: ${drift.changed.slice(0, 5).join(", ")}${drift.changed.length > 5 ? ", …" : ""}. Run again.` };
        if (drift.added.length) notes.push(`note: ${drift.added.length} tool cache file(s) appeared while class A ran (by it or another process), bound in env as they stand: ${drift.added.slice(0, 5).join(", ")}${drift.added.length > 5 ? ", …" : ""}`);
      }
      if (envAtStart !== null && envNoCaches !== envAtStart) return { prefix: "BLOCKED", exit: 1, problem: "the class A environment (gate, tools or installed dependencies) changed while class A ran; the verdict does not cover it. Run again." };
      return { env: envDigest, notes };
    };
    if (snapshotB) {
      directTiming.afterStart = Date.now();
      try {
        const verified = (await import("../snapshot-check.mjs")).verifySnapshotDir({ checkout: fs.realpathSync.native(root), dir: snapshotB, ...snapshotBCommit, when: "after the compile", ...(o.snapshotLedger ? { ledger: o.snapshotLedger, admitNew: true } : {}) });
        if (o.snapshotLedger) o.onCompileLedger?.(Array.isArray(verified?.ledger) ? verified.ledger : null);
      }
      catch (error) { o.err(`${tag} RK_CHECK_ERROR: ${error.message}; the compile covers no known bytes`); return 2; }
      directTiming.afterEnd = Date.now();
      o.out(`${tag} snapshot ${snapshotB} is still tree ${snapshotBCommit.tree} after the compile`);
      const unitByName = new Map(rust.units.map((u) => [u.name, u]));
      const known = new Set(unitByName.keys());
      const builtBins = builtBinsOfRun({
        rows: scanResult.scans,
        unitOf: (r) => unitByName.get(rustUnitOfScanId(r.id, known)),
        placeOf: (r) => { const unit = unitByName.get(rustUnitOfScanId(r.id, known)); return snapshotBroker ? { dir: r.snapshotEvidence?.outputDir, profile: r.snapshotEvidence?.targetTriple ? `${r.snapshotEvidence.targetTriple}/release` : null } : { dir: targetDirs?.[unit?.cargoDir ?? "."], profile: `${hostTarget()}/release` }; },
        keyOf: (r) => { const full = scanKeys.get(r.id); return typeof full === "string" && full ? createHash("sha256").update(`built-bins/1\n${full}`).digest("hex") : null; },
        store: cache,
        note: (text) => o.out(`${tag} built programs: ${text}`),
      });
      const outputWorkspaces = (snapshotBroker ? scanResult.scans.map((r) => r.snapshotEvidence?.outputDir) : Object.values(targetDirs ?? {})).filter(Boolean).map((dir) => [dir]);
      const ranByCargoDir = snapshotBroker ? scanResult.scans.flatMap((r) => { const unit = unitByName.get(rustUnitOfScanId(r.id, known)); const dir = r.snapshotEvidence?.outputDir; return typeof unit?.cargoDir === "string" && typeof dir === "string" && dir ? [[unit.cargoDir, dir]] : []; }) : [];
      const ranDirs = new Set(ranByCargoDir.map(([cargoDir]) => cargoDir));
      const cachedByCargoDir = snapshotBroker ? scanResult.scans.flatMap((r) => { const unit = unitByName.get(rustUnitOfScanId(r.id, known)); const dir = r.cachedOutputDir; return r.cached === true && typeof unit?.cargoDir === "string" && !ranDirs.has(unit.cargoDir) && typeof dir === "string" && dir && fs.existsSync(dir) ? [[unit.cargoDir, dir]] : []; }) : [];
      const outputsByCargoDir = [...ranByCargoDir, ...cachedByCargoDir];
      o.onCompileOutputs?.(outputWorkspaces.map(([dir]) => dir), builtBins, outputsByCargoDir);
      o.out(`${tag} class B keying: ${ROW_DIGEST_STATS.misses} row digest(s) computed in ${(ROW_DIGEST_STATS.ms / 1000).toFixed(1)} s, ${ROW_DIGEST_STATS.hits} reused`);
      if (snapshotBroker) o.out(`${tag} broker compile: ${new Set(scanResult.scans.map((r) => r.snapshotEvidence?.requestId).filter(Boolean)).size} carried request(s) with verified signed receipts (${scanResult.scans.filter((r) => r.snapshotEvidence).length} scan row(s)); no direct receipt on a broker host`);
      else {
        const requestId = randomUUID();
        const exitCode = failures.length ? 1 : 0;
        const diagnosticsDir = (() => {
          try { return path.join(gateRunsRoot({ env: o.env, platform: o.platform }), "rightkit-gate-direct-diagnostics"); } catch { return path.join(os.tmpdir(), "rightkit-gate-direct-diagnostics"); }
        })();
        let directReceipt;
        try {
          const wrote = Date.now();
          const diagnosticsPath = writeDirectDiagnostics({ dir: diagnosticsDir, requestId, commit: { sha: snapshotBCommit.commit, tree: snapshotBCommit.tree }, exit: exitCode, scans: scanResult.scans, failures, deferrals, notes: [...scanResult.notes, ...directDeclaredNotes], freshness });
          directReceipt = buildDirectReceipt({
            requestId, issuedAt: new Date().toISOString(), commit: { sha: snapshotBCommit.commit, tree: snapshotBCommit.tree },
            snapshotPath: snapshotB, treeAtStart: snapshotBCommit.tree, treeAtExit: snapshotBCommit.tree, ownershipHandle: o.snapshotLock?.token ?? null,
            declaredInputDigests: directDeclared, verdict: directVerdict({ scans: scanResult.scans, failures, deferrals }), freshness,
            timingsMs: { bind: directTiming.bindEnd - directTiming.bindStart, cargo: directTiming.cargoEnd - directTiming.cargoStart, afterExitBind: directTiming.afterEnd - directTiming.afterStart, diagnostics: directTiming.diagnostics + (Date.now() - wrote) },
            exit: exitCode, diagnosticsPath, outputDirs: targetDirs ?? {}, outputResolution,
            cargoWrapper: cargoShim ? { identity: cargoShim.identity, workspaces: cargoShim.workspaces } : null,
          });
        } catch (error) { o.err(`${tag} BLOCKED: RK_DIRECT_RECEIPT: the direct receipt cannot be written (${error.message}); the compile's evidence is incomplete`); return 1; }
        const receiptProblems = verifyDirectReceipt(directReceipt);
        if (receiptProblems.length) { o.err(`${tag} BLOCKED: RK_DIRECT_RECEIPT: the direct receipt does not verify: ${receiptProblems.join("; ")}`); return 1; }
        o.onDirectReceipt?.(directReceipt);
        o.out(`${tag} direct receipt ${JSON.stringify(directReceipt)}`);
      }
      if (classBHistory && !recordHistory()) return 1;
    }
    if (unionContext) unionContext.completed = true;
    if (failures.length) {
      o.err(`${tag} BLOCKED (${failures.length})`);
      for (const f of failures) o.err(`  - ${f}`);
      if (boundFullA) {
        const binding = await judgedBinding();
        if (binding.problem) {
          o.err(`${tag} ${binding.prefix}: ${binding.problem} No deterministic verdict is named.`);
          if (binding.exit === 2) return 2;
        } else {
          for (const n of binding.notes) o.out(`${tag} ${n}`);
          if (!recordHistory()) return 1;
          const marker = (await import("../snapshot-check.mjs")).deterministicMarker(scanResult, plan.scopeDigest ? createHash("sha256").update(`${binding.env}:${plan.scopeDigest}:${plan.scanSetDigest}`).digest("hex") : binding.env);
          if (marker) o.out(marker);
        }
      }
      o.err(classAOnly ? "Class A is red: nothing compiles until it is green." : "Fix and push again. Never bypass with --no-verify.");
      return 1;
    }
    if (fullA) {
      const binding = await judgedBinding();
      if (binding.problem) { o.err(`${tag} ${binding.prefix}: ${binding.problem}`); return binding.exit; }
      for (const n of binding.notes) o.out(`${tag} ${n}`);
      if (live) {
        const trackedList = snapFullA || hostedFullA ? null : git("ls-files", "-z", "--cached");
        if (trackedList && failed(trackedList)) { o.err(`${tag} BLOCKED: cannot list tracked files to name the checked bytes`); return 1; }
        const tracked = new Set(snapFullA || hostedFullA ? live.files : text(trackedList).split("\0").filter(Boolean).map(posix));
        o.out(`${tag} class A bytes tracked=${live.digestOf(live.files.filter((f) => tracked.has(f)))} all=${live.digest}${envStartWithCaches ? ` env-at-start=${envStartWithCaches}` : ""} env=${plan.scopeDigest ? createHash("sha256").update(`${binding.env}:${plan.scopeDigest}:${plan.scanSetDigest}`).digest("hex") : binding.env}${plan.scopeDigest ? ` scope=${plan.scopeDigest} scans=${plan.scanSetDigest}` : ""}`);
      }
      if (snapshotA && snapshotCommitId && o.env.RIGHTKIT_PREPARATION_DIAGNOSTIC_DIR) {
        try { await (await import("../snapshot-dependency-reuse.mjs")).capturePostClassADiagnostics({ checkout: root, snapshot: snapshotA, commit: snapshotCommitId.commit, roots: installRoots, diagnosticDir: o.env.RIGHTKIT_PREPARATION_DIAGNOSTIC_DIR }); }
        catch {  }
      }
      if (!recordHistory()) return 1;
      o.out(`${tag} class A ${plan.scopeDigest ? "scoped" : "full"} pass: ${scanResult.scans.length} deterministic check(s), the ones that execute repository code included, over ${changed.length} file(s) of ${base}`);
      return 0;
    }
    if (classAOnly) {
      const notRun = plan.scans.filter((s) => s.class === "A" && s.executes === true).map((s) => s.id);
      if (notRun.length) o.out(`${tag} class A partial: ${notRun.length} check(s) that execute repository code (tests, typecheck, lint, generated docs) run in the full gate, not in check: ${notRun.slice(0, 8).join(", ")}${notRun.length > 8 ? ", …" : ""}`);
      if (!recordHistory()) return 1;
      o.out(`${tag} class A content pass: ${scanResult.scans.length} deterministic scan(s) over ${changed.length} file(s) of ${base}`);
      if (notRun.length) o.out(`${tag} PARTIAL: ${notRun.length} executing check(s) did not run; run it with --full-a, or run the stage with --to`);
      return 0;
    }
    if (!recordHistory()) return 1;
    o.out(`${tag} pass (${changed.length} changed file(s) vs ${base}); ${deferrals.length} scan(s) deferred, not passed${scanResult.cacheHits.length ? `; ${scanResult.cacheHits.length} reused from the result cache` : ""}`);
    return 0;
  } finally {
    for (const [sig, handler] of signals) process.off(sig, handler);
    cleanup();
  }
}

const SNAPSHOT_ABSOLUTE_ENV = ["CARGO_HOME", "RUSTUP_HOME", "SCCACHE_DIR", "TMPDIR", "TMP", "TEMP"];

export async function productionEntryDeps() {
  return {};
}

const invokedDirectly = (() => {
  try { return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; }
})();
export const callingGatePath = () => fs.realpathSync(fileURLToPath(import.meta.url));
if (invokedDirectly) {
  installSpawnLedger();
  {
    const treeLists = (() => { try { return path.join(gateRunsRoot({ env: process.env, platform: process.platform }), "tree-lists"); } catch { return null; } })();
    installProbeMemo({ storeDir: treeLists });
    setTreeListingStore(treeLists ? contentStore(path.join(treeLists, "sealed")) : null);
  }
  process.once("exit", () => { const c = SNAPSHOT_PROOF_COUNTS; if (c.treeHashes + c.verifyWalks + c.residentProofs > 0) { try { process.stdout.write(`${stampChildLines ? `${new Date().toISOString()} ` : ""}rightkit-gate: ${snapshotProofLine(c.changeSource ?? "none")}\n`); } catch {  } } });
  try {
    const runArgv = process.argv.slice(2);
    if (recordsRun(runArgv) && !process.env.RK_GATE_RUN_RECORD) {
      const recordsDir = path.join(gateRunsRoot({ env: process.env, platform: process.platform }), "records");
      for (const dead of closeDeadRuns(recordsDir)) process.stderr.write(`rightkit-gate: an earlier run ended without a verdict: pid ${dead.pid}, started ${dead.startedAt}, in ${dead.cwd}, \`${dead.argv.join(" ")}\`; ${dead.end.reason}; by ${dead.end.by} (${dead.file})\n`);
      const record = openRunRecord({ dir: recordsDir, argv: runArgv });
      process.env.RK_GATE_RUN_RECORD = record.file;
      let endSignal = null; let crash = null;
      for (const name of ["SIGINT", "SIGTERM", "SIGBREAK", "SIGHUP"]) { try { process.prependListener(name, () => { endSignal ??= name; }); } catch {  } }
      const defaultStop = (name) => () => { if (process.listenerCount(name) === 2) { record.end(endOf({ exit: name === "SIGINT" ? 130 : 143, signal: name })); process.exit(name === "SIGINT" ? 130 : 143); } };
      for (const name of ["SIGINT", "SIGTERM", "SIGBREAK", "SIGHUP"]) { try { process.on(name, defaultStop(name)); } catch {  } }
      process.once("uncaughtException", (e) => { crash = e; try { console.error(`rightkit-gate: ${e?.stack ?? e}`); } finally { record.end(endOf({ exit: 2, crash })); process.exit(2); } });
      process.once("exit", (code) => { record.end(endOf({ exit: code, signal: endSignal, crash })); });
    }
  } catch {  }
  process.env.RUSTRIGHT_CALLING_GATE = callingGatePath();
  delete process.env.RIGHTKIT_CALLING_GATE;
  productionEntryDeps().then((deps) => main(process.argv.slice(2), deps)).then((code) => process.exit(code), (e) => { console.error(`rightkit-gate: ${e?.stack ?? e}`); process.exit(2); });
}
