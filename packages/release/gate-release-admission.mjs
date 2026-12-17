import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { GO_STAGES, locateManagedGate, verifyManagedGate } from "./gate/go-door.mjs";
import { finalFilesMismatch, hasSignedSealEvidence, unboundSealedFiles } from "./sealed-file-binding.mjs";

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

// bogusyogi/orthic#36 RK-03 condition (b): the commit's own gate.json says which steps of a workspace make a final output. A selected workspace whose
// `package` step has a step that declares no `outputs` leaves the gate nothing to keep for it, so `gate stored` cannot vouch for it: refuse it by name
// whatever the reply lists. A workspace with no `package` step is not asked for an archive and is not refused here; a selected id gate.json does not
// declare is refused, and so is a gate.json that cannot be read or has no workspaces.
const gateJsonAtCommit = (repo, commit) => JSON.parse(String(execFileSync("git", ["-C", repo, "show", `${commit}:gate.json`], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 1 << 24, windowsHide: true })));
export function declaredWithoutOutputs(gateJson, ids) {
  const problems = [];
  const spaces = isObject(gateJson) && Array.isArray(gateJson.workspaces) ? gateJson.workspaces : null;
  if (!spaces) return ["the commit's gate.json declares no workspaces, so no declared step can be checked for outputs"];
  for (const id of ids) {
    const space = spaces.find((w) => isObject(w) && w.id === id);
    if (!space) { problems.push(`workspace ${id}: the commit's gate.json does not declare it`); continue; }
    if (space.package === undefined) continue;
    const steps = Array.isArray(space.package) ? space.package : [space.package];
    steps.forEach((st, i) => {
      const outs = isObject(st) ? st.outputs : undefined;
      if (!Array.isArray(outs) || outs.length === 0 || outs.some((o) => typeof o !== "string" || !o.trim())) problems.push(`workspace ${id}: package step ${i + 1}${isObject(st) && typeof st.cmd === "string" ? ` (${st.cmd})` : ""} declares no outputs in gate.json, so the gate keeps nothing for it`);
    });
  }
  return problems;
}

// The name and version of the package inside an archive, read the way publish-local-npm.mjs reads it.
function packedManifest(archiveFile, spawn) {
  const r = spawn("tar", ["-xzOf", path.basename(archiveFile), "package/package.json"], { cwd: path.dirname(path.resolve(archiveFile)), encoding: "utf8", maxBuffer: 1 << 24, windowsHide: true });
  try { return r.status === 0 ? JSON.parse(String(r.stdout ?? "")) : null; } catch { return null; }
}

// What the gate stored for one commit, read through `gate stored` alone (it runs nothing and reads the store). One function for both callers:
// the archive admission below and the upload gate of an app's sealed release (github-upload-gate.mjs). `early` is true when there is no reply
// to read (no gate, a spawn error, no JSON, no workspace): the entries are then empty. Otherwise `problems` may be non-empty beside `entries`.
// `to` is the stage asked for (default "package"); the reply must be for that stage or a stronger one. `requireOutputs` (default true) is false for the
// preflight stage alone, where a passing check cannot produce build outputs.
const STORED_STAGE_ALIAS = Object.freeze({ check: "preflight", compile: "build" });
export const GATE_STORED_STAGES = Object.freeze(["preflight", "compile", "package"]);
export function readGateStored({ commit, to = "package", requireOutputs = true, repo = process.cwd(), workspace = null, env = process.env, platform = process.platform, spawn = spawnSync, exists = fs.existsSync, homedir = os.homedir, managedGate = locateManagedGate, readFile = fs.readFileSync, timeoutMs = STORED_TIMEOUT_MS } = {}) {
  const early = (...problems) => ({ ok: false, early: true, problems, entries: [], workspaces: [], reply: null });
  if (typeof commit !== "string" || !/^[0-9a-f]{40}$/.test(commit)) return early(`the release commit must be a full 40-hex commit id, not ${JSON.stringify(commit ?? null)}`);
  if (to === "check") to = "preflight";
  if (to === "build") to = "compile";
  if (!GATE_STORED_STAGES.includes(to)) return early(`the stage must be one of ${GATE_STORED_STAGES.join(", ")}, not ${JSON.stringify(to ?? null)}`);
  if (workspace !== null && (typeof workspace !== "string" || !workspace.trim())) return early("the selected workspace must be a nonempty string");
  // Compare only stored stages in RustRight's vocabulary. Dispatch does not prove a build.
  const stages = GATE_STORED_STAGES.map((stage) => GO_STAGES[stage] ?? stage);
  const target = GO_STAGES[to] ?? to;
  const located = managedGate({ env, platform, exists, homedir });
  if (!located.gate) return early(`${located.problem}: nothing was asked of it, and the old gate is not used in its place`);
  const gate = located.gate;
  // The same check the door makes (RK-01): the file in the RustRight folder answers only when it reports the pinned commit.
  const identity = verifyManagedGate(gate, { spawn, env, readFile });
  if (identity.problem) return early(`the gate is not the pinned one: ${identity.problem}`);
  const root = path.resolve(repo);
  const r = spawn(gate, ["stored", root, "--commit", commit, "--to", target, ...(workspace ? ["--workspace", workspace] : [])], { cwd: root, env, encoding: "utf8", maxBuffer: 1 << 26, timeout: timeoutMs, windowsHide: true });
  if (r.error) return early(`\`gate stored\` could not be run (${r.error.code ?? r.error.message})`);
  let reply = null;
  try { reply = JSON.parse(String(r.stdout ?? "").trim()); } catch { reply = null; }
  if (!isObject(reply)) return early(`\`gate stored\` gave no JSON document on stdout (exit ${r.status})`);
  const problems = [];
  if (r.status !== 0) problems.push(`\`gate stored\` exited ${r.status}: Class A did not pass for the commit, or a declared output is not kept`);
  if (reply.commit !== commit) problems.push(`\`gate stored\` answered for commit ${JSON.stringify(reply.commit ?? null)}, not ${commit}`);
  // The gate may say its build stage `build` or `compile`, and its first stage `preflight` or `check`.
  const answered = STORED_STAGE_ALIAS[reply.to] ?? reply.to;
  if (stages.indexOf(answered) < stages.indexOf(target)) problems.push(`\`gate stored\` answered for stage ${JSON.stringify(reply.to ?? null)}, not ${JSON.stringify(to)}${to === "package" ? "" : " or a stronger one"}`);
  if (reply.class_a !== "pass") problems.push(`Class A for ${commit} is ${JSON.stringify(reply.class_a ?? null)}, not "pass"`);
  // gate 0.6.0 (STAGE-CONTRACTS section 3, OD-10): from the build stage on, the reply carries the build.json and test.json digests and every required test passed.
  let digests = null;
  if (target !== "preflight") {
    for (const key of ["build_digest", "test_digest"]) if (typeof reply[key] !== "string" || !HEX64.test(reply[key])) problems.push(`\`gate stored\` gave no SHA-256 ${key} (${JSON.stringify(reply[key] ?? null)})`);
    if (reply.tests_status !== "pass") problems.push(`tests_status for ${commit} is ${JSON.stringify(reply.tests_status ?? null)}, not "pass": every required test must have passed`);
    digests = { build_digest: reply.build_digest, test_digest: reply.test_digest, tests_status: reply.tests_status };
  }
  const spaces = isObject(reply.workspaces) ? reply.workspaces : null;
  if (!spaces || Object.keys(spaces).length === 0) return { ...early(...problems, "`gate stored` lists no workspace"), reply };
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
  if (requireOutputs && !entries.length) problems.push("`gate stored` lists no stored output at all: a passing Class A with nothing stored admits no archive");
  return { ok: problems.length === 0, early: false, problems, entries, workspaces: selected.slice().sort(), digests, reply };
}

// An app's sealed release names what the gate stored for its commit (orthic#36 RK-03, "bind admitted inputs to final bytes"): the manifest's
// gateAdmission is { commit, to, entries: [{ workspace, step, rel, sha256 }] } for direct gate-stored outputs, or with
// `binding: "producer" | "commit-qualified"` + `workspaces` for post-gate signed desktop releases whose final signed .dmg/.exe/.sig files
// are verified via signing/notarization receipts + installed QA rather than stored inside the build gate (OD-10 / S15).
// A reply that is not a clean pass has no record: a seal made then carries none.
const entryKey = (e) => `${e.workspace}/${e.step}/${e.rel}`;
const byKey = (a, b) => (entryKey(a) < entryKey(b) ? -1 : entryKey(a) > entryKey(b) ? 1 : 0);
const SEAL_ADMISSION_STAGES = new Set(["compile", "package"]);
const normalizedWorkspaces = (stored) => {
  if (Array.isArray(stored?.workspaces) && stored.workspaces.length > 0) return [...new Set(stored.workspaces.map(String))].sort();
  if (isObject(stored?.reply?.workspaces)) return Object.keys(stored.reply.workspaces).sort();
  return [];
};
const recordDigests = (stored) => (stored.digests ? { build_digest: stored.digests.build_digest, test_digest: stored.digests.test_digest, tests_status: stored.digests.tests_status } : {});
// A record that carries the build.json and test.json digests holds only while the gate still reports the same ones.
const digestRefusal = (sealed, fresh) => {
  for (const key of ["build_digest", "test_digest"]) {
    if (sealed[key] !== undefined && sealed[key] !== fresh?.digests?.[key]) return `the gate's ${key} for the commit is not the one the release was sealed against (sealed ${sealed[key]}, now ${fresh?.digests?.[key] ?? "none"})`;
  }
  return sealed.tests_status !== undefined && sealed.tests_status !== "pass" ? `the sealed release's gateAdmission has tests_status ${JSON.stringify(sealed.tests_status)}, not "pass"` : null;
};
export function gateAdmissionRecord({ commit, stored, to = null, allowEmptyOutputs = false } = {}) {
  if (!stored || stored.ok !== true) return null;
  const rawEntries = Array.isArray(stored.entries) ? stored.entries : [];
  const entries = rawEntries.map((e) => ({ workspace: e.workspace, step: e.step, rel: e.rel, sha256: e.digest })).sort(byKey);
  if (!allowEmptyOutputs) {
    if (!entries.length) return null;
    return { commit, to: "package", entries, ...recordDigests(stored) };
  }
  const stage = to === "build" ? "compile" : (to ?? (stored.reply?.to === "build" ? "compile" : "package"));
  if (!SEAL_ADMISSION_STAGES.has(stage)) return null;
  const workspaces = normalizedWorkspaces(stored);
  if (!workspaces.length) return null;
  return {
    commit,
    to: stage,
    binding: entries.length > 0 ? "producer" : "commit-qualified",
    workspaces,
    entries,
    ...recordDigests(stored),
  };
}

// The refusal (a sentence) when a sealed manifest's gateAdmission does not hold, or null. `readStored` is asked only after the manifest's own claim is
// well formed and names `commit`, and only once: it is `gate stored` and nothing else.
// - Default / legacy (`binding` omitted or `"stored-outputs"`): requires `to === "package"`, non-empty `entries`, and binds every `files` digest.
// - `"producer"`: requires signed seal evidence (`hasSignedSealEvidence(manifest)`), `to` in `"compile"|"package"`, exact workspaces + stored
//   producer digests, and binds `manifest.producer.files` (never expecting final signed .dmg/.exe/.sig to appear in `gate stored`).
// - `"commit-qualified"`: requires signed seal evidence (`hasSignedSealEvidence(manifest)`), `to` in `"compile"|"package"`, exact workspaces with
//   `class_a === "pass"` and zero `not_stored` steps, and zero stored outputs (when `.gate.toml` build/package steps declare no `outputs`).
export function gateAdmissionRefusal({ gateAdmission, commit, readStored, files, manifest } = {}) {
  if (!isObject(gateAdmission)) return "the sealed release carries no gateAdmission, so nothing ties its bytes to what the gate stored for a qualified commit; run `right-release admit-seal` after the gate run for this commit has passed";
  if (gateAdmission.commit !== commit) return `the sealed release's gateAdmission is for commit ${JSON.stringify(gateAdmission.commit ?? null)}, the checkout is at ${commit}`;
  const binding = gateAdmission.binding ?? "stored-outputs";
  if (!["stored-outputs", "producer", "commit-qualified"].includes(binding)) {
    return `the sealed release's gateAdmission has unsupported binding ${JSON.stringify(binding)}`;
  }
  const finalProblem = finalFilesMismatch(manifest);
  if (finalProblem) return finalProblem;

  if (binding === "stored-outputs") {
    if (gateAdmission.to !== "package") return `the sealed release's gateAdmission is for stage ${JSON.stringify(gateAdmission.to ?? null)}, not "package"`;
    const sealed = gateAdmission.entries;
    if (!Array.isArray(sealed) || sealed.length === 0) return "the sealed release's gateAdmission lists no stored entry";
    for (const e of sealed) if (!isObject(e) || typeof e.workspace !== "string" || typeof e.step !== "string" || typeof e.rel !== "string" || typeof e.sha256 !== "string" || !HEX64.test(e.sha256)) return "the sealed release's gateAdmission has an entry that is not { workspace, step, rel, sha256 (64-hex) }";
    const fresh = readStored({ commit });
    if (!fresh || fresh.ok !== true) return `the gate does not report the stored output of ${commit} now: ${(fresh?.problems ?? ["no answer"]).slice(0, 4).join("; ")}`;
    const stale = digestRefusal(gateAdmission, fresh);
    if (stale) return stale;
    const now = new Map(fresh.entries.map((e) => [entryKey(e), e.digest]));
    const then = new Map(sealed.map((e) => [entryKey(e), e.sha256]));
    const changed = [...then].filter(([k, d]) => now.has(k) && now.get(k) !== d).map(([k]) => k);
    const gone = [...then.keys()].filter((k) => !now.has(k));
    const added = [...now.keys()].filter((k) => !then.has(k));
    if (changed.length || gone.length || added.length) return `the gate's stored output for ${commit} is not the one the release was sealed against (changed digest: ${changed.join(", ") || "none"}; no longer stored: ${gone.join(", ") || "none"}; newly stored: ${added.join(", ") || "none"})`;
    if (files !== undefined) {
      const loose = unboundSealedFiles(files, now.values());
      if (loose.length || !Array.isArray(files) || files.length === 0) return `the sealed file(s) ${loose.join(", ") || "(none listed)"} are not output the gate stored for ${commit}; bytes the gate did not produce are not admitted`;
    }
    return null;
  }

  if (!SEAL_ADMISSION_STAGES.has(gateAdmission.to)) {
    return `the sealed release's gateAdmission is for stage ${JSON.stringify(gateAdmission.to ?? null)}, not "compile" or "package"`;
  }
  if (!hasSignedSealEvidence(manifest)) {
    return `gateAdmission binding ${JSON.stringify(binding)} is valid only for a signed sealed release carrying verified signing receipts; unsigned seals must bind every sealed file to gate stored`;
  }
  const sealedWorkspaces = gateAdmission.workspaces;
  if (!Array.isArray(sealedWorkspaces) || sealedWorkspaces.length === 0 || sealedWorkspaces.some((w) => typeof w !== "string" || !w.trim())) {
    return "the sealed release's gateAdmission lists no qualified workspaces";
  }
  const sealed = gateAdmission.entries;
  if (!Array.isArray(sealed)) return "the sealed release's gateAdmission entries must be an array";
  if (binding === "producer") {
    if (sealed.length === 0) return "the sealed release's producer gateAdmission lists no stored entry";
    for (const e of sealed) if (!isObject(e) || typeof e.workspace !== "string" || typeof e.step !== "string" || typeof e.rel !== "string" || typeof e.sha256 !== "string" || !HEX64.test(e.sha256)) return "the sealed release's gateAdmission has an entry that is not { workspace, step, rel, sha256 (64-hex) }";
    const producerFiles = manifest?.producer?.files;
    if (!Array.isArray(producerFiles) || producerFiles.length === 0) {
      return "the sealed release carries producer gateAdmission but lists no producer.files to bind";
    }
  } else {
    if (sealed.length !== 0) return "commit-qualified gateAdmission must carry empty entries (use binding \"producer\" when gate stored outputs exist)";
    if (Array.isArray(manifest?.producer?.files) && manifest.producer.files.length > 0) {
      return "the sealed release lists producer.files under commit-qualified admission without stored producer digests; re-run `right-release admit-seal`";
    }
  }

  const fresh = readStored({ commit, to: gateAdmission.to, requireOutputs: binding === "producer" });
  if (!fresh || fresh.ok !== true) return `the gate does not report ${commit} qualified at stage ${gateAdmission.to} now: ${(fresh?.problems ?? ["no answer"]).slice(0, 4).join("; ")}`;
  const staleDigest = digestRefusal(gateAdmission, fresh);
  if (staleDigest) return staleDigest;
  const freshWorkspaces = normalizedWorkspaces(fresh);
  const thenWs = new Set(sealedWorkspaces);
  const nowWs = new Set(freshWorkspaces);
  const goneWs = [...thenWs].filter((w) => !nowWs.has(w));
  const addedWs = [...nowWs].filter((w) => !thenWs.has(w));
  if (goneWs.length || addedWs.length) {
    return `the gate's qualified workspaces for ${commit} changed since admission (no longer present: ${goneWs.join(", ") || "none"}; newly present: ${addedWs.join(", ") || "none"})`;
  }

  const freshEntries = Array.isArray(fresh.entries) ? fresh.entries : [];
  if (binding === "commit-qualified") {
    if (freshEntries.length > 0) {
      return `the gate now stores producer output for ${commit} (${freshEntries.map((e) => `${e.workspace}/${e.step}/${e.rel}`).join(", ")}); commit-qualified admission is stale, re-run \`right-release admit-seal\``;
    }
    return null;
  }

  const now = new Map(freshEntries.map((e) => [entryKey(e), e.digest]));
  const then = new Map(sealed.map((e) => [entryKey(e), e.sha256]));
  const changed = [...then].filter(([k, d]) => now.has(k) && now.get(k) !== d).map(([k]) => k);
  const gone = [...then.keys()].filter((k) => !now.has(k));
  const added = [...now.keys()].filter((k) => !then.has(k));
  if (changed.length || gone.length || added.length) return `the gate's stored producer output for ${commit} is not the one the release was sealed against (changed digest: ${changed.join(", ") || "none"}; no longer stored: ${gone.join(", ") || "none"}; newly stored: ${added.join(", ") || "none"})`;
  const looseProducer = unboundSealedFiles(manifest.producer.files, now.values());
  if (looseProducer.length) return `the sealed producer file(s) ${looseProducer.join(", ")} are not output the gate stored for ${commit}; unbound producer bytes are not admitted`;
  return null;
}

export function admitStoredGateRelease({ archiveFile, commit, repo = process.cwd(), workspace = null, version = null, env = process.env, platform = process.platform, spawn = spawnSync, spawnTar = spawnSync, exists = fs.existsSync, homedir = os.homedir, managedGate = locateManagedGate, readFile = fs.readFileSync, readGateJson = gateJsonAtCommit, treeOf = treeInfo, timeoutMs = STORED_TIMEOUT_MS } = {}) {
  const facts = { host: platform === "darwin" ? "mac" : platform === "win32" ? "dell" : platform, version: null, archiveSha256: null, commit: commit ?? null, tree: null, to: "package", workspace, step: null, rel: null, storedFile: null };
  const refuse = (...problems) => ({ ok: false, problems, facts });
  if (typeof commit !== "string" || !/^[0-9a-f]{40}$/.test(commit)) return refuse(`the release commit must be a full 40-hex commit id, not ${JSON.stringify(commit ?? null)}`);
  if (!archiveFile) return refuse("no package archive was named");
  let archiveBytes;
  try { archiveBytes = readFile(archiveFile); } catch (e) { return refuse(`the archive ${archiveFile} cannot be read (${e.code ?? e.message})`); }
  facts.archiveSha256 = sha256(archiveBytes);

  const stored = readGateStored({ commit, repo, workspace, env, platform, spawn, exists, homedir, managedGate, readFile, timeoutMs });
  if (stored.early) return refuse(...stored.problems);
  const { problems, entries } = stored;
  const root = path.resolve(repo);
  let declared = null;
  try { declared = readGateJson(root, commit); } catch (e) { problems.push(`the commit's gate.json cannot be read (${e.code ?? e.message}), so the steps it declares cannot be checked for outputs`); }
  if (declared !== null) problems.push(...declaredWithoutOutputs(declared, workspace ? [workspace] : Object.keys(isObject(stored.reply?.workspaces) ? stored.reply.workspaces : {})));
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
