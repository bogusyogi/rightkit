import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import { CONTRACT_FILE, archiveIdentity, archiveOfSeal, verifyReleaseReceipts } from "./legacy-contract-receipt.mjs";
import { contractJobNonce } from "./gate-seam.mjs";
import { verifyPublicationClaim } from "./receipt-signature.mjs";
import { APP_ACCEPTANCE_VERDICT_SCHEMA, RETIRED_TWELVE_LINE_SCHEMA, admitAppAcceptanceResult, appJudgeFileHashes } from "./app-acceptance-admission.mjs";
import { execFileSync, spawnSync } from "node:child_process";
import { locateManagedGate } from "./gate/go-door.mjs";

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

// bogusyogi/rightkit#2242, #2243, #2244 (orthic#36, RK-03): admission reads the gate's own `gate stored` reply, the
// authoritative record of what the gate kept for one commit: Class A passed, every output a step declared is in the
// gate's store, with the SHA-256 of each file. The gate is started once, for `stored` only: that command reads the
// verdict and the store and runs nothing, so admission never starts a build, a check or a CI run. The reply carries
// no tree: a commit names its tree and the gate keys its verdict by the commit, so the binding is the exact 40-hex
// commit. The tree the record carries is information only.
const HEX64 = /^[0-9a-f]{64}$/;
const STORED_TIMEOUT_MS = 60_000;
const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const treeInfo = (repo, commit) => { try { return treeInRepo(repo)(commit); } catch { return null; } };

// The name and version of the package inside an archive, read the way publish-local-npm.mjs reads it.
function packedManifest(archiveFile, spawn) {
  const r = spawn("tar", ["-xzOf", path.basename(archiveFile), "package/package.json"], { cwd: path.dirname(path.resolve(archiveFile)), encoding: "utf8", maxBuffer: 1 << 24, windowsHide: true });
  try { return r.status === 0 ? JSON.parse(String(r.stdout ?? "")) : null; } catch { return null; }
}

export function admitStoredGateRelease({ archiveFile, commit, repo = process.cwd(), workspace = null, version = null, env = process.env, platform = process.platform, spawn = spawnSync, spawnTar = spawnSync, exists = fs.existsSync, homedir = os.homedir, managedGate = locateManagedGate, readFile = fs.readFileSync, treeOf = treeInfo, timeoutMs = STORED_TIMEOUT_MS } = {}) {
  const facts = { host: platform === "darwin" ? "mac" : platform === "win32" ? "dell" : platform, version: null, archiveSha256: null, commit: commit ?? null, tree: null, to: "package", workspace, step: null, rel: null, storedFile: null };
  const refuse = (...problems) => ({ ok: false, problems, facts });
  if (typeof commit !== "string" || !/^[0-9a-f]{40}$/.test(commit)) return refuse(`the release commit must be a full 40-hex commit id, not ${JSON.stringify(commit ?? null)}`);
  if (!archiveFile) return refuse("no package archive was named");
  let archiveBytes;
  try { archiveBytes = readFile(archiveFile); } catch (e) { return refuse(`the archive ${archiveFile} cannot be read (${e.code ?? e.message})`); }
  facts.archiveSha256 = sha256(archiveBytes);

  const located = managedGate({ env, platform, exists, homedir });
  if (!located.gate) return refuse(`${located.problem}: nothing was asked of it, and the old gate is not used in its place`);
  const gate = located.gate;
  const root = path.resolve(repo);
  const r = spawn(gate, ["stored", root, "--commit", commit, "--to", "package", ...(workspace ? ["--workspace", workspace] : [])], { cwd: root, env, encoding: "utf8", maxBuffer: 1 << 26, timeout: timeoutMs, windowsHide: true });
  if (r.error) return refuse(`\`gate stored\` could not be run (${r.error.code ?? r.error.message})`);
  let reply = null;
  try { reply = JSON.parse(String(r.stdout ?? "").trim()); } catch { reply = null; }
  if (!isObject(reply)) return refuse(`\`gate stored\` gave no JSON document on stdout (exit ${r.status})`);
  const problems = [];
  if (r.status !== 0) problems.push(`\`gate stored\` exited ${r.status}: Class A did not pass for the commit, or a declared output is not kept`);
  if (reply.commit !== commit) problems.push(`\`gate stored\` answered for commit ${JSON.stringify(reply.commit ?? null)}, not ${commit}`);
  if (reply.to !== "package") problems.push(`\`gate stored\` answered for stage ${JSON.stringify(reply.to ?? null)}, not "package"`);
  if (reply.class_a !== "pass") problems.push(`Class A for ${commit} is ${JSON.stringify(reply.class_a ?? null)}, not "pass"`);
  const spaces = isObject(reply.workspaces) ? reply.workspaces : null;
  if (!spaces || Object.keys(spaces).length === 0) return refuse(...problems, "`gate stored` lists no workspace");
  const selected = workspace ? [workspace] : Object.keys(spaces);
  const entries = [];
  for (const id of selected) {
    const space = spaces[id];
    if (!isObject(space)) { problems.push(`\`gate stored\` lists no workspace ${JSON.stringify(id)}`); continue; }
    if (!Array.isArray(space.not_stored) || !Array.isArray(space.stored)) { problems.push(`workspace ${id}: \`gate stored\` gave no stored and not_stored lists`); continue; }
    if (space.not_stored.length) problems.push(`workspace ${id}: the gate keeps no output for step(s) ${space.not_stored.map(String).join(", ")}`);
    for (const s of space.stored) {
      if (!isObject(s) || typeof s.step !== "string" || typeof s.folder !== "string" || !path.isAbsolute(s.folder) || !isObject(s.sha256)) { problems.push(`workspace ${id}: a stored entry is not {step, folder (absolute), sha256}`); continue; }
      for (const [rel, digest] of Object.entries(s.sha256)) {
        if (typeof digest !== "string" || !HEX64.test(digest)) { problems.push(`workspace ${id}, step ${s.step}: ${rel} has no SHA-256 (${JSON.stringify(digest)})`); continue; }
        entries.push({ workspace: id, step: s.step, rel, folder: s.folder, digest });
      }
    }
  }
  if (!entries.length) problems.push("`gate stored` lists no stored output at all: a passing Class A with nothing stored admits no archive");
  const matches = entries.filter((e) => e.digest === facts.archiveSha256);
  if (!matches.length) problems.push(`stale or foreign archive: no output the gate stored for ${commit} has the SHA-256 ${facts.archiveSha256}`);
  else if (matches.length > 1) problems.push(`the archive's SHA-256 ${facts.archiveSha256} is stored more than once (${matches.map((m) => `${m.workspace}/${m.step}/${m.rel}`).join(", ")}): the output it came from is not one`);
  if (problems.length) return refuse(...problems);

  const [hit] = matches;
  Object.assign(facts, { workspace: hit.workspace, step: hit.step, rel: hit.rel });
  const storedFile = path.resolve(hit.folder, hit.rel);
  const inside = path.relative(path.resolve(hit.folder), storedFile);
  if (!inside || inside.split(path.sep)[0] === ".." || path.isAbsolute(inside)) return refuse(`the stored path ${hit.rel} is not a file inside the gate's folder for the step`);
  facts.storedFile = storedFile;
  let kept;
  try { kept = readFile(storedFile); } catch (e) { return refuse(`the gate's stored copy ${storedFile} cannot be read (${e.code ?? e.message})`); }
  const keptSha256 = sha256(kept);
  if (keptSha256 !== hit.digest || keptSha256 !== facts.archiveSha256) return refuse(`the gate's stored copy ${storedFile} has the SHA-256 ${keptSha256}, not the ${hit.digest} the gate recorded and the ${facts.archiveSha256} of the archive`);

  const manifest = packedManifest(archiveFile, spawnTar);
  if (!manifest) return refuse(`the archive ${archiveFile} has no readable package/package.json`);
  if (manifest.name !== GATE_PACKAGE) return refuse(`the archive is ${manifest.name}, not ${GATE_PACKAGE}`);
  if (version !== null && manifest.version !== version) return refuse(`the archive is ${manifest.name}@${manifest.version}, not ${GATE_PACKAGE}@${version}`);
  facts.version = manifest.version;
  facts.tree = treeOf(root, commit);
  return { ok: true, problems: [], facts };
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
export function gateReleaseGuard({ name, archiveFile, commit, repo = process.cwd(), workspace = null, version = null, env = process.env, admit = admitStoredGateRelease }) {
  if (name !== GATE_PACKAGE) return { required: false };
  const result = admit({ archiveFile, commit, repo, workspace, version, env });
  if (!result.ok) throw new Error(`${GATE_PACKAGE} is not published without the gate's own stored output for this exact archive (GATE-CONTRACT NN31): the gate does not admit it (${result.problems.length} problem(s)): ${result.problems.slice(0, 6).join("; ")}${result.problems.length > 6 ? "; ..." : ""}`);
  return { required: true, facts: result.facts };
}

export function main(argv = process.argv.slice(2), { out = console.log, env = process.env, admit = admitStoredGateRelease } = {}) {
  const opt = (name) => { const i = argv.indexOf(name); return i < 0 ? undefined : argv[i + 1]; };
  const known = new Set(["--archive", "--commit", "--repo", "--workspace", "--version", "--record"]);
  const record = opt("--record");
  // A record from an earlier admission must not outlive a refusal: the uploader reads whatever file this names.
  if (record) fs.rmSync(record, { force: true });
  for (const a of argv) if (a.startsWith("--") && !known.has(a)) { out(`gate-release-admission REFUSED: unknown option ${a}`); return 64; }
  const problems = [];
  if (!opt("--archive")) problems.push("--archive <package archive in question> is required");
  if (!opt("--commit") || !/^[0-9a-f]{40}$/.test(opt("--commit"))) problems.push("--commit <40-hex release commit> is required");
  let result = null;
  if (!problems.length) { result = admit({ archiveFile: opt("--archive"), commit: opt("--commit"), repo: opt("--repo") ?? process.cwd(), workspace: opt("--workspace") ?? null, version: opt("--version") ?? null, env }); problems.push(...result.problems); }
  if (problems.length) { out(`gate-release-admission REFUSED (${problems.length} problem(s))`); for (const p of problems) out(`  ${p}`); return 1; }
  const f = result.facts;
  if (record) fs.writeFileSync(record, `${JSON.stringify({ schema: "rightkit.gate-release-admission/1", ok: true, unit: GATE_PACKAGE, version: f.version, archiveSha256: f.archiveSha256, commit: opt("--commit"), host: f.host, workspace: f.workspace, step: f.step, rel: f.rel, storedFile: f.storedFile, tree: f.tree }, null, 2)}\n`);
  out(`gate-release-admission OK: archive ${f.archiveSha256} is ${f.workspace}/${f.step}/${f.rel} in the gate's store for commit ${f.commit}`);
  out("  the binding is the exact commit and the SHA-256 of the stored bytes; the tree in the record is information, the gate's reply carries none");
  return 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) process.exit(main());

// R2.2 shadow: caller must supply the retained request and verified payload hash.
// Does not satisfy the legacy release admission or authorize publication.
export { verifyConsolidatedPublicationClaim as verifyConsolidatedGateClaim } from "./receipt-signature.mjs";
