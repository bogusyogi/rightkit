// bogusyogi/orthic#36 RK-03: fill the sealed app release's gateAdmission after the gate's run has passed.
//
// `right-release package` seals inside the gate's own package step, before the gate has stored that step's output, so the seal cannot name it
// (build-release.mjs writes gateAdmission only when `gate stored` already answers a clean pass). After the gate's run returns, the sealed manifest
// of the commit is completed here: `gate stored` is asked once for the exact commit and stage ("package"), and its clean reply is written as
// gateAdmission with gateAdmissionRecord. The upload (github-upload-gate.mjs) asks `gate stored` again and compares.
// A reply that is not a clean pass writes nothing: no stored output, no record. A manifest that already has one is never rewritten, and the
// sealed files themselves are never touched (the manifest is not part of the sealed file hashes; verifySealedRelease checks the files).
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { gateAdmissionRecord, readGateStored } from "./gate-release-admission.mjs";
import { unboundSealedFiles } from "./sealed-file-binding.mjs";
import { verifySealedRelease } from "./release-state.mjs";

const FULL_COMMIT = /^[0-9a-f]{40}$/;

/** The sealed release folders of `repo` whose manifest is for `commit` (any commit when null) and has no gateAdmission yet: [{ sealedDir, manifestPath }]. Reads files only. */
export function unfilledSealedReleases({ repo, commit, readdir = fs.readdirSync, readFile = fs.readFileSync, exists = fs.existsSync }) {
  const root = path.join(path.resolve(repo), ".right-release", "sealed");
  const found = [];
  if (!exists(root)) return found;
  const dirs = (dir) => { try { return readdir(dir, { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => path.join(dir, e.name)); } catch { return []; } };
  for (const releaseDir of dirs(root)) {
    for (const sealedDir of dirs(releaseDir)) {
      const manifestPath = path.join(sealedDir, "release-manifest.json");
      let manifest;
      try { manifest = JSON.parse(String(readFile(manifestPath, "utf8"))); } catch { continue; }
      if ((commit === null || manifest?.commit === commit) && manifest?.gateAdmission === undefined) found.push({ sealedDir, manifestPath });
    }
  }
  return found;
}

/**
 * Write gateAdmission into every sealed manifest of `commit` that lacks one, from one `gate stored` reply.
 * Returns { filled: [sealedDir], problems: [string] }. `filled` empty with no problem means there was nothing to fill (the gate is then not asked).
 * `readStored` is `readGateStored` by default; the tests hand in one that drives a stand-in gate (its managedGate and spawn parameters), never RK_GATE.
 */
export function fillGateAdmission({ repo = process.cwd(), commit, readStored = readGateStored, verify = verifySealedRelease } = {}) {
  if (typeof commit !== "string" || !FULL_COMMIT.test(commit)) return { filled: [], problems: [`the release commit must be a full 40-hex commit id, not ${JSON.stringify(commit ?? null)}`] };
  const root = path.resolve(repo);
  const targets = unfilledSealedReleases({ repo: root, commit });
  if (!targets.length) return { filled: [], problems: [] };
  const stored = readStored({ commit, repo: root });
  const record = gateAdmissionRecord({ commit, stored });
  if (!record) return { filled: [], problems: (stored?.problems?.length ? stored.problems : ["`gate stored` gave no clean pass with stored output"]).map((p) => `gate admission not written: ${p}`) };
  const filled = [];
  const problems = [];
  for (const { sealedDir, manifestPath } of targets) {
    try {
      const { manifest } = verify(sealedDir);
      if (manifest.commit !== commit) throw new Error(`sealed manifest is for commit ${manifest.commit}, not ${commit}`);
      const loose = unboundSealedFiles(manifest.files, record.entries.map((e) => e.sha256));
      if (loose.length || !manifest.files?.length) throw new Error(`sealed file(s) ${loose.join(", ") || "(none listed)"} are not output the gate stored for ${commit}`);
      const temp = `${manifestPath}.tmp-${process.pid}`;
      fs.writeFileSync(temp, `${JSON.stringify({ ...manifest, gateAdmission: record }, null, 2)}\n`);
      fs.renameSync(temp, manifestPath);
      filled.push(sealedDir);
    } catch (error) {
      problems.push(`gate admission not written for ${sealedDir}: ${error.message}`);
    }
  }
  return { filled, problems };
}

// `right-release admit-seal [--repo <dir>] [--commit <40-hex>]`: the step after the gate's package run has passed. Exit 0 filled or nothing to fill, 1 not filled.
export function main(argv = process.argv.slice(2), { out = console.log, err = console.error, ...options } = {}) {
  const opt = (name) => { const i = argv.indexOf(name); return i < 0 ? undefined : argv[i + 1]; };
  for (const a of argv) if (a.startsWith("--") && !["--commit", "--repo"].includes(a)) { err(`right-release admit-seal: unknown option ${a}`); return 64; }
  const repo = path.resolve(opt("--repo") ?? process.cwd());
  const commit = opt("--commit") ?? String(spawnSync("git", ["-C", repo, "rev-parse", "HEAD"], { encoding: "utf8", windowsHide: true }).stdout ?? "").trim();
  const result = fillGateAdmission({ repo, commit, ...options });
  for (const dir of result.filled) out(`right-release admit-seal: wrote gateAdmission for ${commit} into ${dir}`);
  for (const p of result.problems) err(`right-release admit-seal: ${p}`);
  if (!result.filled.length && !result.problems.length) out(`right-release admit-seal: no sealed release of ${commit} lacks gateAdmission; the gate was not asked`);
  return result.problems.length ? 1 : 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) process.exit(main());
