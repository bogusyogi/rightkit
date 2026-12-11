import { gateLockFileEnv } from "./step1c.mjs";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { resolveExecutor as defaultResolveExecutor } from "./gate-executor.mjs";
import { directPlatform, realCargoOf } from "./managed-cargo.mjs";
import { defaultSpawnAsync, sidecarBoundCrate } from "./deterministic-scans.mjs";
import { gateStateDir } from "./gate-stages.mjs";
import { ProvenanceError } from "./receipt-signature.mjs";
import { resolveBrokerClient as defaultResolveBrokerClient } from "./broker-client.mjs";
import { directCargoPath } from "./managed-cargo.mjs";
import { seamEnv, verdictForRun } from "./gate-seam.mjs";

export const ROUTE_RECEIPT_SCHEMA = "rightkit.gate-clippy-route-receipt/1";
export const ROUTE_DIAGNOSTICS_SCHEMA = "rightkit.gate-clippy-route-diagnostics/1";
export const CLIPPY_USAGE = "usage: rightkit-gate clippy [<cargo clippy args>]   (HEAD's commit; the arguments are cargo's, verbatim; the gate adds only --message-format=json, --keep-going and --locked)";
export const ROUTE_CODES = Object.freeze({
  notClippy: "RK_CLIPPY_NOT_CLIPPY", messageFormat: "RK_CLIPPY_MESSAGE_FORMAT", targetDir: "RK_CLIPPY_TARGET_DIR", config: "RK_CLIPPY_CONFIG", toolchain: "RK_CLIPPY_TOOLCHAIN_OVERRIDE",
  fix: "RK_CLIPPY_FIX", unstable: "RK_CLIPPY_UNSTABLE", chdir: "RK_CLIPPY_CHDIR", manifestAbsolute: "RK_CLIPPY_MANIFEST_ABSOLUTE", manifestEscapes: "RK_CLIPPY_MANIFEST_ESCAPES",
  outputInSnapshot: "RK_CLIPPY_OUTPUT_IN_SNAPSHOT", brokerUnavailable: "RK_CLIPPY_BROKER_UNAVAILABLE", hostUnsupported: "RK_CLIPPY_HOST_UNSUPPORTED",
  sidecarBound: "RK_CLIPPY_SIDECAR_BOUND", receiptEvidence: "RK_CLIPPY_RECEIPT_EVIDENCE", toolchainUnreadable: "RK_CLIPPY_TOOLCHAIN_UNREADABLE",
});

const sha256 = (v) => crypto.createHash("sha256").update(v).digest("hex");
const refuse = (code, message) => { throw new ProvenanceError(code, message); };
const isRecord = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const isU64 = (v) => Number.isSafeInteger(v) && v >= 0;
const isToolchainUnknown = (v) => v !== null && typeof v === "object" && !Array.isArray(v) && Object.keys(v).length === 2 && v.state === "UNKNOWN" && typeof v.reason === "string" && v.reason !== "";

const STAGE_EVIDENCE_SCHEMA = "rustright.stage-evidence/1";

function verifyAttributionDetail(receipt, bytes) {
  const compact = receipt?.attribution;
  if (!isRecord(compact)) refuse("evidence", "the receipt carries no attribution");
  const descriptor = compact.detail;
  if (!isRecord(descriptor) || typeof descriptor.sha256 !== "string" || typeof descriptor.path !== "string") refuse("detail", "the attribution names no evidence file");
  if (sha256(bytes) !== descriptor.sha256) refuse("detail", "the evidence file is not the one the receipt signed");
  let document;
  try { document = JSON.parse(Buffer.from(bytes).toString("utf8")); } catch { refuse("malformed", "the evidence file is not JSON"); }
  if (!isRecord(document) || document.schema !== STAGE_EVIDENCE_SCHEMA) refuse("schema", "unknown stage evidence schema");
  if (typeof document.id !== "string" || document.id !== receipt.id) refuse("job", "the evidence file is for another request");
  if (typeof document.toolchain !== "string" || document.toolchain !== receipt.toolchain) refuse("evidence", "the evidence file names another toolchain than the receipt");
  const attribution = document.attribution;
  if (!isRecord(attribution) || attribution.available !== true) refuse("evidence", "the evidence file holds no available attribution");
  if (!isU64(attribution.truncated)) refuse("evidence", "the evidence file does not say whether the attribution is complete");
  if (attribution.truncated !== 0 || compact.truncated !== 0) refuse("truncated", "the attribution is truncated or its completeness is not stated");
  const rows = attribution.units;
  if (!Array.isArray(rows)) refuse("evidence", "the evidence file holds no unit rows");
  const packages = new Set(); let errors = 0; let warnings = 0; let other = 0; let fresh = 0; let failedUnits = 0;
  for (const row of rows) {
    const text = (name) => (isRecord(row) && typeof row[name] === "string" && row[name] !== "" ? row[name] : null);
    const count = (name) => (isRecord(row) && isU64(row[name]) ? row[name] : null);
    const [pkg, target, kind, e, w] = [text("package"), text("target"), text("kind"), count("errors"), count("warnings")];
    if (pkg === null || target === null || kind === null || e === null || w === null) refuse("evidence", "a unit row lacks its package, target, kind, errors or warnings");
    packages.add(pkg); errors += e; warnings += w; other += count("otherMessages") ?? 0; fresh += row.fresh === true ? 1 : 0; failedUnits += e > 0 ? 1 : 0;
  }
  const derived = { units: rows.length, packages: packages.size, errors, warnings, otherMessages: other, freshUnits: fresh };
  for (const [name, value] of Object.entries(derived)) if (compact[name] !== value) refuse("evidence", `the receipt's compact attribution ${name} disagrees with the evidence file's rows`);
  return { rows, failedUnits };
}

const posix = (p) => String(p).replaceAll("\\", "/");
const text = (r) => String(r?.stdout ?? "");
const failed = (r) => !r || Boolean(r.error) || r.status !== 0;
const why = (r) => String(r?.error?.message ?? r?.stderr ?? "").trim().split(/\r?\n/).slice(-3).join(" | ");
const inside = (child, parent) => { const rel = path.relative(parent, child); return rel === "" || (!!rel && !rel.startsWith("..") && !path.isAbsolute(rel)); };

const LONG_WITH_VALUE = new Set(["--package", "--exclude", "--jobs", "--bin", "--example", "--test", "--bench", "--features", "--profile", "--target", "--manifest-path", "--color", "--lockfile-path", "--artifact-dir", "--out-dir", "--build-dir"]);
const SHORT_WITH_VALUE = new Set(["p", "j", "F"]);
const REFUSED = new Map([
  ["--message-format", [ROUTE_CODES.messageFormat, "the gate requests --message-format=json itself, exactly once; a request that carries its own is refused, never rewritten"]],
  ["--target-dir", [ROUTE_CODES.targetDir, "the gate passes no output path of its own: outputs go to the checkout's existing target directory (GATE-CONTRACT §1 output directory & cache)"]],
  ["--config", [ROUTE_CODES.config, "a cargo configuration override can move tools, outputs or flags the gate pins"]],
  ["--fix", [ROUTE_CODES.fix, "the route reports diagnostics only; the snapshot is never written"]],
  ["--allow-dirty", [ROUTE_CODES.fix, "the route reports diagnostics only; the snapshot is never written"]],
]);
const refusal = (code, message) => ({ refusal: { code, message } });
const absolutePath = (p) => path.posix.isAbsolute(p) || path.win32.isAbsolute(p) || /^[A-Za-z]:/.test(p);

export function parseClippyArgv(args) {
  const request = [...args];
  const sep = request.indexOf("--");
  const before = sep < 0 ? request : request.slice(0, sep);
  const after = sep < 0 ? [] : request.slice(sep);
  let keepGoing = false; let lockLike = false; let help = false; let manifestPath = null;
  for (let i = 0; i < before.length; i += 1) {
    const w = before[i];
    if (w.startsWith("+")) return refusal(ROUTE_CODES.toolchain, `${w}: the toolchain is pinned by the gate (BROKER-CONTRACT B5), never chosen by the request`);
    if (!w.startsWith("-") || w === "-") return refusal(ROUTE_CODES.notClippy, `${JSON.stringify(w)} is not an option of \`cargo clippy\`: the route runs Clippy only (a subcommand such as build, check, test or fmt is refused)`);
    if (w.startsWith("--")) {
      const eq = w.indexOf("=");
      const name = eq < 0 ? w : w.slice(0, eq);
      const refused = REFUSED.get(name);
      if (refused) return refusal(refused[0], `${name}: ${refused[1]}`);
      if (name === "--help" || name === "--version") help = true;
      else if (name === "--keep-going") keepGoing = true;
      else if (name === "--locked" || name === "--frozen" || name === "--offline") lockLike = true;
      if (LONG_WITH_VALUE.has(name)) {
        const value = eq >= 0 ? w.slice(eq + 1) : (before[i + 1] ?? null);
        if (eq < 0) i += 1;
        if (name === "--manifest-path" && value !== null) {
          if (absolutePath(value)) return refusal(ROUTE_CODES.manifestAbsolute, `--manifest-path ${value} is absolute: it would name a file outside the snapshot; give a path relative to the working directory (it resolves inside the snapshot)`);
          manifestPath = value;
        }
      }
      continue;
    }
    for (let j = 1; j < w.length; j += 1) {
      const letter = w[j];
      if (letter === "Z") return refusal(ROUTE_CODES.unstable, `${w}: -Z unstable flags change what cargo does in ways the gate pins`);
      if (letter === "C") return refusal(ROUTE_CODES.chdir, `${w}: -C moves cargo's working directory, which must stay inside the snapshot`);
      if (letter === "h" || letter === "V") help = true;
      if (SHORT_WITH_VALUE.has(letter)) { if (j === w.length - 1) i += 1; break; }
    }
  }
  if (help) return { help: true };
  const additions = []; const transformations = []; const already = [];
  const add = (arg, reason) => { additions.push(arg); transformations.push({ op: "add", arg, reason }); };
  add("--message-format=json", "structured diagnostics: package and target attribution (E15)");
  if (keepGoing) already.push("--keep-going"); else add("--keep-going", "collect every feasible independent diagnostic when a unit fails (E15)");
  if (lockLike) already.push("--locked|--frozen|--offline"); else add("--locked", "the commit-only build: a lockfile rewrite inside the snapshot would surface only as a late tree mismatch (GATE-CONTRACT §1)");
  return { request, before, after, final: [...before, ...additions, ...after], additions, transformations, already, manifestPath };
}

export function packageNameOf(packageId) {
  const id = String(packageId ?? "");
  const hash = id.lastIndexOf("#");
  if (hash >= 0) {
    const fragment = id.slice(hash + 1);
    const at = fragment.indexOf("@");
    if (at >= 0) return fragment.slice(0, at);
    return id.slice(0, hash).replace(/\/+$/, "").split(/[\\/]/).pop() || id;
  }
  return id.split(" ")[0] || id;
}

export function parseCargoMessages(body) {
  const messages = []; let nonJson = 0;
  for (const line of String(body ?? "").split(/\r?\n/)) {
    const t = line.trim();
    if (!t) continue;
    if (t.startsWith("{")) { try { messages.push(JSON.parse(t)); continue; } catch {  } }
    nonJson += 1;
  }
  return { messages, nonJson };
}

const SUMMARY_MESSAGE = /^(aborting due to|could not compile|\d+ warnings? emitted|build failed)/i;
const targetKind = (t) => (Array.isArray(t?.kind) ? t.kind.join(",") : String(t?.kind ?? ""));
const primarySpan = (spans) => (spans ?? []).find((s) => s.is_primary) ?? spans?.[0] ?? null;

export function summarizeMessages(messages) {
  const units = new Map(); const diagnostics = []; const artifacts = []; let buildFinished = null;
  const unitOf = (m) => {
    const packageId = String(m.package_id ?? "unknown");
    const key = `${packageNameOf(packageId)}\0${m.target?.name ?? "unknown"}\0${targetKind(m.target)}`;
    if (!units.has(key)) units.set(key, { package: packageNameOf(packageId), packageId, target: m.target?.name ?? "unknown", kind: targetKind(m.target), errors: 0, warnings: 0, artifact: false, fresh: null });
    return units.get(key);
  };
  for (const m of messages) {
    if (m.reason === "build-finished") buildFinished = { success: m.success === true };
    else if (m.reason === "compiler-artifact") {
      const u = unitOf(m); u.artifact = true; u.fresh = m.fresh === true;
      artifacts.push({ package: u.package, packageId: u.packageId, target: u.target, kind: u.kind, test: m.profile?.test === true, features: [...(m.features ?? [])].sort(), fresh: m.fresh === true });
    } else if (m.reason === "compiler-message") {
      const u = unitOf(m); const msg = m.message ?? {};
      const level = String(msg.level ?? "");
      if (SUMMARY_MESSAGE.test(String(msg.message ?? ""))) continue;
      if (level === "error" || level === "error: internal compiler error") u.errors += 1;
      else if (level === "warning") u.warnings += 1;
      else continue;
      const span = primarySpan(msg.spans);
      diagnostics.push({ package: u.package, packageId: u.packageId, target: u.target, kind: u.kind, level, code: msg.code?.code ?? null, message: String(msg.message ?? ""), span: span ? { file: span.file_name, line: span.line_start, column: span.column_start, lineEnd: span.line_end, columnEnd: span.column_end } : null, rendered: String(msg.rendered ?? "") });
    }
  }
  return { units: [...units.values()], diagnostics, artifacts, buildFinished };
}

export function failedPackagesFromStderr(stderr) {
  const names = new Set();
  for (const m of String(stderr ?? "").matchAll(/could not compile `([^`]+)`/g)) names.add(m[1]);
  for (const m of String(stderr ?? "").matchAll(/failed to run custom build command for `([^`\s]+)/g)) names.add(m[1]);
  return [...names].sort();
}

export function resolveScope({ before, metadata, directory }) {
  const specs = []; const excludes = []; let workspace = false;
  for (let i = 0; i < before.length; i += 1) {
    const w = before[i];
    if (w === "--workspace" || w === "--all") { workspace = true; continue; }
    if (w === "-p" || w === "--package") { specs.push(before[i + 1] ?? ""); i += 1; continue; }
    if (w.startsWith("--package=")) { specs.push(w.slice(10)); continue; }
    if (w === "--exclude") { excludes.push(before[i + 1] ?? ""); i += 1; continue; }
    if (w.startsWith("--exclude=")) { excludes.push(w.slice(10)); continue; }
    if (/^-p./.test(w) && !w.startsWith("--")) specs.push(w.slice(2));
  }
  const packages = metadata?.packages ?? [];
  const byId = new Map(packages.map((p) => [p.id, p]));
  const all = (metadata?.workspace_members ?? []).map((id) => byId.get(id)).filter(Boolean);
  const globOf = (spec) => new RegExp(`^${spec.replace(/[.+^${}()|\\]/g, "\\$&").replace(/\*/g, ".*").replace(/\?/g, ".")}$`);
  const matches = (p, spec) => p.name === spec || `${p.name}@${p.version}` === spec || p.id === spec || (/[*?]/.test(spec) && globOf(spec).test(p.name));
  const unresolved = [];
  let members;
  if (workspace) members = all.filter((p) => !excludes.some((x) => matches(p, x)));
  else if (specs.length) {
    members = [];
    for (const spec of specs) { const hit = all.filter((p) => matches(p, spec)); if (!hit.length) unresolved.push(spec); for (const p of hit) if (!members.includes(p)) members.push(p); }
  } else {
    const here = all.find((p) => path.dirname(p.manifest_path) === directory);
    members = here ? [here] : (metadata?.workspace_default_members ?? metadata?.workspace_members ?? []).map((id) => byId.get(id)).filter(Boolean);
  }
  return { members, all, unresolved };
}

export function summarizeRun({ messages, stderr = "", exit = null, signal = null, startError = null, scope = null }) {
  const run = summarizeMessages(messages);
  const memberNames = scope ? new Set(scope.members.map((p) => p.name)) : null;
  const failedNames = new Set(failedPackagesFromStderr(stderr));
  const units = run.units.filter((u) => !memberNames || memberNames.has(u.package)).map((u) => ({ package: u.package, packageId: u.packageId, target: u.target, kind: u.kind, errors: u.errors, warnings: u.warnings, status: u.errors > 0 ? "failed" : u.artifact ? "clean" : "unbuilt", fresh: u.fresh }));
  for (const u of run.units) if (u.errors > 0) failedNames.add(u.package);
  const success = exit === 0 && !signal && !startError && run.buildFinished?.success === true;
  const blocked = [];
  if (scope && !success && run.buildFinished !== null) {
    const deps = new Map(scope.all.map((p) => [p.name, (p.dependencies ?? []).map((d) => d.name)]));
    const reachable = (name) => { const seen = new Set(); const stack = [...(deps.get(name) ?? [])]; while (stack.length) { const n = stack.pop(); if (seen.has(n) || !deps.has(n)) continue; seen.add(n); stack.push(...deps.get(n)); } return seen; };
    for (const p of scope.members) {
      const mine = units.filter((u) => u.package === p.name);
      if (failedNames.has(p.name) || mine.some((u) => u.status === "failed" || u.status === "clean")) continue;
      const blockedBy = [...reachable(p.name)].filter((n) => failedNames.has(n)).sort();
      blocked.push({ package: p.name, blockedBy, ...(blockedBy.length ? {} : { failedElsewhere: [...failedNames].filter((n) => !memberNames.has(n)).sort() }) });
    }
  }
  const aggregate = success ? "PASSED" : "FAILED";
  const scopeKnown = Boolean(scope) && scope.unresolved.length === 0;
  const complete = success || (blocked.length === 0 && scopeKnown && run.buildFinished !== null && !startError && !signal);
  const completeness = success ? "every requested unit was built"
    : startError ? `not claimed: cargo did not run (${startError})`
      : signal ? `not claimed: cargo was stopped by ${signal}`
        : !scope ? "not claimed: the requested package set could not be read"
          : scope.unresolved.length ? `not claimed: the request names packages the snapshot does not hold (${scope.unresolved.join(", ")})`
            : blocked.length ? `not claimed: ${blocked.length} requested package(s) were blocked by a failed dependency and built nothing`
              : run.buildFinished === null ? "not claimed: cargo reported no build-finished message"
                : "every requested unit ran; some failed";
  return { aggregate, complete, completeness, units, blocked, failedPackages: [...failedNames].sort(), diagnostics: run.diagnostics, artifacts: run.artifacts, buildFinished: run.buildFinished };
}

export function routeFromBrokerReceipt(receipt, detailBytes = null) {
  const problems = [];
  const attribution = receipt?.attribution;
  const toolchain = typeof receipt?.toolchain === "string" && receipt.toolchain.trim() ? receipt.toolchain : null;
  let rows = null; let failedUnits = 0;
  if (!attribution || typeof attribution !== "object") problems.push("the receipt carries no attribution");
  else if (attribution.available !== true) problems.push(`the receipt's attribution is unavailable (${attribution.reason ?? "no reason"})`);
  else if (detailBytes === null || detailBytes === undefined) problems.push("the receipt's attribution is compact counts only and no detail file was supplied: counts alone cannot satisfy attribution");
  else {
    try { ({ rows, failedUnits } = verifyAttributionDetail(receipt, detailBytes)); } catch (e) {
      if (!(e instanceof ProvenanceError)) throw e;
      problems.push(`the receipt's attribution is not verified against its detail rows (${e.code}: ${e.message})`);
    }
  }
  if (toolchain === null) problems.push(isToolchainUnknown(receipt?.toolchain) ? `the broker could not name the toolchain (${receipt.toolchain.reason}; RK_TOOLCHAIN_IDENTITY_UNAVAILABLE): the identity is UNKNOWN, not evidence` : "the receipt carries no toolchain identity");
  const units = rows ? rows.map((u) => ({ package: u.package, packageId: u.packageId ?? null, target: u.target, kind: u.kind ?? "", errors: Number(u.errors ?? 0), warnings: Number(u.warnings ?? 0), status: Number(u.errors ?? 0) > 0 ? "failed" : "clean", fresh: u.fresh ?? null })) : [];
  const exit = receipt?.exit;
  const exitCode = typeof exit === "number" ? exit : typeof exit?.code === "number" ? exit.code : typeof exit?.status === "number" ? exit.status : null;
  if (exitCode === null) problems.push("the receipt carries no exit status");
  const aggregate = problems.length || exitCode !== 0 || failedUnits > 0 ? "FAILED" : "PASSED";
  return { aggregate, code: problems.length ? ROUTE_CODES.receiptEvidence : null, units, failedUnits, problems, toolchain, complete: aggregate === "PASSED" };
}

export function sidecarBoundMembers({ scope, dirOf, exists, readFile }) {
  if (!scope) return [];
  return scope.members.filter((p) => sidecarBoundCrate({ dir: dirOf(p), exists, readFile }).bound).map((p) => p.name).sort();
}

const sidecarRefusal = (tag, bound, where) => `${tag} BLOCKED: ${ROUTE_CODES.sidecarBound}: the requested scope holds sidecar-bound package(s) ${bound.join(", ")} (${where}); they need their sidecars staged before they build, which a commit snapshot cannot do until item 7 row 7.05; the route does not rewrite the request to leave them out; nothing compiled`;

const BLOCKED = 1; const REFUSED_EXIT = 2;
const resultLine = (o, tag, value) => o.out(`${tag} clippy route result ${JSON.stringify(value)}`);

export async function clippyCommand(o, args, deps = {}) {
  const tag = "rightkit-gate:";
  const parsed = parseClippyArgv(args);
  if (parsed.help) { o.out(CLIPPY_USAGE); return 0; }
  if (parsed.refusal) { o.err(`${tag} ${parsed.refusal.code}: ${parsed.refusal.message}; nothing ran`); return REFUSED_EXIT; }

  const top = o.spawn("git", ["rev-parse", "--show-toplevel"], { cwd: o.cwd });
  if (failed(top) || !text(top).trim()) { o.err(`${tag} not inside a git repository; nothing ran`); return REFUSED_EXIT; }
  let root; let cwdReal;
  try { root = fs.realpathSync.native(path.resolve(text(top).trim())); cwdReal = fs.realpathSync.native(path.resolve(o.cwd)); } catch (e) { o.err(`${tag} cannot resolve the checkout: ${e.message}; nothing ran`); return REFUSED_EXIT; }
  const relCwd = inside(cwdReal, root) ? posix(path.relative(root, cwdReal)) : "";
  if (parsed.manifestPath !== null) {
    const resolved = path.posix.normalize(path.posix.join(relCwd || ".", posix(parsed.manifestPath)));
    if (resolved === ".." || resolved.startsWith("../")) { o.err(`${tag} ${ROUTE_CODES.manifestEscapes}: --manifest-path ${parsed.manifestPath} resolves outside the checkout's tree, so outside the snapshot; nothing ran`); return REFUSED_EXIT; }
  }

  const which = (cmd) => { const r = o.spawn(o.platform === "win32" ? "where" : "which", [cmd]); return failed(r) ? [] : text(r).split(/\r?\n/).map((l) => l.trim()).filter(Boolean); };
  const executor = (deps.resolveExecutor ?? defaultResolveExecutor)({ env: o.env, platform: o.platform, exists: o.exists, which, readFile: o.readFile });
  if (executor?.env && o.env) Object.assign(o.env, executor.env);
  if (executor?.note) o.out(`${tag} ${executor.note}`);
  if (executor.kind === "refuse") {
    o.err(`${tag} BLOCKED: ${ROUTE_CODES.brokerUnavailable}: ${executor.problem}; the route never compiles around the broker, and no launch was attempted (no class A, no sync, no compile)`);
    resultLine(o, tag, { result: "BLOCKED", code: ROUTE_CODES.brokerUnavailable, launched: false });
    return BLOCKED;
  }
  const brokerHost = executor.kind === "broker";
  let brokerClient = null; let readCargo = "cargo"; let readRustc = "rustc";
  if (brokerHost) {
    const found = executor.route && executor.client ? executor.client : which("rustright").find((c) => path.isAbsolute(c));
    try { brokerClient = found ? (deps.resolveBrokerClient ?? defaultResolveBrokerClient)(found, { platform: o.platform }).file : null; } catch (e) { brokerClient = null; o.err(`${tag} ${e.message}`); }
    if (!brokerClient) { o.err(`${tag} BLOCKED: ${ROUTE_CODES.brokerUnavailable}: no RustRight client by absolute path on this broker host; nothing ran`); resultLine(o, tag, { result: "BLOCKED", code: ROUTE_CODES.brokerUnavailable, launched: false }); return BLOCKED; }
    const direct = (deps.directCargo ?? directToolchainCargo)(o);
    if (!direct) { o.err(`${tag} BLOCKED: no real toolchain cargo for the non-compiling reads on this broker host (GC-A11); nothing ran`); return BLOCKED; }
    readCargo = direct;
    readRustc = path.join(path.dirname(direct), o.platform === "win32" ? "rustc.exe" : "rustc");
    o.out(`${tag} broker host: Clippy is carried by the broker through the seam (client ${brokerClient}); non-compiling reads use ${readCargo}`);
  } else if (!directPlatform(o.platform) || o.env.GITHUB_ACTIONS === "true") {
    o.err(`${tag} BLOCKED: ${ROUTE_CODES.hostUnsupported}: the route builds a gate-owned commit snapshot on a Linux execution host; hosted CI runs Clippy through its own workflow; nothing ran`);
    return BLOCKED;
  }

  const snap = deps.snapshot ?? await import("./snapshot.mjs");
  const sc = deps.snapshotCheck ?? await import("./snapshot-check.mjs");
  let selected; let snapshotsAt; let snapshotDir; let repoKey;
  try {
    selected = snap.resolveCommit(root, "HEAD");
    snapshotsAt = o.snapshotRoot ?? snap.snapshotRoot({ platform: o.platform, env: o.env });
    repoKey = snap.repositoryOf(root).key;
    snapshotDir = path.join(snapshotsAt, repoKey);
  } catch (e) { o.err(`${tag} cannot select HEAD's commit: ${e.message}; nothing ran`); return REFUSED_EXIT; }

  for (const name of ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"]) {
    const v = o.env[name];
    if (typeof v === "string" && v !== "" && inside(path.resolve(cwdReal, v), snapshotDir)) { o.err(`${tag} ${ROUTE_CODES.outputInSnapshot}: ${name}=${v} points into the gate-owned snapshot ${snapshotDir}; outputs go to the checkout's target directory, never under the snapshot; nothing ran`); return REFUSED_EXIT; }
  }
  const relative = (deps.absoluteEnv ?? []).filter((n) => typeof o.env[n] === "string" && o.env[n] !== "" && !path.isAbsolute(o.env[n]));
  if (relative.length) { o.err(`${tag} BLOCKED: ${relative.map((n) => `${n}=${o.env[n]}`).join(", ")} ${relative.length > 1 ? "are" : "is"} relative; a snapshot compile inherits CARGO_HOME, sccache and temp only as absolute paths; nothing ran`); return BLOCKED; }

  const commitExists = (f) => !failed(o.spawn("git", ["cat-file", "-e", `${selected.commit}:${posix(f)}`], { cwd: root }));
  const commitRead = (f) => { const r = o.spawn("git", ["cat-file", "-p", `${selected.commit}:${posix(f)}`], { cwd: root }); if (failed(r)) throw new Error(`cannot read ${f} in ${selected.commit}`); return text(r); };
  const listed = o.spawn("git", ["ls-tree", "-r", "--name-only", selected.commit], { cwd: root });
  const confDirs = failed(listed) ? [""] : [...new Set(text(listed).split(/\r?\n/).filter((f) => /(^|\/)(tauri\.conf\.json5?|Tauri\.toml)$/.test(f)).map((f) => path.posix.dirname(f)).map((d) => (path.posix.basename(d) === "src-tauri" ? path.posix.dirname(d) : d)))];
  const commitDeclaresSidecars = confDirs.some((d) => d === "" || sidecarBoundCrate({ dir: d, exists: commitExists, readFile: commitRead }).bound);
  let preBound = [];
  if (commitDeclaresSidecars) {
    const preMeta = o.spawn(readCargo, ["metadata", "--no-deps", "--offline", "--locked", "--format-version", "1", ...(parsed.manifestPath ? ["--manifest-path", parsed.manifestPath] : [])], { cwd: cwdReal, env: o.env });
    let preScope = null;
    try { if (!failed(preMeta)) preScope = resolveScope({ before: parsed.before, metadata: JSON.parse(text(preMeta)), directory: parsed.manifestPath ? path.dirname(path.resolve(cwdReal, parsed.manifestPath)) : cwdReal }); } catch { preScope = null; }
    preBound = sidecarBoundMembers({ scope: preScope, dirOf: (p) => posix(path.relative(root, path.dirname(p.manifest_path))) || ".", exists: commitExists, readFile: commitRead });
  }
  if (preBound.length) { o.err(sidecarRefusal(tag, preBound, "read from the commit")); resultLine(o, tag, { result: "BLOCKED", code: ROUTE_CODES.sidecarBound, blockedOn: ["item7:7.05"], bound: preBound, launched: false }); return BLOCKED; }

  const timings = {}; const lap = (name, since) => { timings[name] = Date.now() - since; };
  let lock;
  let seamLock = { lock: {}, body: null };
  if (brokerHost) {
    seamLock = deps.seamLockFor ? deps.seamLockFor({ o, root, snapshotsAt, commit: selected.commit, snap, tag }) : { refusal: `${tag} BLOCKED: RK_SEAM: the gate gave the route no seam lock; nothing ran` };
    if (seamLock.refusal) { o.err(seamLock.refusal); return BLOCKED; }
  }
  try {
    lock = await (deps.takeSnapshotLock ?? snap.takeSnapshotLock)({ checkout: root, root: snapshotsAt, ...(brokerHost ? { lock: seamLock.lock } : {}), run: { kind: "clippy", commit: selected.commit } });
  }
  catch (e) { if (e.code !== "busy" && e.code !== "refused") throw e; o.err(`${tag} BLOCKED: ${e.message}; ${e.code === "refused" ? "nothing ran, nothing created" : "nothing ran"}`); return BLOCKED; }
  o.out(`${tag} snapshot lock held ${lock.token}${lock.coHeld ? ` (co-held at ${lock.lockFile})` : lock.reclaimed ? ` (reclaimed from ${lock.reclaimed.from}: ${lock.reclaimed.proof})` : ""}`);
  const lockView = snap.lockView(lock);
  const abort = o.abort ?? new AbortController();
  let shimDir = null; let messagesFile = null; let carriedSettled = true;
  const stopped = []; const onSignal = (sig) => () => { stopped.push(sig); abort.abort(); };
  const handlers = o.abort ? [] : [["SIGINT", onSignal("SIGINT")], ["SIGTERM", onSignal("SIGTERM")]];
  for (const [sig, h] of handlers) process.on(sig, h);
  try {
    let t = Date.now();
    let synced;
    try { synced = (deps.syncSnapshot ?? snap.syncSnapshot)({ checkout: root, rev: selected.commit, root: snapshotsAt, lock: { held: lockView } }); }
    catch (e) { o.err(`${tag} ${e.code === "error" ? "RK_CHECK_ERROR" : "BLOCKED"}: snapshot ${e.message}; nothing ran`); return e.code === "error" ? REFUSED_EXIT : BLOCKED; }
    lap("sync", t);
    o.out(`${tag} snapshot ${synced.path} is commit ${synced.commit} tree ${synced.tree} (written=${synced.written} removed=${synced.removed} unchanged=${synced.unchanged})${synced.coHeld ? " (co-held: verified without mutating)" : ""}`);

    t = Date.now();
    const classA = await (deps.runClassA ?? (() => deps.main(["check", "--commit", synced.commit, "--full-a", "--snapshot", synced.path, "--rule-tier", "release"], { ...(deps.io ?? {}), cwd: root, snapshotLock: lockView })))();
    lap("classA", t);
    if (classA !== 0) { o.err(`${tag} FAILED: class A is red for ${synced.commit.slice(0, 12)}; Clippy was not started`); resultLine(o, tag, { result: "FAILED", reason: "class-a", exit: classA, commit: synced.commit, clippyStarted: false }); return classA === REFUSED_EXIT ? REFUSED_EXIT : BLOCKED; }

    const realCheckout = fs.realpathSync.native(root);
    const realSnapshot = fs.realpathSync.native(synced.path);
    let treeAtStart;
    try {
      const verifiedStart = sc.verifySnapshotDir({ checkout: realCheckout, dir: synced.path, commit: synced.commit, tree: synced.tree, when: "before Clippy", ...(lock.coHeld ? { admitNew: true } : {}) });
      treeAtStart = typeof verifiedStart === "string" ? verifiedStart : verifiedStart.tree;
    }
    catch (e) { o.err(`${tag} RK_CHECK_ERROR: ${e.message}; nothing was compiled`); return REFUSED_EXIT; }

    const snapCwd = relCwd ? path.join(synced.path, ...relCwd.split("/")) : synced.path;
    if (!fs.existsSync(snapCwd)) { o.err(`${tag} BLOCKED: the working directory ${relCwd} is not in commit ${synced.commit.slice(0, 12)}; run from a directory the commit holds; nothing compiled`); return BLOCKED; }
    const realCargo = brokerHost ? null : realCargoOf(which("cargo"));
    if (!brokerHost && !realCargo) { o.err(`${tag} BLOCKED: no cargo on PATH to wrap for the snapshot compile; nothing compiled`); return BLOCKED; }
    const located = o.spawn(readCargo, ["locate-project", "--workspace", "--message-format", "plain", ...(parsed.manifestPath ? ["--manifest-path", parsed.manifestPath] : [])], { cwd: snapCwd, env: o.env });
    if (failed(located) || !path.isAbsolute(text(located).trim())) { o.err(`${tag} BLOCKED: the request's Cargo workspace cannot be resolved in the snapshot (${why(located) || "no manifest"}); nothing compiled`); return BLOCKED; }
    const workspaceDir = fs.realpathSync.native(path.dirname(text(located).trim()));
    if (!inside(workspaceDir, realSnapshot)) { o.err(`${tag} BLOCKED: the Cargo workspace ${workspaceDir} is outside the snapshot; nothing compiled`); return BLOCKED; }
    const cargoDir = posix(path.relative(realSnapshot, workspaceDir)) || ".";
    let outputDir = null; let shim = null; let scanEnv = o.env;
    if (!brokerHost) {
      const checkoutManifest = path.join(root, ...(cargoDir === "." ? [] : cargoDir.split("/")), "Cargo.toml");
      if (!(o.exists ?? fs.existsSync)(checkoutManifest)) { o.err(`${tag} BLOCKED: the checkout has no ${posix(path.relative(root, checkoutManifest))}, so the output directory of workspace ${cargoDir} cannot be resolved; nothing compiled`); return BLOCKED; }
      const metaOut = o.spawn("cargo", ["metadata", "--offline", "--format-version", "1", "--no-deps", "--manifest-path", checkoutManifest], { cwd: path.dirname(checkoutManifest), env: o.env });
      outputDir = null;
      try { outputDir = failed(metaOut) ? null : JSON.parse(text(metaOut)).target_directory; } catch { outputDir = null; }
      if (typeof outputDir !== "string" || !path.isAbsolute(outputDir)) { o.err(`${tag} BLOCKED: cargo metadata in the checkout reported no absolute target_directory for ${cargoDir}${failed(metaOut) ? ` (${why(metaOut)})` : ""}; nothing compiled`); return BLOCKED; }
      outputDir = path.resolve(outputDir);
      if (inside(outputDir, realSnapshot)) { o.err(`${tag} ${ROUTE_CODES.outputInSnapshot}: the resolved output directory ${outputDir} is inside the snapshot; nothing compiled`); return REFUSED_EXIT; }
      o.out(`${tag} output directory for workspace ${cargoDir}: ${outputDir} (the checkout's)`);

      const shimApi = deps.shim ?? await import("./cargo-target-shim.mjs");

      try { shim = shimApi.installCargoShim({ base: os.tmpdir(), snapshotRoot: synced.path, targetDirs: { [cargoDir]: outputDir }, realCargo, platform: o.platform, onDir: (dir) => { shimDir = dir; } }); }
      catch (e) { o.err(`${tag} BLOCKED: the runtime cargo wrapper cannot be installed (${e.message}); nothing compiled`); return BLOCKED; }
      scanEnv = shimApi.shimScanEnv(o.env, shim);
      o.out(`${tag} runtime cargo wrapper ${shim.shim} (identity ${shim.identity.slice(0, 16)}) -> ${realCargo}`);
    }

    const toolchain = toolchainIdentity({ spawn: o.spawn, env: o.env, cwd: snapCwd, cargo: readCargo, rustc: readRustc });
    if (!toolchain) { o.err(`${tag} BLOCKED: ${ROUTE_CODES.toolchainUnreadable}: \`cargo -vV\` or \`rustc -vV\` printed nothing the gate can read; nothing compiled`); return BLOCKED; }

    let scope = null;
    const metaScope = o.spawn(brokerHost ? readCargo : shim.shim, ["metadata", "--no-deps", "--format-version", "1", "--locked", ...(parsed.manifestPath ? ["--manifest-path", parsed.manifestPath] : [])], { cwd: snapCwd, env: scanEnv });
    try { if (!failed(metaScope)) scope = resolveScope({ before: parsed.before, metadata: JSON.parse(text(metaScope)), directory: parsed.manifestPath ? path.dirname(path.resolve(snapCwd, parsed.manifestPath)) : snapCwd }); } catch { scope = null; }

    const bound = sidecarBoundMembers({ scope, dirOf: (p) => path.dirname(p.manifest_path) });
    if (bound.length) { o.err(sidecarRefusal(tag, bound, "found in the snapshot, after the checkout's own metadata showed none")); resultLine(o, tag, { result: "BLOCKED", code: ROUTE_CODES.sidecarBound, blockedOn: ["item7:7.05"], bound, launched: false }); return BLOCKED; }
    const invocations = [];

    let brokerSeam = null;
    if (brokerHost) {
      try {
        const state = JSON.parse(fs.readFileSync(`${path.resolve(synced.path)}.state.json`, "utf8"));
        if (state?.commit !== synced.commit || state?.tree !== synced.tree || typeof state?.repoKey !== "string") throw new Error(`${synced.path}.state.json does not describe commit ${synced.commit} tree ${synced.tree}`);
        const verdictDir = path.join(path.dirname(path.resolve(snapshotsAt)), "class-a-verdicts");
        const admittedDir = parsed.manifestPath !== null ? path.dirname(path.resolve(snapCwd, parsed.manifestPath)) : snapCwd;
        const admitted = posix(path.relative(realSnapshot, fs.realpathSync.native(admittedDir))) || ".";
        const verdict = (deps.verdictForRun ?? verdictForRun)({ seam: { commit: synced.commit, tree: synced.tree, repoKey: state.repoKey, verdictDir, scope: null }, workspace: admitted });
        brokerSeam = { verdict, env: seamEnv({ commit: synced.commit, classA: verdict }) };
      } catch (e) { o.err(`${tag} BLOCKED: RK_SEAM: ${e.message}; nothing compiled`); resultLine(o, tag, { result: "BLOCKED", code: "RK_SEAM", launched: false }); return BLOCKED; }
      o.out(`${tag} seam: class A verdict ${brokerSeam.verdict}`);
    }
    const finalArgv = brokerHost && !parsed.already.includes("--keep-going") ? parsed.final.filter((arg) => arg !== "--keep-going") : parsed.final;
    const transformations = brokerHost ? parsed.transformations.filter((t) => t.arg !== "--keep-going") : parsed.transformations;
    const launchCommand = brokerHost ? brokerClient : shim.shim;
    const launchArgs = brokerHost ? ["cargo", "clippy", ...finalArgv] : ["clippy", ...finalArgv];
    const launchEnv = brokerHost ? { ...o.env, ...brokerSeam.env, ...gateLockFileEnv(lock.lockFile) } : scanEnv;
    if (brokerHost) carriedSettled = false;

    t = Date.now();
    let run = { messages: [], stderr: "", exit: null, signal: null, startError: null };
    const stateDir = path.join(gateStateDir(commonDirOf(o, root)), "clippy-route");
    fs.mkdirSync(stateDir, { recursive: true });
    const requestId = crypto.randomUUID();
    messagesFile = path.join(stateDir, `${requestId}.messages.jsonl`);
    {
      const r = await (deps.runCargo ?? defaultSpawnAsync)(launchCommand, launchArgs, { cwd: snapCwd, env: launchEnv, signal: abort.signal, stdoutFile: messagesFile });
      invocations.push({ role: "requested", argv: ["clippy", ...finalArgv], exit: r.status ?? null });
      let body = "";
      try { body = fs.readFileSync(messagesFile, "utf8"); } catch { body = String(r.stdout ?? ""); }
      run = { messages: parseCargoMessages(body).messages, stderr: String(r.stderr ?? ""), exit: r.status ?? null, signal: stopped[0] ?? null, startError: r.error && !r.cancelled ? r.error.message : null };
    }
    lap("cargo", t);
    if (brokerHost && run.exit !== 0 && run.stderr) for (const l of run.stderr.trimEnd().split(/\r?\n/).slice(-6)) o.err(`${tag} broker: ${l}`);
    if (brokerHost) carriedSettled = run.exit !== null && !run.startError && !stopped.length;
    if (stopped.length) { fs.rmSync(messagesFile, { force: true }); o.err(`${tag} stopped by ${stopped[0]}; no result`); return stopped[0] === "SIGINT" ? 130 : 143; }

    t = Date.now();
    let treeAtExit;
    try {
      const verifiedExit = sc.verifySnapshotDir({ checkout: realCheckout, dir: synced.path, commit: synced.commit, tree: synced.tree, when: "after Clippy", ...(lock.coHeld ? { admitNew: true } : {}) });
      treeAtExit = typeof verifiedExit === "string" ? verifiedExit : verifiedExit.tree;
    }
    catch (e) { fs.rmSync(messagesFile, { force: true }); o.err(`${tag} RK_CHECK_ERROR: ${e.message}; the diagnostics are discarded, they cover no known bytes`); resultLine(o, tag, { result: "FAILED", code: "RK_CHECK_ERROR", discarded: true, commit: synced.commit }); return REFUSED_EXIT; }
    lap("afterExitBind", t);
    if (!lock.held()) { fs.rmSync(messagesFile, { force: true }); o.err(`${tag} RK_CHECK_ERROR: the snapshot lock ${lock.token} is no longer held; the diagnostics are discarded`); return REFUSED_EXIT; }

    t = Date.now();
    const summary = summarizeRun({ ...run, scope });
    const diagnosticsPath = path.join(stateDir, `${requestId}.diagnostics.json`);
    fs.writeFileSync(diagnosticsPath, `${JSON.stringify({ schema: ROUTE_DIAGNOSTICS_SCHEMA, requestId, commit: { sha: synced.commit, tree: synced.tree }, units: summary.units, blocked: summary.blocked, diagnostics: summary.diagnostics }, null, 2)}\n`);
    fs.rmSync(messagesFile, { force: true });
    lap("diagnostics", t);
    const receipt = {
      schema: ROUTE_RECEIPT_SCHEMA, requestId, executor: brokerHost ? "broker" : "direct", issuedAt: new Date().toISOString(),
      commit: { sha: synced.commit, tree: synced.tree },
      snapshot: { path: synced.path, treeAtStart, treeAtExit },
      snapshotLock: { token: lock.token },
      outputDir, outputDirs: brokerHost ? null : { [cargoDir]: outputDir },
      cargoWrapper: brokerHost ? null : { identity: shim.identity, workspaces: shim.workspaces },
      broker: brokerHost ? { client: brokerClient, classAVerdict: brokerSeam.verdict, outputs: "pinned by the broker" } : null,
      toolchain,
      argv: { request: parsed.request, final: finalArgv, transformations, already: parsed.already },
      invocations,
      exit: { status: run.exit, signal: run.signal }, diagnosticsPath, timingsMs: timings,
      result: { aggregate: summary.aggregate, complete: summary.complete, completeness: summary.completeness, units: summary.units, blocked: summary.blocked, failedPackages: summary.failedPackages },
      rebuilt: null,
    };
    const receiptPath = path.join(stateDir, `${requestId}.json`);
    fs.writeFileSync(receiptPath, `${JSON.stringify(receipt, null, 2)}\n`);
    reportRoute(o, tag, receipt, summary, receiptPath);
    return summary.aggregate === "PASSED" ? 0 : BLOCKED;
  } finally {
    for (const [sig, h] of handlers) process.off(sig, h);
    if (shimDir) fs.rmSync(shimDir, { recursive: true, force: true });
    if (carriedSettled) lock();
    else o.err(`${tag} note: the snapshot lock ${lock.token} is kept: the carried Clippy request did not settle, so a broker job may still be finishing; the lock is reclaimed on the broker's proof`);
  }
}

function directToolchainCargo(o) {
  const pk = o.platform === "win32" ? (Object.keys(o.env).find((k) => k.toUpperCase() === "PATH") ?? "Path") : "PATH";
  const d = directCargoPath({ env: { ...o.env, PATH: o.env[pk] }, exists: o.exists ?? fs.existsSync, platform: o.platform, gateWrappers: true });
  const name = o.platform === "win32" ? "cargo.exe" : "cargo";
  for (const dir of String(d.path ?? "").split(o.platform === "win32" ? ";" : ":").filter(Boolean)) { const c = path.join(dir, name); if ((o.exists ?? fs.existsSync)(c)) return c; }
  return null;
}

function commonDirOf(o, root) {
  const r = o.spawn("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"], { cwd: root });
  return failed(r) ? path.join(root, ".git") : text(r).trim();
}

export function toolchainIdentity({ spawn, env, cwd, cargo: cargoBin = "cargo", rustc: rustcBin = "rustc" }) {
  const cargo = spawn(cargoBin, ["-vV"], { cwd, env });
  const rustc = spawn(rustcBin, ["-vV"], { cwd, env });
  if (failed(cargo) || failed(rustc) || !text(cargo).trim() || !text(rustc).trim()) return null;
  return `${env?.RUSTUP_TOOLCHAIN ?? "direct"}|cargo:${sha256(text(cargo).trim())}|rustc:${sha256(text(rustc).trim())}`;
}

const SHOWN_DIAGNOSTICS = 400;
function reportRoute(o, tag, receipt, summary, receiptPath) {
  const shown = summary.diagnostics.slice(0, SHOWN_DIAGNOSTICS);
  for (const d of shown) if (d.rendered) o.err(d.rendered.trimEnd());
  if (summary.diagnostics.length > shown.length) o.err(`${tag} ${summary.diagnostics.length - shown.length} more diagnostic(s) are in ${receipt.diagnosticsPath}`);
  const failedUnits = summary.units.filter((u) => u.status === "failed");
  o.out(`${tag} clippy route ${summary.aggregate} for ${receipt.commit.sha.slice(0, 12)}: ${summary.units.length} unit(s), ${failedUnits.length} failed, ${summary.blocked.length} blocked; ${summary.completeness}`);
  for (const u of failedUnits) o.out(`  failed  ${u.package} (${u.target}${u.kind ? `, ${u.kind}` : ""}): ${u.errors} error(s), ${u.warnings} warning(s)`);
  for (const b of summary.blocked) o.out(`  blocked ${b.package}${b.blockedBy?.length ? `: dependency ${b.blockedBy.join(", ")} failed` : b.reason ? `: ${b.reason}` : ": a dependency failed to build"}`);
  o.out(`${tag} clippy route receipt ${receiptPath}`);
  resultLine(o, tag, { result: summary.aggregate, complete: summary.complete, commit: receipt.commit.sha, failed: failedUnits.length, blocked: summary.blocked.length, receipt: receiptPath });
}
