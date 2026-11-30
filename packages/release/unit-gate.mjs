// RightKit's own units use the same door, but never reuse mutable unit receipts as evidence.
import { createHash, randomBytes } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { locateBrokerClient, spawnBrokerClient } from "./broker-client.mjs";
import { publicationRowProblem } from "./publication-outcomes.mjs";
import { localBuildGranted } from "./execution-policy.mjs";
import { readCargoPackage } from "./crate-graph.mjs";
import { spawnSync as nodeSpawnSync } from "./background-process.mjs";
import { endRun, startRun, unitStagesTo } from "./gate-stages.mjs";
import { RIGHTKIT_REPOSITORY, buildDirectOrigin, directStageEvidence, verifyDirectOrigin } from "./direct-origin.mjs";
import { SWAP_HELPER_ARCHIVE_BIN, exclusionsFor } from "./pack-digest.mjs";
import { verifyQualificationReceipts } from "./qualification-verify.mjs";
import { makeCiCompileProof, verifyCiCompileProof } from "./ci-compile-admission.mjs";
import { assignJobs, describeCommand, directRowsNotRun, expectedStageCommands } from "./stage-commands.mjs";
import { carriedCargoMapOf } from "./stage-seam.mjs";
import { UNSCOPED, readLedger, readLedgerDir } from "./cargo-ledger.mjs";
import { resolveManagedRoots } from "./managed-roots.mjs";
import { controlPlaneProblem } from "./control-plane.mjs";

const GH = process.platform === "win32" ? "C:\\Program Files\\GitHub CLI\\gh.exe" : "/opt/homebrew/bin/gh";
const defaultRun = (cmd, args, options = {}) => nodeSpawnSync(cmd, args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, ...options });
const defaultReadJson = (file) => JSON.parse(fs.readFileSync(file, "utf8"));

/**
 * The gate-owned release of one RightKit unit. Runs only on a broker-managed host and only after this process's check, compile,
 * package and qualify stages: (1) the unit's local pre-flight through the broker (rk-pipeline preflight: the compile rows the dispatch
 * adapter admits), (2) the broker-admitted dispatch of publish.yml (rk-pipeline dispatch -> rustright run rightkit-dispatch; the
 * broker's request id is the run's correlation token), (3) rk-pipeline watch --wait: the exact run (sha, attempt, event, workflow,
 * token), then its publish-direct upload run, then the registry, (4) the upload run's publication receipt (the sealed bytes the
 * registry serves: published && registryVerified) read back against the registry itself. A queued dispatch, a missing upload run,
 * an ambiguous receipt or differing registry bytes is a failure; nothing is retried or re-dispatched here (reconcile rk-pipeline's
 * state by hand). The local bundle's digest is reported beside the hosted one, never equated with it.
 */
export const QUALIFICATION_SCHEMA = "rightkit.unit-qualification/1";
/** The stages whose broker jobs the hosted admission authenticates (their signed receipts ride in the qualification), and how many
 * receipts one stage may carry (every command of the stage needs its own; the dispatch input is capped at 65535 characters in all and
 * each signed envelope is ~3 KB, which writeQualification checks). */
export const ATTESTED_STAGES = ["compile", "package"];
export const MAX_STAGE_RECEIPTS = 64;
const MAX_QUALIFICATION_BYTES = 58_000;

/** `rustright status <id>`: the broker's own record of one job, reduced to what a verifier needs (id + signed envelope). A job the
 * broker cannot report, or one without a signed envelope, fails the stage: an unauthenticated qualification is worth nothing. */
/** The commands each stage must have run for this unit, from the same builders the stages use, over the checkout's own config. */
export function defaultStageCommands({ unit, root, platform, readJson = defaultReadJson }) {
  const manifest = unit.kind === "npm" ? readJson(path.join(root, "packages", unit.name.slice("@rightkit/".length), "package.json")) : undefined;
  return expectedStageCommands({ kind: unit.kind, unit: unit.name, config: readJson(path.join(root, "ci", "gate.config.json")), manifest, platform });
}

export function readBrokerReceipt(id, { run = defaultRun, platform = process.platform, readFile, env = process.env, installed } = {}) {
  // The client starts the one way every gate child starts it (broker-client.mjs): on Windows `rustright` is rustright.cmd, which node cannot
  // spawn, so its target .exe is read from the shim and started directly.
  const r = spawnBrokerClient(run, locateBrokerClient({ platform, env, probe: run, ...(installed ? { installed } : {}) }), ["status", id], { encoding: "utf8", timeout: 60_000, windowsHide: true, shell: false }, { platform, readFile });
  if (r.error || r.status !== 0) throw new Error(`the broker cannot report job ${id} (rustright status failed)`);
  let doc;
  try { doc = JSON.parse(r.stdout); } catch { throw new Error(`the broker's status of job ${id} is not JSON`); }
  const receipt = doc?.receipt ?? doc;
  if (receipt?.id !== id || !receipt.provenance?.payload || !receipt.provenance.signature) throw new Error(`job ${id} has no signed provenance receipt`);
  return { id, provenance: receipt.provenance };
}
/**
 * The signed broker receipts of the seam calls a stage's children filed in the stage ledger (reset plan section 3; stage-seam.mjs and cargo-target-shim.mjs file
 * `mode: "seam"` rows with `status`, `requestId`, `receipt` (the durable receipt's absolute path) and `receiptSha256`). Only a `verified` row that is not in `before` (the
 * ledger's ids before the stage ran) counts; its receipt file is read, its sha256 must equal the ledger's, its own id must be the row's request id, and it must carry a signed
 * provenance envelope. Returns `{ id, provenance }` per distinct job, in ledger order: the shape the qualification carries and CI's publication admission verifies. A row whose
 * receipt cannot be read or does not match its digest is an error: an unauthenticated qualification is worth nothing, and a silently skipped row would hide the failure.
 */
export function readSeamStageReceipts(ledgerDir, before = new Set(), { readFile = (file) => fs.readFileSync(file) } = {}) {
  const rows = readLedgerDir(ledgerDir).entries.filter((e) => e.mode === "seam" && e.status === "verified" && !before.has(e.id));
  const out = new Map();
  for (const row of rows) {
    const call = `${row.adapter ?? "cargo"} ${(row.argv ?? []).join(" ")}`.trim();
    if (typeof row.receipt !== "string" || !path.isAbsolute(row.receipt) || !/^[0-9a-f]{64}$/.test(row.receiptSha256 ?? "")) throw new Error(`the seam call ${call} is filed verified without its receipt path and sha256`);
    let bytes;
    try { bytes = readFile(row.receipt); } catch (error) { throw new Error(`the receipt ${row.receipt} of the seam call ${call} cannot be read (${error.code ?? error.message})`); }
    if (hash(bytes) !== row.receiptSha256) throw new Error(`the receipt ${row.receipt} of the seam call ${call} is not the file its ledger row recorded (sha256 differs)`);
    let receipt;
    try { receipt = JSON.parse(Buffer.from(bytes).toString("utf8")); } catch { throw new Error(`the receipt ${row.receipt} of the seam call ${call} is not JSON`); }
    if (typeof receipt?.id !== "string" || !receipt.id || (typeof row.requestId === "string" && receipt.id !== row.requestId) || !receipt.provenance?.payload || !receipt.provenance.signature) throw new Error(`the receipt ${row.receipt} of the seam call ${call} is not the signed receipt of request ${row.requestId}`);
    if (!out.has(receipt.id)) out.set(receipt.id, { id: receipt.id, provenance: receipt.provenance });
  }
  return [...out.values()];
}
/** `<bundle>/qualification.json`: the local stages that passed and the one artifact sha256 they bound, for the dispatcher. */
export function writeQualification({ report, artifact, unit, commit, tree, runtime, executor, directOrigin = null, write = fs.writeFileSync }) {
  for (const stage of ["check", "compile", "package", "qualify"]) if (report.stages?.[stage]?.ok !== true) throw new Error(`release needs stage ${stage} ok before it runs`);
  if (!artifact?.artifactFile || !/^[0-9a-f]{64}$/.test(artifact.artifactSha256 ?? "")) throw new Error("release needs the qualified artifact");
  // An npm unit is bound hosted by its content digest (pack-digest.mjs), not by the archive's bytes; for @rightkit/release the local archive
  // must also have held the swap helper and its signing receipt, the two entries that digest leaves out.
  const content = {};
  if (unit.kind === "npm") {
    if (!/^[0-9a-f]{64}$/.test(artifact.contentSha256 ?? "")) throw new Error("release needs the qualified npm archive's content digest");
    content.contentSha256 = artifact.contentSha256;
    const excluded = exclusionsFor(unit.name);
    if (excluded.length && executor?.kind === "direct") {
      // A Linux direct origin neither builds nor signs the swap helper (publish.yml's build-swap/sign-swap do, hosted): its archive holds neither
      // entry, and says so. The Mac rule below is unchanged.
      // Since 0.6.81 the helper is committed (signed once), so the archive holds it; a signing receipt it must still not hold, and the hosted
      // sign-swap job still binds the helper it publishes.
      if (!Array.isArray(artifact.contentExcluded) || artifact.contentExcluded.some((p) => p !== SWAP_HELPER_ARCHIVE_BIN)) throw new Error(`a direct origin's ${unit.name} archive may hold the committed ${SWAP_HELPER_ARCHIVE_BIN} but no signing receipt (it holds ${(artifact.contentExcluded ?? []).join(", ") || "an unreadable list"})`);
      content.contentExcluded = [];
    } else if (excluded.length) {
      if (!Array.isArray(artifact.contentExcluded) || [...artifact.contentExcluded].sort().join("\n") !== [...excluded].sort().join("\n")) throw new Error(`release needs the qualified ${unit.name} archive to hold ${excluded.join(" and ")}`);
      content.contentExcluded = [...artifact.contentExcluded].sort();
    }
  }
  const receipt = { schema: QUALIFICATION_SCHEMA, unit: { kind: unit.kind, name: unit.name, version: unit.version }, commit, tree, runtime, executor: executor?.kind ?? null,
    stages: Object.fromEntries(["check", "compile", "package", "qualify"].map((s) => [s, { ...report.stages[s] }])), artifactSha256: artifact.artifactSha256, ...content, writtenAt: new Date().toISOString() };
  // GB-29: a direct Linux origin has no broker and so no signed receipts; it carries its direct-origin record instead (direct-origin.mjs), which the hosted side re-derives and never trusts
  // by itself. Every other host owes the broker's signed receipts for the compile and package stages.
  if (executor?.kind === "direct") {
    if (!directOrigin) throw new Error("a direct origin's qualification needs its direct-origin record");
    receipt.directOrigin = directOrigin;
  } else {
    // The broker's signed receipts for the compile and package stages are what the hosted admission verifies; without them the
    // booleans above are only this process's say-so.
    for (const stage of ATTESTED_STAGES) {
      const list = report.stages[stage].receipts;
      if (!Array.isArray(list) || list.length < 1 || list.length > MAX_STAGE_RECEIPTS) throw new Error(`release needs 1 to ${MAX_STAGE_RECEIPTS} signed broker receipts of the ${stage} stage (found ${Array.isArray(list) ? list.length : "none"})`);
    }
  }
  if (JSON.stringify(receipt).length > MAX_QUALIFICATION_BYTES) throw new Error("the qualification receipt with its broker receipts exceeds the workflow dispatch input limit");
  const file = path.join(path.dirname(artifact.artifactFile), "qualification.json");
  write(file, `${JSON.stringify(receipt, null, 2)}\n`);
  return file;
}

/**
 * GB-07 (BROKER-CONTRACT section 16): the coordinator that dispatches and pre-flights a unit is the TRUSTED, INSTALLED one: the running gate's own `scripts/ci/rk-pipeline.mjs`, found from this
 * module's own location (never from the `root` snapshot or the `checkout` the release was asked about, so a modified or planted coordinator there cannot change the candidate's logic) with the
 * digest of its bytes, which the release reports. Throws when the gate has none beside it.
 */
export function trustedCoordinator({ moduleUrl = import.meta.url, exists = fs.existsSync, readFile = fs.readFileSync } = {}) {
  const file = path.resolve(path.dirname(fileURLToPath(moduleUrl)), "..", "..", "scripts", "ci", "rk-pipeline.mjs");
  if (!exists(file)) throw new Error(`the installed coordinator ${file} is not beside the running gate; dispatch and pre-flight run only the gate's own installed rk-pipeline (never one under the snapshot or the checkout), so nothing was started`);
  return { file, sha256: createHash("sha256").update(readFile(file)).digest("hex") };
}

export { controlPlaneProblem };

/**
 * GB-07: the in-gate-process entry to the trusted, installed coordinator. The coordinator's own module is imported into THIS (the gate's) process, from the gate's own installed location
 * (trustedCoordinator), and its `runPipeline` runs the canary, pre-flight, dispatch and watch as in-process calls over the explicit root, commit and qualification the release passes: no child
 * process is started from a path under the snapshot or the checkout, and the coordinator derives no root from where it lives. `expectedSha256` is a registered pin (the digest the host enrolled for
 * the installed coordinator); the file is hashed before and again after it is imported, so bytes that change under the gate are refused. A coordinator that sits inside the managed snapshots root
 * or inside the source snapshot is refused (it would be the candidate's own bytes), and so is a module without the entry.
 */
export async function loadInGatePipeline({ coordinator = trustedCoordinator(), expectedSha256 = null, snapshotsRoot = null, root = null, pathApi = path, importModule = (url) => import(url), readFile = fs.readFileSync } = {}) {
  const fold = (p) => { const r = pathApi.resolve(String(p)); return pathApi === path.win32 ? r.toLowerCase() : r; };
  const inside = (child, parent) => { const rel = pathApi.relative(fold(parent), fold(child)); return rel === "" || (!rel.startsWith("..") && !pathApi.isAbsolute(rel)); };
  if (!coordinator?.file || !/^[0-9a-f]{64}$/.test(coordinator.sha256 ?? "")) throw new Error("the in-gate coordinator needs its installed file and the sha256 of its bytes; nothing was started");
  if (expectedSha256 !== null && coordinator.sha256 !== expectedSha256) throw new Error(`the installed coordinator ${coordinator.file} is ${coordinator.sha256.slice(0, 12)}, not the pinned ${String(expectedSha256).slice(0, 12)}; the gate runs only the coordinator the host registered, so nothing was started`);
  for (const [where, parent] of [["the managed snapshots root", snapshotsRoot], ["the source snapshot", root]]) {
    if (parent && inside(coordinator.file, parent)) throw new Error(`the coordinator ${coordinator.file} is inside ${where} ${parent}: it would be the candidate's own bytes, never the trusted installed coordinator; nothing was started`);
  }
  const digest = () => createHash("sha256").update(readFile(coordinator.file)).digest("hex");
  if (digest() !== coordinator.sha256) throw new Error(`the installed coordinator ${coordinator.file} changed after its digest was taken; nothing was started`);
  const loaded = await importModule(pathToFileURL(coordinator.file).href);
  if (digest() !== coordinator.sha256) throw new Error(`the installed coordinator ${coordinator.file} changed while it was loaded; nothing was started`);
  if (typeof loaded?.runPipeline !== "function") throw new Error(`the installed coordinator ${coordinator.file} has no in-gate entry (runPipeline); nothing was started`);
  return { runPipeline: loaded.runPipeline, coordinator: { file: coordinator.file, sha256: coordinator.sha256 } };
}

/** The managed snapshots root of this host (`<data root>/snapshots`), or null when the host's roots cannot be resolved. */
const managedSnapshotsRoot = ({ env, platform }) => { try { return (platform === "win32" ? path.win32 : path.posix).join(resolveManagedRoots({ env, platform }).gateRoot, "snapshots"); } catch { return null; } };

const requireBrokerHost = (executor) => { if (executor?.kind !== "broker") throw new Error("unit release runs only on a broker-managed host (the hosted qualification is dispatched by the RustRight rightkit-dispatch adapter); a direct host has no gate-owned release route, so no upload was started"); };

export async function releaseUnit({ unit, root, checkout = root, commit, tree = null, coordinator = null, pipeline = null, executor, env, artifact, qualification, platform = process.platform, run = defaultRun, readJson = defaultReadJson, out = console.log, scratch = platform === "win32" ? "D:\\scratch" : "/Volumes/D/scratch", registryBytes = defaultRegistryBytes }) {
  requireBrokerHost(executor);
  // GB-07: the source root and the control-plane checkout are apart, and the coordinator is the gate's own installed one.
  const snapshotsRoot = managedSnapshotsRoot({ env, platform });
  const apart = controlPlaneProblem({ root, checkout, snapshotsRoot, pathApi: platform === "win32" ? path.win32 : path.posix });
  if (apart) throw new Error(`${apart}; nothing was started`);
  // The coordinator runs in this process when the gate loaded its in-gate entry (`pipeline`, loadInGatePipeline: production); otherwise the installed file runs as a child process (the older route).
  const installed = pipeline?.coordinator ?? coordinator ?? trustedCoordinator();
  if (pipeline) {
    if (typeof pipeline.runPipeline !== "function") throw new Error("the in-gate coordinator entry has no runPipeline; nothing was started");
    const api = platform === "win32" ? path.win32 : path.posix;
    const fold = (p) => { const r = api.resolve(String(p)); return platform === "win32" ? r.toLowerCase() : r; };
    const inside = (child, parent) => { const rel = api.relative(fold(parent), fold(child)); return rel === "" || (!rel.startsWith("..") && !api.isAbsolute(rel)); };
    if (snapshotsRoot && inside(installed.file, snapshotsRoot)) throw new Error(`the coordinator ${installed.file} is inside the managed snapshots root ${snapshotsRoot}: only the installed coordinator runs; nothing was started`);
    if (inside(installed.file, root) && checkout !== root) throw new Error(`the coordinator ${installed.file} is inside the source snapshot ${root}: it would be the candidate's own bytes, never the trusted installed coordinator; nothing was started`);
  }
  if (typeof qualification !== "string" || !fs.existsSync(qualification)) throw new Error("release needs the unit qualification receipt (written by the gate after the qualify stage); nothing is dispatched without it");
  const registry = unit.kind === "npm" ? "npm" : "crates";
  // rk-pipeline (the canary, the preflight rows, the dispatch) makes its broker calls as ROOT and ADAPTER requests, and the broker refuses any
  // such request whose workspace is inside a managed snapshot (service.rs "a root request cannot run inside a managed snapshot"). So it runs from
  // the PRIMARY CHECKOUT (`checkout`; `root` is the snapshot, which stays the source of the bytes that were qualified). rk-preflight proves the
  // commit itself: it refuses a checkout whose tracked files are modified, and every row reads HEAD's committed bytes (resolveRowWorkspace
  // compares each consumer manifest with `git show <sha>`); rk-pipeline dispatch pins HEAD to origin/main. Here HEAD must also be the
  // qualified commit, or the pre-flight and the dispatch would prove another commit than the one that was packaged.
  if (checkout !== root) {
    const head = run("git", ["rev-parse", "HEAD"], { cwd: checkout, encoding: "utf8" });
    if (head.status !== 0 || String(head.stdout ?? "").trim() !== commit) throw new Error(`the primary checkout ${checkout} is not at the qualified commit ${commit.slice(0, 12)} (HEAD ${String(head.stdout ?? "").trim().slice(0, 12) || "unreadable"}); the release runs rk-pipeline from the checkout, so it proves nothing else, and nothing was started`);
  }
  // GB-07: the coordinator judges the primary checkout (the broker refuses a root request whose workspace is inside a managed snapshot), and the candidate's logic is protected as well: HEAD is the
  // qualified commit (above) AND the checkout holds exactly that commit's bytes: no tracked file modified and nothing untracked under scripts/ci or packages/release (an untracked sibling is
  // importable), checked BEFORE the first coordinator step starts. A modified or newer coordinator in the live checkout therefore can never stand in for the candidate's own.
  if (checkout !== root) {
    const dirty = run("git", ["status", "--porcelain", "--", "scripts/ci", "packages/release"], { cwd: checkout, encoding: "utf8" });
    const tracked = run("git", ["status", "--porcelain", "--untracked-files=no"], { cwd: checkout, encoding: "utf8" });
    const changed = [dirty, tracked].map((r) => (r.status === 0 ? String(r.stdout ?? "").trim() : null));
    if (changed.some((c) => c === null)) throw new Error(`the primary checkout ${checkout} cannot be read for modified coordinator files; nothing is dispatched`);
    const lines = [...new Set(changed.flatMap((c) => c.split("\n").filter(Boolean)))];
    if (lines.length) throw new Error(`the primary checkout ${checkout} holds modified or untracked files (${lines.slice(0, 4).map((l) => l.trim()).join("; ")}${lines.length > 4 ? "; ..." : ""}); the coordinator that dispatches ${unit.name} must be exactly the qualified commit ${commit.slice(0, 12)}'s bytes, so nothing is dispatched`);
  }
  const stateFile = platform === "win32" ? "D:\\scratch\\rk-pipeline\\state.json" : "/Volumes/D/scratch/rk-pipeline/state.json";
  const stepRun = pipeline
    ? (args) => pipeline.runPipeline({ argv: args, root: checkout, env, platform, stateFile })
    : (args) => run(process.execPath, [installed.file, ...args], { cwd: checkout, env, stdio: ["ignore", "pipe", "pipe"] });
  const step = async (label, args, { accept = [0], acceptWhen = null } = {}) => {
    out(`rightkit-gate: [release] ${label}`);
    const r = await stepRun(args);
    const accepted = r.status === 0 || (accept.includes(r.status) && (!acceptWhen || acceptWhen(r)));
    if (!accepted) {
      const said = `${String(r.stdout ?? "")}\n${String(r.stderr ?? "")}`.split("\n").map((l) => l.trim()).filter((l) => l && !l.includes("note:")).slice(-4).join(" | ");
      throw new Error(`${label} failed (exit ${r.status}): ${said.slice(0, 600)}`);
    }
    return r;
  };
  // The candidate's identity is explicit: the commit and tree the gate qualified and the artifact digest it packaged (never read from files under the checkout). A dispatch record for the commit is the
  // call's own only when it names the same tree and the same artifact digest; one that names another, or none, is ambiguous and never adopted.
  const identity = { tree, artifactSha256: artifact?.artifactSha256 ?? null };
  const findDispatch = () => {
    const found = Object.values(readJson(stateFile).dispatches ?? {}).filter((d) => d.unit === unit.name && d.sha === commit && d.registry === registry);
    if (found.length > 1) throw new Error(`${found.length} dispatch records for ${unit.name} at ${commit.slice(0, 12)} in rk-pipeline state; reconcile before any retry`);
    const [record] = found;
    if (record) {
      if (identity.tree !== null && record.tree === undefined || identity.artifactSha256 !== null && record.artifactSha256 === undefined) throw new Error(`the dispatch record of ${unit.name} at ${commit.slice(0, 12)} names no tree or artifact digest (no identity), so it cannot be reconciled with this candidate; reconcile rk-pipeline state by hand`);
      if (identity.tree !== null && record.tree !== identity.tree) throw new Error(`the dispatch record of ${unit.name} at ${commit.slice(0, 12)} names tree ${String(record.tree).slice(0, 12)}, not the candidate's ${identity.tree.slice(0, 12)}; reconcile rk-pipeline state by hand`);
      if (identity.artifactSha256 !== null && record.artifactSha256 !== identity.artifactSha256) throw new Error(`the dispatch record of ${unit.name} at ${commit.slice(0, 12)} names artifact digest ${String(record.artifactSha256).slice(0, 12)}, not the candidate's ${identity.artifactSha256.slice(0, 12)}; reconcile rk-pipeline state by hand`);
    }
    return record;
  };
  // The pipeline canary (rk-release-canary: the candidate's `right-release doctor` against every app on both hosts, versus the
  // registry's version) runs before the pre-flight. rk-pipeline exits 2 both for "no pipeline canary for this unit" and for any
  // internal error, so 2 is accepted only when it says the former (reviewer, 2026-10-27); a canary error never reads as no canary.
  await step(`pipeline canary of ${unit.name} (doctor on every app, both hosts, candidate vs registry)`, ["canary", unit.name, "--sha", commit],
    { accept: [2], acceptWhen: (r) => /no pipeline canary for this unit/.test(`${r.stdout ?? ""}\n${r.stderr ?? ""}`) });
  await step(`local pre-flight of ${unit.name} through the broker`, ["preflight", unit.name, "--registry", registry, "--sha", commit]);
  await step(`broker-admitted hosted qualification dispatch of ${unit.name} at ${commit.slice(0, 12)}`, ["dispatch", unit.name, "--registry", registry, "--sha", commit, "--qualification", qualification]);
  const dispatched = findDispatch();
  if (!dispatched?.runId || !dispatched.runAttempt) throw new Error(`no dispatch record with a run for ${unit.name} at ${commit.slice(0, 12)}; nothing is claimed (reconcile rk-pipeline state before any retry)`);
  await step(`waiting for publish.yml run ${dispatched.runId}, its publish-direct upload run and the registry`, ["watch", "--wait"]);
  const done = findDispatch();
  if (done?.status !== "published" || done.version !== unit.version || !done.uploadRunId) throw new Error(`${unit.name}: the watch ended without a published record (${done?.status ?? "none"}${done?.conclusion ? `: ${done.conclusion}` : ""}); nothing is claimed`);
  const receipt = readPublicationReceipt({ uploadRunId: done.uploadRunId, runId: done.runId, runAttempt: done.runAttempt, run, env, scratch });
  // The receipt is written by the publish-direct UPLOAD run (its runId/runAttempt are that run's: upload.mjs records GITHUB_RUN_ID);
  // the qualification run it consumed is its `candidate` (reviewed-candidate.mjs prepareQualified: id qualified-<run>-<attempt>,
  // runId, runAttempt, sourceSha). Both are bound to what rk-pipeline dispatched and watched, plus commit, registry and repository.
  const candidate = receipt.candidate ?? {};
  const bound = String(receipt.runId) === String(done.uploadRunId)
    && receipt.commit === commit && receipt.registry === registry && receipt.repository === "bogusyogi/rightkit" && receipt.dryRun !== true
    && candidate.source === "qualified" && String(candidate.runId) === String(done.runId) && String(candidate.runAttempt) === String(done.runAttempt) && candidate.sourceSha === commit;
  if (!bound) {
    throw new Error(`${unit.name}@${unit.version}: the publication receipt of upload run ${done.uploadRunId} is not that run's receipt for qualification run ${done.runId} attempt ${done.runAttempt} of ${commit.slice(0, 12)} (${registry}); nothing is claimed`);
  }
  const rows = (receipt.receipts ?? []).filter((r) => r.unit === unit.name && r.version === unit.version);
  if (rows.length !== 1) throw new Error(`${unit.name}@${unit.version}: the publication receipt holds ${rows.length} row(s) for this unit; exactly one is required`);
  const [row] = rows;
  // The shared success definition (publication-outcomes.mjs, GB-45): `published` and the uploader's verified reconciliation of an earlier attempt's
  // identical bytes (`published-by-earlier-attempt`) are both success; the registry readback below still has to serve the receipt's own hash.
  const rowProblem = publicationRowProblem(row);
  if (rowProblem) throw new Error(`${unit.name}@${unit.version}: the publication receipt of upload run ${done.uploadRunId} records no verified publication (${row.outcome}): ${rowProblem}`);
  // Read the registry back independently of the upload run: npm's dist.shasum (sha1) and the served tarball's sha256 (the receipt
  // row carries sha256 + sha1, not the sha512 integrity); crates: the sparse index cksum (sha256).
  const served = await registryBytes({ unit, registry, run, env, expected: row, scratch });
  const same = registry === "npm" ? served.shasum === row.sha1 && served.sha256 === row.sha256 : served.cksum === row.sha256;
  if (!same) throw new Error(`${unit.name}@${unit.version}: the registry serves different bytes from the upload receipt (served sha256 ${served.sha256 ?? served.cksum ?? "?"}, receipt ${row.sha256})`);
  return {
    registry, runId: done.runId, runAttempt: done.runAttempt, requestId: done.requestId ?? null, uploadRunId: done.uploadRunId,
    hostedSha256: row.sha256, hostedSha1: row.sha1 ?? null, registryVerified: true,
    localArtifactSha256: artifact?.artifactSha256 ?? null, hostedEqualsLocal: artifact ? artifact.artifactSha256 === row.sha256 : null,
    coordinator: installed,
  };
}

/** The one `publication-receipt-*` artifact of the upload run, downloaded and parsed. More or fewer than one is ambiguous. */
export function readPublicationReceipt({ uploadRunId, runId, runAttempt, run, env, scratch }) {
  const listed = run(GH, ["api", `repos/bogusyogi/rightkit/actions/runs/${uploadRunId}/artifacts`], { env, encoding: "utf8" });
  if (listed.status !== 0) throw new Error(`cannot list the artifacts of upload run ${uploadRunId}`);
  // publish-direct names its receipt `publication-receipt-<qualification run id>-<its attempt>-<upload attempt>`.
  const pattern = new RegExp(`^publication-receipt-${runId}-${runAttempt}-\\d+$`);
  const names = (JSON.parse(listed.stdout).artifacts ?? []).map((a) => a.name).filter((n) => pattern.test(n));
  if (names.length !== 1) throw new Error(`upload run ${uploadRunId} has ${names.length} publication receipt artifact(s) for run ${runId} attempt ${runAttempt}; exactly one is required`);
  const dir = path.join(scratch, "rk-unit-receipts", `${uploadRunId}-${Date.now()}`);
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
  const fetched = run(GH, ["run", "download", String(uploadRunId), "-R", "bogusyogi/rightkit", "--name", names[0], "--dir", dir], { env, encoding: "utf8" });
  if (fetched.status !== 0) throw new Error(`cannot download ${names[0]} of upload run ${uploadRunId}`);
  const file = path.join(dir, "publication-receipt.json");
  if (!fs.existsSync(file)) throw new Error(`${names[0]} holds no publication-receipt.json`);
  return JSON.parse(fs.readFileSync(file, "utf8"));
}

/** What the registry serves for the unit's version: npm dist.integrity + dist.shasum; crates the sparse index cksum. */
export async function defaultRegistryBytes({ unit, registry, run, env, expected, scratch }) {
  if (registry === "npm") {
    const r = run("npm", ["view", `${unit.name}@${unit.version}`, "dist.shasum", "--json", "--prefer-online"], { env, encoding: "utf8" });
    if (r.status !== 0) throw new Error(`npm view ${unit.name}@${unit.version} failed`);
    const shasum = JSON.parse(r.stdout);
    // The served tarball itself, hashed here: `npm pack` downloads exactly what the registry serves for that version.
    const dir = path.join(scratch, "rk-unit-readback", `${unit.name.replace("/", "__")}-${unit.version}-${Date.now()}`);
    fs.mkdirSync(dir, { recursive: true });
    const packed = run("npm", ["pack", `${unit.name}@${unit.version}`, "--pack-destination", dir, "--ignore-scripts"], { env, encoding: "utf8", cwd: dir });
    if (packed.status !== 0) throw new Error(`npm pack ${unit.name}@${unit.version} failed`);
    const files = fs.readdirSync(dir).filter((f) => f.endsWith(".tgz"));
    if (files.length !== 1) throw new Error(`npm pack of ${unit.name}@${unit.version} produced ${files.length} tarball(s)`);
    return { shasum: typeof shasum === "string" ? shasum : shasum?.["dist.shasum"], sha256: hash(fs.readFileSync(path.join(dir, files[0]))) };
  }
  // The sparse index must serve exactly the receipt's sha256 (verifyCargoRegistry throws PUBLICATION_REGISTRY_MISMATCH otherwise).
  const { verifyCargoRegistry } = await import("./cargo-registry-readback.mjs");
  await verifyCargoRegistry({ name: unit.name, version: unit.version, sha256: expected.sha256 });
  return { cksum: expected.sha256 };
}


const hash = (data) => createHash("sha256").update(data).digest("hex");

export function resolveUnit(selector, root, { granted = localBuildGranted, readJson = (p) => JSON.parse(fs.readFileSync(p, "utf8")), readCargo = readCargoPackage } = {}) {
  const match = /^(npm):(@rightkit\/[a-z0-9-]+)$|^(cargo):(rightkit-[a-z0-9-]+)$/.exec(selector ?? "");
  if (!match || !granted(root)) throw new Error("unit needs npm:@rightkit/<name> or cargo:rightkit-<name> in the locally granted RightKit repository");
  const kind = match[1] ?? match[3], name = match[2] ?? match[4];
  const dir = path.join(root, kind === "npm" ? "packages" : "crates", kind === "npm" ? name.slice("@rightkit/".length) : name);
  const manifestFile = path.join(dir, kind === "npm" ? "package.json" : "Cargo.toml");
  if (!fs.realpathSync(manifestFile).startsWith(`${fs.realpathSync(root)}${path.sep}`)) throw new Error("unit manifest escapes the repository");
  const manifest = kind === "npm" ? readJson(path.join(dir, "package.json")) : readCargo(dir);
  if (manifest.name !== name || manifest.private === true || manifest.manifest?.package?.publish === false || typeof manifest.version !== "string" || !/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(manifest.version)) throw new Error(`invalid canonical manifest for ${selector}`);
  return { kind, name, version: manifest.version };
}

/** `ci/known-red.json` hosts by `process.platform`; any other platform (Linux) has no known-red table. */
const KNOWN_RED_HOST = { darwin: "macos", win32: "windows" };

/**
 * The ci/known-red.json entry that bars this unit from a compile, or null. A unit listed for the host platform is not compiled,
 * packaged or qualified there; one that is headed to release is barred when it is listed for either host (a known-red unit is never
 * published, AGENTS.md; scripts/ci/publish.mjs refuses it the same way). An entry is keyed by the crate name or `rust:<crate>`, the
 * unit's directory or `npm:<directory>` (the ids scripts/ci/gate.mjs and publish.mjs use). A missing file lists nothing; an unreadable
 * one refuses (a table that cannot be read is not an empty table).
 */
export function knownRedEntry({ unit, root, platform, toRelease = false, readText = (file) => fs.readFileSync(file, "utf8") }) {
  let table;
  try { table = JSON.parse(readText(path.join(root, "ci", "known-red.json"))); }
  catch (error) { if (error?.code === "ENOENT") return null; throw new Error(`ci/known-red.json cannot be read (${error?.message}); a known-red table that cannot be read is not an empty one`); }
  const dir = unit.kind === "npm" ? `packages/${unit.name.slice("@rightkit/".length)}` : `crates/${unit.name}`;
  const keys = [unit.name, `rust:${unit.name}`, `${unit.kind}:${unit.name}`, dir, `npm:${dir}`];
  const hosts = toRelease ? Object.keys(table ?? {}) : [KNOWN_RED_HOST[platform]].filter(Boolean);
  for (const host of hosts) {
    const key = keys.find((k) => Object.hasOwn(table?.[host] ?? {}, k));
    if (key !== undefined) {
      const reason = table[host][key];
      return { host, key, reason: typeof reason === "string" ? reason : JSON.stringify(reason) };
    }
  }
  return null;
}

/** One invocation reruns all owed stages; reports are never read as admission evidence. */
/**
 * `source` ({ checkout, commit, tree }) marks a run built from the door's snapshot of that commit (row 7.06a): `root` is then the
 * snapshot, `commonDir` the checkout's, and the stages take their identity from the selection (local-publish.mjs sourceGit). `stageGuard`
 * ({ start(stage), end(stage) } returning true or false) is the door's ledger verify around each stage (7.08); `envExtra` carries the
 * Cargo output pin. Without `source` every behavior is the checkout route's, unchanged.
 */
export async function runUnitGate({ selector, to, root, commonDir, commit, tree, executor, env, platform, check, source = null, stageGuard = null, envExtra = {}, loadOwner = () => import("./local-publish.mjs"), out = console.log, err = console.error, releaser = null, loadPipeline = loadInGatePipeline, resolve = resolveUnit, writeReport, fetchReceipt = readBrokerReceipt, stageCommands = defaultStageCommands, readKnownRed, verifyReceipts = verifyQualificationReceipts, selfGit = null, ciProofOut = null }) {
  const stages = unitStagesTo(to);
  if (!stages) { err(`rightkit-gate: invalid unit stage ${to}`); return 2; }
  let unit;
  try { unit = resolve(selector, root); } catch (error) { err(`rightkit-gate: BLOCKED: ${error.message}`); return 1; }
  const ciProof = ciProofOut !== null;
  if (ciProof && (typeof ciProofOut !== "string" || !ciProofOut || selector !== "cargo:rightkit-decimal" || to !== "compile" || executor?.kind !== "broker" || !source || !stageGuard)) {
    err("rightkit-gate: BLOCKED: CI compile proof requires the managed snapshot broker route for cargo:rightkit-decimal through compile");
    return 1;
  }
  // Before any compile (so --to compile|package|qualify|release; --to check compiles nothing): a unit recorded red is refused, not built.
  if (stages.includes("compile")) {
    try {
      const red = knownRedEntry({ unit, root, platform, toRelease: stages.includes("release"), ...(readKnownRed ? { readText: readKnownRed } : {}) });
      if (red) { err(`rightkit-gate: BLOCKED: ${selector} is listed in ci/known-red.json for ${red.host} (${red.key}: ${red.reason}); a known-red unit is not compiled, packaged, qualified or published. Fix the defect and remove the entry first`); return 1; }
    } catch (error) { err(`rightkit-gate: BLOCKED: ${error.message}`); return 1; }
  }
  // GB-29: a Linux origin has no managed volume; its scratch is the gate's own state directory (XDG state), never a Mac path.
  const scratch = platform === "win32" ? "D:\\scratch" : platform === "linux" ? path.join(env.XDG_STATE_HOME || path.join(env.HOME || "/tmp", ".local", "state"), "rightkit", "scratch") : "/Volumes/D/scratch";
  // The Linux scratch is a gate-owned state directory that may not exist yet; the bundle itself is still created fresh (non-recursive) by the publisher.
  if (platform === "linux") fs.mkdirSync(scratch, { recursive: true, mode: 0o700 });
  const bundle = path.join(scratch, `rk-unit-${randomBytes(12).toString("hex")}`);
  const argv = ["--local", unit.kind === "npm" ? "--package" : "--crate", unit.name, "--workspace", root, "--qualify-only", "--bundle", bundle];
  const runtimeDir = path.dirname(fileURLToPath(import.meta.url));
  const runtimeFiles = [...fs.readdirSync(runtimeDir).filter((name) => name.endsWith(".mjs")).sort().map((name) => path.join(runtimeDir, name)), path.join(runtimeDir, "bin", "rightkit-gate.mjs")];
  const runtime = hash(runtimeFiles.map((file) => `${path.relative(runtimeDir, file)}\0${hash(fs.readFileSync(file))}`).join("\n"));
  const report = { schema: "rightkit.unit-gate-report/1", unit, commit, tree, runtime, executor: executor.kind, stages: {} };
  const save = () => { if (writeReport) writeReport(report); };
  let state, owner, artifact, currentStage, checkTier = null, compileTests = null;
  // A broker-host run that reaches the qualify stage (--to qualify, or --to release) has its compile and package jobs attested: a pnpm job
  // is sent the stage nonce, a carried Cargo call a nonce derived from it, both bound to this commit, tree, unit and stage, so each job's
  // signed receipt can be verified hosted for exactly that and nothing else. `--to qualify` is the sanctioned no-upload route to that
  // evidence: it writes the qualification and verifies it locally exactly as the hosted admission will, and stops there.
  const attested = (stages.includes("qualify") || ciProof) && executor?.kind === "broker";
  // GB-29: a direct Linux origin has no broker to attest its stages; it records its own direct-origin evidence (direct-origin.mjs), verified locally as the hosted side will.
  const directLinux = stages.includes("qualify") && executor?.kind === "direct" && platform === "linux";
  const directStages = {};
  const directQualification = () => {
    const registry = unit.kind === "npm" ? "npm" : "crates";
    const record = buildDirectOrigin({ repository: RIGHTKIT_REPOSITORY, commit, tree, unit, registry, platform, artifact: { artifactSha256: artifact.artifactSha256, contentSha256: artifact.contentSha256 }, stages: directStages });
    verifyDirectOrigin(record, { repository: RIGHTKIT_REPOSITORY, commit, tree, unit, registry, ...(unit.kind === "npm" ? { contentSha256: artifact.contentSha256 } : { artifactSha256: artifact.artifactSha256 }) });
    return writeQualification({ report, artifact, unit, commit, tree, runtime, executor, directOrigin: record });
  };
  const stageEnv = async (stage, action) => {
    const run = startRun({ commonDir, commit, tree, stage });
    try { return await action({ ...env, ...envExtra, ...run.env }); } finally { endRun(run); }
  };
  // The hosted admission's own verification of the qualification's receipts, run here against the commit before anything is dispatched
  // (or, for --to qualify, before the run reports success): what it would refuse, this refuses first, naming why.
  const gitAt = selfGit ?? ((...args) => {
    const r = defaultRun("git", args, { cwd: source?.checkout ?? root });
    if (r.error || r.status !== 0) throw new Error(`git ${args[0]} failed`);
    return r.stdout;
  });
  const selfCheck = (file) => {
    try { verifyReceipts(fs.readFileSync(file, "utf8"), { sha: commit, git: gitAt }); }
    catch (error) { throw new Error(`the local check of the qualification's signed broker receipts failed; the hosted admission would refuse it, so nothing is dispatched: ${String(error.message).replace(/^publication admission refused: /, "")}`); }
  };
  const receipts = {};
  // The stage ledger's ids before a stage runs, so the seam calls the stage filed are told from an earlier stage's (the one door ledger holds every stage's).
  const stageLedgerDir = () => { const carried = carriedCargoMapOf(envExtra); return carried?.map?.ledgerDir ?? null; };
  const ledgerIds = () => { const dir = stageLedgerDir(); if (!dir) return new Set(); try { return new Set(readLedgerDir(dir).entries.map((e) => e.id)); } catch { return new Set(); } };
  const collectReceipts = (stage, ids, before = new Set()) => {
    if (!attested || !ATTESTED_STAGES.includes(stage)) return;
    // Every job of the stage is fetched; the stage owes a signed receipt for EVERY command it runs (hosted admission requires the same),
    // so a missing one fails here, before any dispatch, naming it. Jobs that are none of the stage's commands are not carried.
    // A carrier-era job is fetched by id from the broker (`rustright status`); a seam call's receipt is the durable file its ledger row names (readSeamStageReceipts).
    // A stage's children are one or the other; a stage with both carries both and the hosted admission refuses the mix.
    const dir = stageLedgerDir();
    const seamReceipts = dir ? readSeamStageReceipts(dir, before) : [];
    const fetched = [...[...new Set(ids ?? [])].filter((id) => !seamReceipts.some((r) => r.id === id)).map((id) => fetchReceipt(id)), ...seamReceipts];
    // A carried cargo command is bound to the directory of the primary checkout it ran in (source.checkout; stage-commands.mjs requestIs).
    const rows = stageCommands({ unit, root, platform })[stage];
    const { assigned, missing } = assignJobs(rows, fetched.map((r) => ({ id: r.id, payload: r.provenance.payload })), { checkout: source?.checkout ?? null });
    if (missing.length) throw new Error(`the ${stage} stage's ${describeCommand(missing[0])} has no broker job receipt (${missing.length} required command(s) missing)`);
    // GC-A11: a command that compiles nothing runs directly and makes no receipt (rightkit#1484); the stage's carrier ledger must show it ran with exit 0.
    if (rows.some((row) => row.direct === true)) {
      const carried = carriedCargoMapOf(envExtra);
      let entries = null;
      if (carried?.map) { try { entries = readLedger(carried.map.ledgerDir, UNSCOPED).entries; } catch { entries = null; } }
      if (entries === null) throw new Error(`the ${stage} stage runs ${rows.filter((row) => row.direct === true).length} direct (non-compiling) command(s) and its carrier ledger cannot be read to verify them`);
      const notRun = directRowsNotRun(rows, entries);
      if (notRun.length) throw new Error(`the ${stage} stage's direct command ${describeCommand(notRun[0].row)} ${notRun[0].why} in the carrier ledger (${notRun.length} direct command(s) unverified)`);
    }
    receipts[stage] = fetched.filter((r) => assigned.has(r.id));
  };
  const verifyArtifact = (result) => {
    if (!result || result.kind !== unit.kind || result.name !== unit.name || result.version !== unit.version || result.commit !== commit || !/^[0-9a-f]{64}$/.test(result.artifactSha256 ?? "") || hash(fs.readFileSync(result.artifactFile)) !== result.artifactSha256) throw new Error("unit artifact identity or digest differs from the completed stage");
  };
  try {
    for (const stage of stages) {
      currentStage = stage;
      if (stageGuard && !(await stageGuard.start(stage))) throw new Error(`RK_CHECK_ERROR: the snapshot is not the commit's bytes plus the ledger before the ${stage} stage`);
      // A unit run headed to qualify or release owes the release tier: it runs here, before the compile, and qualify does not run it again.
      if (stage === "check") { checkTier = stages.includes("qualify") ? "release" : "compile"; if (await check(checkTier) !== 0) throw new Error(`class A check (${checkTier} tier) failed`); }
      else if (stage === "compile") {
        owner = await loadOwner();
        const before = ledgerIds();
        state = await stageEnv(stage, (runEnv) => owner.compileLocalUnit(unit.kind, argv, { env: runEnv, ...(source ? { source } : {}) }));
        collectReceipts(stage, owner.localUnitCompileRequests?.(state), before);
        compileTests = owner.localUnitCompileTests?.(state) ?? null;
      } else if (stage === "package") {
        const before = ledgerIds();
        artifact = await stageEnv(stage, (runEnv) => owner.packageLocalUnit(state, { env: runEnv }));
        verifyArtifact(artifact);
        collectReceipts(stage, artifact.brokerRequests, before);
      } else if (stage === "qualify") {
        if (checkTier !== "release" && await check("release") !== 0) throw new Error("release-tier check failed");
        const qualified = await stageEnv(stage, (runEnv) => owner.qualifyLocalUnit(state, { env: runEnv }));
        verifyArtifact(qualified);
        if (!qualified.qualifiedOnly || !qualified.evidencePath || qualified.artifactSha256 !== artifact.artifactSha256 || qualified.contentSha256 !== artifact.contentSha256) throw new Error("qualification did not bind the packaged artifact");
        artifact = qualified;
      }
      let released = null;
      if (stage === "release") {
        // The qualification receipt the dispatcher carries to publish.yml: the hosted run is bound to these bytes and stages.
        if (directLinux) {
          // GB-29: the direct-origin qualification is written and verified exactly as the hosted side will. Dispatching it needs the publish workflow's `direct` admission input, which is the
          // reserved publication authorization (GC-T22): nothing is dispatched from a direct host until that input exists.
          const written = directQualification();
          throw new Error(`RK_DIRECT_RELEASE_HELD: the direct-origin qualification ${written} was written and verified; a direct host has no broker dispatch adapter, so dispatch publish.yml from main with admission=direct and this file as the qualification input (rightkit#1341); nothing was dispatched from here`);
        }
        requireBrokerHost(executor); // a direct host has no broker receipts to carry: refuse for that reason, not for the missing receipts
        const qualification = writeQualification({ report, artifact, unit, commit, tree, runtime, executor });
        selfCheck(qualification);
        // GB-07: the default release runs the trusted installed coordinator IN this process (loadInGatePipeline: pinned to the gate's own installed bytes, never a file under the snapshot or the checkout);
        // a coordinator that cannot be loaded starts nothing. An injected releaser (a test, or another route) owns its own coordinator.
        released = await stageEnv(stage, async (runEnv) => (releaser ?? releaseUnit)({ unit, root, checkout: source?.checkout ?? root, commit, tree, executor, env: runEnv, artifact, qualification, platform, out,
          ...(releaser ? {} : { pipeline: await loadPipeline({ root: source ? root : null, snapshotsRoot: managedSnapshotsRoot({ env: runEnv, platform }), pathApi: platform === "win32" ? path.win32 : path.posix }) }) }));
      }
      if (stageGuard && !(await stageGuard.end(stage))) throw new Error(`RK_CHECK_ERROR: the ${stage} stage's result covers no known bytes (a snapshot byte changed, or a write is outside the ledger)`);
      if (directLinux && (stage === "compile" || stage === "package")) {
        // The stage guard confirmed the snapshot was the commit's bytes at start and at exit; without one a direct origin has no such evidence and records none.
        if (!stageGuard) throw new Error(`a direct Linux origin needs the snapshot stage guard to evidence the ${stage} stage (RK_DIRECT_ORIGIN_REFUSED)`);
        let command = `${stage} ${unit.kind}:${unit.name}`;
        try { command = (stageCommands({ unit, root, platform })[stage] ?? []).map(describeCommand).join("; ") || command; } catch { /* the stage name alone identifies the command */ }
        directStages[stage] = directStageEvidence({ stage, commit, tree, command, ...(stage === "package" ? { outputSha256: artifact.artifactSha256 } : {}) });
      }
      report.stages[stage] = { ok: true, ...(stage === "compile" && compileTests ? { tests: compileTests } : {}), ...(stage === "package" || stage === "qualify" ? { artifactFile: artifact.artifactFile, artifactSha256: artifact.artifactSha256, ...(artifact.contentSha256 ? { contentSha256: artifact.contentSha256 } : {}) } : {}), ...(receipts[stage] ? { receipts: receipts[stage] } : {}), ...(released ?? {}) };
      save();
      out(`rightkit-gate: [${stage}] ${unit.kind}:${unit.name} passed`);
    }
    if (directLinux && !stages.includes("release")) {
      currentStage = "qualify";
      const qualification = directQualification();
      out(`rightkit-gate: [qualify] ${unit.kind}:${unit.name} direct-origin qualification ${qualification} verified locally; nothing was dispatched`);
    }
    if (ciProof) {
      currentStage = "compile";
      if (state && owner) { await owner.closeLocalUnit(state); state = null; }
      const proof = JSON.stringify(makeCiCompileProof({ commit, tree, receipts: receipts.compile }));
      verifyCiCompileProof(proof, { sha: commit, scope: "rust:rightkit-decimal", git: gitAt });
      const fd = fs.openSync(ciProofOut, "wx", 0o600);
      try { fs.writeFileSync(fd, `${proof}\n`); fs.closeSync(fd); }
      catch (error) { try { fs.closeSync(fd); } catch {} try { fs.unlinkSync(ciProofOut); } catch {} throw error; }
      out(`rightkit-gate: [compile] CI proof ${ciProofOut} verified locally`);
    }
    if (attested && !ciProof && !stages.includes("release")) {
      // --to qualify on a broker host: the qualification is written beside the artifact and verified as the hosted run will, and no upload exists.
      currentStage = "qualify";
      const qualification = writeQualification({ report, artifact, unit, commit, tree, runtime, executor });
      selfCheck(qualification);
      out(`rightkit-gate: [qualify] ${unit.kind}:${unit.name} qualification ${qualification} verified locally; nothing was dispatched`);
    }
    return 0;
  } catch (error) {
    if (currentStage) { report.stages[currentStage] = { ok: false }; save(); }
    err(`rightkit-gate: unit ${selector} stopped: ${error.message}`);
    return 1;
  } finally {
    const started = performance.now();
    try { if (state && owner) await owner.closeLocalUnit(state); }
    finally { process[Symbol.for("rightkit.releaseTiming")] = { generatorCloseMs: performance.now() - started, generatorEndEpochMs: performance.timeOrigin + performance.now() }; }
  }
}
