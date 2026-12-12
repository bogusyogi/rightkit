import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { locateGate } from "./gate/go-door.mjs";

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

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

export function admitStoredGateRelease({ archiveFile, commit, repo = process.cwd(), workspace = null, version = null, env = process.env, platform = process.platform, spawn = spawnSync, spawnTar = spawnSync, exists = fs.existsSync, readFile = fs.readFileSync, treeOf = treeInfo, timeoutMs = STORED_TIMEOUT_MS } = {}) {
  const facts = { host: platform === "darwin" ? "mac" : platform === "win32" ? "dell" : platform, version: null, archiveSha256: null, commit: commit ?? null, tree: null, to: "package", workspace, step: null, rel: null, storedFile: null };
  const refuse = (...problems) => ({ ok: false, problems, facts });
  if (typeof commit !== "string" || !/^[0-9a-f]{40}$/.test(commit)) return refuse(`the release commit must be a full 40-hex commit id, not ${JSON.stringify(commit ?? null)}`);
  if (!archiveFile) return refuse("no package archive was named");
  let archiveBytes;
  try { archiveBytes = readFile(archiveFile); } catch (e) { return refuse(`the archive ${archiveFile} cannot be read (${e.code ?? e.message})`); }
  facts.archiveSha256 = sha256(archiveBytes);

  const gate = locateGate({ env, platform, exists });
  if (!gate) return refuse("the RustRight gate is not installed on this host (set RK_GATE, or put gate on PATH): nothing was asked of it, and the old gate is not used in its place");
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
