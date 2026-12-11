import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import { CONTRACT_FILE, archiveIdentity, archiveOfSeal, verifyReleaseReceipts } from "./legacy-contract-receipt.mjs";
import { contractJobNonce } from "./gate-seam.mjs";
import { verifyPublicationClaim } from "./receipt-signature.mjs";
import { APP_ACCEPTANCE_VERDICT_SCHEMA, RETIRED_TWELVE_LINE_SCHEMA, admitAppAcceptanceResult, appJudgeFileHashes } from "./app-acceptance-admission.mjs";
import { execFileSync, spawnSync } from "node:child_process";
import { locateGate } from "./gate/go-door.mjs";

export const GO_GATE_RESULT_SCHEMA = "rustright.gate-result/1";

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const defaultTreeOf = (commit) => String(execFileSync("git", ["-C", path.dirname(CONTRACT_FILE), "rev-parse", `${commit}^{tree}`], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], windowsHide: true })).trim();
const PLATFORM_OF = Object.freeze({ mac: "darwin", dell: "win32" });
const stepIdOf = (label) => String(label).split(":")[0];

export function admitGateRelease({ receipt, readJob, archiveBytes, commit, pipeline, sealed, contractSha256, budgetsSha256, runnerSha256, runnerFiles, waivers = [], manifestBytes = null, sourceBytes = null }) {
  const problems = [];
  const facts = { host: receipt?.host ?? null, version: receipt?.gate?.version ?? null, sealedSha256: receipt?.gate?.sealedSha256 ?? null, archiveSha256: null, jobsListed: 0, jobsVerified: 0, signedSteps: [], nnBasis: receipt?.nnBasis ?? null };
  const platform = PLATFORM_OF[receipt?.host];
  const pins = platform ? pipeline?.attestation?.[platform] : null;
  if (!platform) problems.push(`the receipt is from ${JSON.stringify(receipt?.host)}, not a host this repository names`);
  else if (!pins || typeof pins.publicKey !== "string" || typeof pins.keyId !== "string" || typeof pins.host !== "string" || typeof pins.brokerDigest !== "string") problems.push(`ci/rk-pipeline.json has no complete attestation.${platform} (publicKey, keyId, host, brokerDigest)`);
  let archive = null;
  try { archive = archiveIdentity(archiveBytes); facts.archiveSha256 = archive.sha256; } catch (e) { problems.push(`the archive in question cannot be hashed (${e.message})`); }
  if (receipt?.gate?.kind !== "candidate") problems.push(`the receipt is a ${JSON.stringify(receipt?.gate?.kind)} gate's, not a candidate's: only a candidate's receipt names the archive it was installed from`);
  problems.push(...verifyReleaseReceipts(receipt, null, { commit, contractSha256, runnerSha256, budgetsSha256, runnerFiles, waivers, sealedSha256: receipt?.gate?.sealedSha256 ?? null, brokerRuntimeDigest: pins?.brokerDigest ?? null, archive: archive ?? { sha256: null, integrity: null } }).problems);
  if (!manifestBytes || !sourceBytes) problems.push("the tested gate's manifest and source record were not handed over, so nothing ties the archive to the seal but the receipt's own statement");
  else {
    const linked = archiveOfSeal({ sealedSha256: receipt?.gate?.sealedSha256, manifestBytes, sourceBytes });
    for (const p of linked.problems) problems.push(`seal to archive: ${p}`);
    if (linked.ok && archive && (linked.archive.sha256 !== archive.sha256 || linked.archive.integrity !== archive.integrity)) problems.push(`seal to archive: the tested gate was installed from the archive ${linked.archive.sha256}, the archive in question is ${archive.sha256}`);
    if (linked.ok && receipt?.gate?.version !== undefined && linked.archive.version !== receipt.gate.version) problems.push(`seal to archive: the source record is for version ${linked.archive.version}, the receipt says ${receipt.gate.version}`);
  }
  if (!commit) problems.push("no release commit was given");
  const jobs = Array.isArray(receipt?.jobs) ? receipt.jobs : null;
  if (typeof receipt?.runId !== "string" || !/^[0-9a-f]{64}$/.test(receipt.runId)) problems.push("the receipt carries no run id, so its jobs cannot be tied to it");
  if (!jobs) problems.push("the receipt lists no broker jobs (jobs is missing)");
  else if (jobs.length === 0) problems.push("the receipt lists no broker job at all: nothing in it is signed");
  const verified = [];
  for (const [i, job] of (jobs ?? []).entries()) {
    facts.jobsListed += 1;
    const name = `job ${job?.requestId ?? `#${i + 1}`} (${job?.step})`;
    if (typeof job?.requestId !== "string" || !job.requestId) continue;
    if (!/^[A-Za-z0-9._-]{1,128}$/.test(job.requestId)) { problems.push(`${name}: its job id cannot name a file`); continue; }
    if (typeof job.claimSha256 !== "string") { problems.push(`${name}: it carries no publication claim (its broker made none), so nothing about it may be checked here`); continue; }
    let bytes; try { bytes = readJob(job.requestId); } catch (e) { problems.push(`${name}: its claim is not in the bundle (${e.code ?? e.message})`); continue; }
    if (sha256(bytes) !== job.claimSha256) { problems.push(`${name}: the claim in the bundle is not the one listed (sha256 differs)`); continue; }
    let doc; try { doc = JSON.parse(String(bytes)); } catch { problems.push(`${name}: its claim is not JSON`); continue; }
    if (Object.keys(doc ?? {}).some((k) => k !== "id" && k !== "publication")) { problems.push(`${name}: the bundle holds more than the claim (only id and publication may be handed over)`); continue; }
    let payload;
    try { payload = verifyPublicationClaim(doc, pins, job.requestId); } catch (e) { problems.push(`${name}: ${e.code ? `${e.code}: ` : ""}${e.message}`); continue; }
    let want = null; try { want = contractJobNonce({ runId: receipt.runId, sealedSha256: receipt.gate?.sealedSha256, step: job.step, call: job.call }); } catch {  }
    if (want === null || payload.nonce !== want) { problems.push(`${name}: the nonce the broker signed is not this run's for this gate, step and call`); continue; }
    facts.jobsVerified += 1; verified.push({ label: job.step, name, payload });
  }
  facts.signedSteps = [...new Set(verified.map((v) => stepIdOf(v.label)))].sort();
  const launches = Array.isArray(sealed?.signedLaunches) ? sealed.signedLaunches : null;
  facts.launchesProven = [];
  if (!launches || launches.length === 0) problems.push("this checkout's contract-nn.json seals no launches that must show signed jobs (signedLaunches)");
  else for (const launch of launches) {
    const mine = verified.filter((v) => v.label === launch.label);
    const where = `launch ${launch.label}`;
    if (!mine.length) { problems.push(`${where} cannot be served from a cache and shows no verified broker job`); continue; }
    const bad = [];
    for (const v of mine) {
      const exit = v.payload.result?.exitCode;
      if (exit !== launch.exitCode) bad.push(`${v.name} ended with exit ${exit ?? "(not stated)"}, the launch requires ${launch.exitCode}`);
      const word = launch.exitCode === 0 ? "SUCCEEDED" : "FAILED";
      if (v.payload.result?.status !== word) bad.push(`${v.name} ended as ${v.payload.result?.status ?? "(not stated)"}, expected ${word}`);
      if (typeof v.payload.gate?.commit !== "string" || !/^[0-9a-f]{40}$/.test(v.payload.gate.commit)) bad.push(`${v.name} names no commit`);
    }
    const commits = [...new Set(mine.map((v) => v.payload.gate?.commit ?? null))];
    if (commits.length !== 1) bad.push(`its jobs name ${commits.length} different commits`);
    else if (launch.commit === "any" && commits[0] === receipt?.fixtureCommit) bad.push("its jobs ran on the fixture commit, not on a commit made for this launch");
    else if (launch.commit === "fixture" && commits[0] !== receipt?.fixtureCommit) bad.push("its jobs did not run on the fixture commit the receipt states");
    if (!mine.some((v) => Array.isArray(launch.commands) && launch.commands.includes(v.payload.command))) bad.push(`none of its jobs is one of ${(launch.commands ?? []).join(", ")} (found: ${[...new Set(mine.map((v) => String(v.payload.command)))].join(", ")})`);
    if (bad.length) problems.push(...bad.map((b) => `${where}: ${b}`)); else facts.launchesProven.push(launch.label);
  }
  return { ok: problems.length === 0, problems, facts };
}

const treeInRepo = (repoRoot) => (commit) => String(execFileSync("git", ["-C", repoRoot, "rev-parse", `${commit}^{tree}`], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], windowsHide: true })).trim();

// E2 / R4: Rev-5 Go gate admission without legacy signed broker receipts.
// Verifies exact archive SHA-256, exact 40-hex commit and tree SHA, and a green pass from either a
// Go gate result record (schema rustright.gate-result/1) or the installed RustRight `gate` binary.
export function admitGoGateRelease({ archiveBytes, commit, tree = null, result = null, repo = null, env = process.env, platform = process.platform, spawn = spawnSync, exists = fs.existsSync } = {}) {
  const problems = [];
  const facts = { host: result?.host ?? (platform === "darwin" ? "mac" : platform === "win32" ? "dell" : platform), version: result?.version ?? null, sealedSha256: null, archiveSha256: null, jobsListed: 0, jobsVerified: 0, signedSteps: [], nnBasis: "rustright-go-gate-e2" };
  if (!commit || !/^[0-9a-f]{40}$/.test(commit)) problems.push("no 40-hex release commit was given");
  let archive = null;
  try { archive = archiveIdentity(archiveBytes); facts.archiveSha256 = archive.sha256; } catch (e) { problems.push(`the archive in question cannot be hashed (${e.message})`); }
  if (result) {
    if (result.schema !== GO_GATE_RESULT_SCHEMA) problems.push(`unexpected Go gate result schema ${JSON.stringify(result.schema)}`);
    if (result.status !== "pass" && result.final !== "pass") problems.push(`Go gate result status is ${JSON.stringify(result.status ?? result.final)}, expected "pass"`);
    if (result.commit !== commit) problems.push(`Go gate result commit ${JSON.stringify(result.commit)} does not match release commit ${commit}`);
    if (tree && result.tree && result.tree !== tree) problems.push(`Go gate result tree ${result.tree} does not match commit tree ${tree}`);
    if (result.archiveSha256 && archive && result.archiveSha256 !== archive.sha256) problems.push(`Go gate result archiveSha256 ${result.archiveSha256} does not match archive ${archive.sha256}`);
    if (!result.archiveSha256) problems.push("Go gate result does not bind archiveSha256 (E2 requires exact archive identity)");
    const jobs = Array.isArray(result.jobs) ? result.jobs : [];
    facts.jobsListed = jobs.length;
    facts.jobsVerified = jobs.filter((j) => j?.status === "pass").length;
    if (jobs.length > 0 && facts.jobsVerified !== jobs.length) problems.push(`only ${facts.jobsVerified} of ${jobs.length} gate job(s) passed`);
    return { ok: problems.length === 0, problems, facts };
  }
  const gate = locateGate({ env, platform, exists });
  if (!gate) return { ok: false, problems: [...problems, "RustRight gate binary not found on PATH or RK_GATE (E2 admission requires the installed gate)"], facts };
  const targetRepo = repo ? path.resolve(repo) : path.dirname(CONTRACT_FILE);
  const hosted = env.GITHUB_ACTIONS === "true";
  const r = spawn(gate, [hosted ? "ci" : "run", targetRepo, "--to", "build", "--commit", commit, "--json"], { cwd: targetRepo, env, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true });
  if (r.error) return { ok: false, problems: [...problems, `could not start RustRight gate: ${r.error.message}`], facts };
  let reply = null;
  try {
    const last = String(r.stdout ?? "").trim().split(/\r?\n/).reverse().find((l) => l.trim().startsWith("{"));
    reply = last ? JSON.parse(last) : null;
  } catch { reply = null; }
  const st = reply?.status ?? reply?.final;
  if (r.status !== 0 || st !== "pass") problems.push(`installed RustRight gate did not report a cached pass for ${commit} (exit=${r.status}, status=${JSON.stringify(st)})`);
  if (tree && reply?.tree && reply.tree !== tree) problems.push(`installed RustRight gate tree ${reply.tree} does not match commit tree ${tree}`);
  return { ok: problems.length === 0, problems, facts };
}

// `repoRoot`: the RightKit checkout the release commit and the pipeline file belong to, and whose packages/release holds the judge files this admission hashes. Without it, this package's own checkout.
export function admitFromFiles({ receiptFile, archiveFile, commit, pipelineFile = null, treeOf = null, repoRoot = null }) {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const root = repoRoot ? path.resolve(repoRoot) : path.resolve(here, "..", "..");
  const judgeDir = repoRoot ? path.join(root, "packages", "release") : here;
  treeOf ??= repoRoot ? treeInRepo(root) : defaultTreeOf;
  const problems = [];
  if (!receiptFile) problems.push("no contract-test receipt was named");
  if (!archiveFile) problems.push("no package archive was named");
  if (!commit || !/^[0-9a-f]{40}$/.test(commit)) problems.push("no 40-hex release commit was given");
  const read = (label, f, parse) => { try { const b = fs.readFileSync(f); return parse ? JSON.parse(String(b)) : b; } catch (e) { problems.push(`${label} ${f} cannot be read (${e.code ?? e.message})`); return null; } };
  const receipt = receiptFile ? read("the receipt", receiptFile, true) : null;
  const archiveBytes = archiveFile ? read("the archive", archiveFile, false) : null;
  if (receipt && receipt.schema === GO_GATE_RESULT_SCHEMA) {
    if (problems.length) return { ok: false, problems, facts: null };
    let tree = null;
    try { tree = treeOf(commit); } catch (e) { problems.push(`the tree of ${commit} cannot be read (${e.message})`); }
    const admitted = admitGoGateRelease({ archiveBytes, commit, tree, result: receipt, repo: root });
    return { ...admitted, ok: admitted.ok && problems.length === 0, problems: [...problems, ...admitted.problems] };
  }
  const pipeline = read("the pipeline file", pipelineFile ?? path.join(root, "ci", "rk-pipeline.json"), true);
  const sealed = read("contract-nn.json", path.join(here, "contract-nn.json"), true);
  if (problems.length) return { ok: false, problems, facts: null };
  if (receipt.schema === RETIRED_TWELVE_LINE_SCHEMA) return { ok: false, problems: [`the record is a ${RETIRED_TWELVE_LINE_SCHEMA} (the twelve-line fixture acceptance, removed on 30 Nov 2026): a gate release is admitted on a real-app acceptance verdict (${APP_ACCEPTANCE_VERDICT_SCHEMA})`], facts: null };
  if (receipt.schema === APP_ACCEPTANCE_VERDICT_SCHEMA) {
    if (receipt.jobClaims !== "job-claims") return { ok: false, problems: [`the result names its job claims folder as ${JSON.stringify(receipt.jobClaims)}, expected "job-claims"`], facts: null };
    const dir = path.dirname(path.resolve(receiptFile));
    const orNull = (f) => { try { return fs.readFileSync(f); } catch { return null; } };
    const seal = receipt.gateSeal === "gate-seal" ? path.join(dir, "gate-seal") : null;
    let tree = null; try { tree = treeOf(commit); } catch (e) { problems.push(`the tree of ${commit} cannot be read (${e.message})`); }
    const admitted = admitAppAcceptanceResult({ result: receipt, readJob: (id) => fs.readFileSync(path.join(dir, "job-claims", `${id}.json`)), archiveBytes, commit, tree, pipeline, appJudgeFiles: appJudgeFileHashes(judgeDir), appConfigBytes: orNull(path.join(judgeDir, "app-acceptance.json")),
      manifestBytes: seal ? orNull(path.join(seal, "manifest.txt")) : null, sourceBytes: seal ? orNull(path.join(seal, "trusted-gate-source.json")) : null });
    return { ...admitted, ok: admitted.ok && problems.length === 0, problems: [...problems, ...admitted.problems] };
  }
  if (receipt.jobClaims !== "job-claims") return { ok: false, problems: [`the receipt names its job claims folder as ${JSON.stringify(receipt.jobClaims)}, expected "job-claims"`], facts: null };
  const beside = path.dirname(path.resolve(receiptFile));
  const readOrNull = (f) => { try { return fs.readFileSync(f); } catch { return null; } };
  const seal = receipt.gateSeal === "gate-seal" ? path.join(beside, "gate-seal") : null;
  const retired = sealed?.retiredRunner;
  if (!retired || typeof retired.runnerSha256 !== "string" || typeof retired.budgetsSha256 !== "string" || typeof retired.contractSha256 !== "string" || !Array.isArray(retired.runnerFiles)) return { ok: false, problems: ["this checkout's contract-nn.json records no retired runner (retiredRunner), so a contract-test receipt cannot be read"], facts: null };
  const result = admitGateRelease({ manifestBytes: seal ? readOrNull(path.join(seal, "manifest.txt")) : null, sourceBytes: seal ? readOrNull(path.join(seal, "trusted-gate-source.json")) : null, receipt,
    readJob: (id) => fs.readFileSync(path.join(beside, "job-claims", `${id}.json`)), archiveBytes, commit, pipeline, sealed: retired, contractSha256: retired.contractSha256, budgetsSha256: retired.budgetsSha256, runnerSha256: retired.runnerSha256, runnerFiles: retired.runnerFiles,
    waivers: [] });
  return result;
}

export const GATE_PACKAGE = "@rightkit/release";
export const GATE_RECEIPT_ENV = "RK_GATE_CONTRACT_RECEIPT";
export function gateReleaseGuard({ name, archiveFile, commit, env = process.env, admit = admitFromFiles, pipelineFile = null, repoRoot = null }) {
  if (name !== GATE_PACKAGE) return { required: false };
  const receiptFile = env?.[GATE_RECEIPT_ENV];
  if (typeof receiptFile === "string" && receiptFile) {
    const result = admit({ receiptFile, archiveFile, commit, pipelineFile, repoRoot });
    if (!result.ok) throw new Error(`${GATE_PACKAGE} is not published: its gate admission record does not admit this archive (${result.problems.length} problem(s)): ${result.problems.slice(0, 6).join("; ")}${result.problems.length > 6 ? "; ..." : ""}`);
    return { required: true, facts: result.facts };
  }
  // E2 / R4: without a legacy signed receipt, verify directly against the installed RustRight Go gate.
  let archiveBytes = null;
  try { archiveBytes = fs.readFileSync(archiveFile); } catch (e) { throw new Error(`${GATE_PACKAGE} is not published: archive ${archiveFile} cannot be read (${e.code ?? e.message})`); }
  const result = admitGoGateRelease({ archiveBytes, commit, repo: repoRoot, env });
  if (!result.ok) throw new Error(`${GATE_PACKAGE} is not published: Go gate admission failed (${result.problems.length} problem(s)): ${result.problems.slice(0, 6).join("; ")}${result.problems.length > 6 ? "; ..." : ""}`);
  return { required: true, facts: result.facts };
}

export function main(argv = process.argv.slice(2), { out = console.log } = {}) {
  const opt = (name) => { const i = argv.indexOf(name); return i < 0 ? undefined : argv[i + 1]; };
  const goGateMode = argv.includes("--go-gate");
  const known = new Set(["--receipt", "--archive", "--commit", "--pipeline", "--record", "--repo-root", "--go-gate"]);
  for (const a of argv) if (a.startsWith("--") && !known.has(a)) { out(`gate-release-admission REFUSED: unknown option ${a}`); return 64; }
  const problems = [];
  if (!goGateMode && !opt("--receipt")) problems.push("--receipt <contract-test receipt> is required (or pass --go-gate for Rev-5 Go gate admission)");
  if (!opt("--archive")) problems.push("--archive <package archive in question> is required");
  if (!opt("--commit") || !/^[0-9a-f]{40}$/.test(opt("--commit"))) problems.push("--commit <40-hex release commit> is required");
  let result = null;
  if (goGateMode && !problems.length) {
    let archiveBytes = null;
    try { archiveBytes = fs.readFileSync(opt("--archive")); } catch (e) { problems.push(`the archive ${opt("--archive")} cannot be read (${e.code ?? e.message})`); }
    if (!problems.length) {
      result = admitGoGateRelease({ archiveBytes, commit: opt("--commit"), repo: opt("--repo-root") ?? null });
      problems.push(...result.problems);
    }
  } else if (!problems.length || opt("--receipt") || opt("--archive")) { result = admitFromFiles({ receiptFile: opt("--receipt"), archiveFile: opt("--archive"), commit: opt("--commit"), pipelineFile: opt("--pipeline") ?? null, repoRoot: opt("--repo-root") ?? null }); if (!problems.length) problems.push(...result.problems); else problems.push(...result.problems.filter((p) => /cannot be read/.test(p))); }
  if (problems.length) { out(`gate-release-admission REFUSED (${problems.length} problem(s))`); for (const p of problems) out(`  ${p}`); return 1; }
  const f = result.facts;
  if (opt("--record")) fs.writeFileSync(opt("--record"), `${JSON.stringify({ schema: "rightkit.gate-release-admission/1", ok: true, unit: GATE_PACKAGE, version: f.version, archiveSha256: f.archiveSha256, commit: opt("--commit"), host: f.host, sealedSha256: f.sealedSha256, jobsVerified: f.jobsVerified, signedSteps: f.signedSteps, nnBasis: f.nnBasis }, null, 2)}\n`);
  out(`gate-release-admission OK: host ${f.host}, sealed gate ${f.sealedSha256}, archive ${f.archiveSha256}; ${f.jobsVerified} of ${f.jobsListed} listed broker job(s) verified, in step(s) ${(f.signedSteps ?? []).join(", ") || "none named"}; sealed launch(es) proven from signed claims: ${(f.launchesProven ?? []).join(", ") || "none named (an acceptance result: its claims are the release commit's real build)"}`);
  out(`  every other assertion of the verdict rests on: ${f.nnBasis ?? "not stated"} (the signed claims prove those launches ran on that host's broker for this gate, with that command, result and commit; they do not re-derive the rest)`);
  return 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) process.exit(main());

// R2.2 shadow: caller must supply the retained request and verified payload hash.
// Does not satisfy the legacy release admission or authorize publication.
export { verifyConsolidatedPublicationClaim as verifyConsolidatedGateClaim } from "./receipt-signature.mjs";
