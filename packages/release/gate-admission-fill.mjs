import { invokedDirectly } from "./invoked-directly.mjs";
// bogusyogi/orthic#36 RK-03 & P0-3: fill the sealed app release's gateAdmission after the gate's run has passed.
//
// Unsigned seals bind every file in manifest.files directly to `gate stored` (`--to package`, non-empty stored outputs).
// Signed desktop/app seals (`hasSignedSealEvidence(manifest)`) split unsigned gate-built producer outputs (`producer.files[]`)
// from post-gate signed/notarized final artifacts (`final.files[]`, admitted via signing/notarization receipts + installed QA):
// `gate stored --to compile` (or `--to package`) binds producer outputs when stored; with nothing stored there is no record (admission on the commit alone is retired)
// over the exact passing workspaces when `.gate.toml` steps declare no `outputs`.
// A reply that is not a clean pass writes nothing. An existing gateAdmission is never rewritten, and sealed files are untouched.
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { gateAdmissionRecord, readGateStored } from "./gate-release-admission.mjs";
import { finalFilesMismatch, hasSignedSealEvidence, unboundSealedFiles } from "./sealed-file-binding.mjs";
import { verifySealedRelease } from "./release-state.mjs";

const FULL_COMMIT = /^[0-9a-f]{40}$/;
const FILL_STAGES = new Set(["compile", "build", "package"]);

/** The sealed release folders of `repo` whose manifest is for `commit` (any commit when null) and has no gateAdmission yet: [{ sealedDir, manifestPath, signed }]. Reads files only. */
export function unfilledSealedReleases({ repo, commit, includeFilled = false, readdir = fs.readdirSync, readFile = fs.readFileSync, exists = fs.existsSync }) {
  const root = path.join(path.resolve(repo), ".right-release", "sealed");
  const found = [];
  if (!exists(root)) return found;
  const dirs = (dir) => { try { return readdir(dir, { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => path.join(dir, e.name)); } catch { return []; } };
  for (const releaseDir of dirs(root)) {
    for (const sealedDir of dirs(releaseDir)) {
      const manifestPath = path.join(sealedDir, "release-manifest.json");
      let manifest;
      try { manifest = JSON.parse(String(readFile(manifestPath, "utf8"))); } catch { continue; }
      if ((commit === null || manifest?.commit === commit) && (includeFilled || manifest?.gateAdmission === undefined)) {
        found.push({ sealedDir, manifestPath, signed: hasSignedSealEvidence(manifest) });
      }
    }
  }
  return found;
}

/**
 * Write gateAdmission into every sealed manifest of `commit` that lacks one, from one `gate stored` reply per mode.
 * Returns { filled: [sealedDir], problems: [string] }. `filled` empty with no problem means there was nothing to fill (the gate is then not asked).
 * `readStored` is `readGateStored` by default; the tests hand in one that drives a stand-in gate (its managedGate and spawn parameters), never RK_GATE.
 */
export function fillGateAdmission({ repo = process.cwd(), commit, to = null, readStored = readGateStored, verify = verifySealedRelease } = {}) {
  if (typeof commit !== "string" || !FULL_COMMIT.test(commit)) return { filled: [], problems: [`the release commit must be a full 40-hex commit id, not ${JSON.stringify(commit ?? null)}`] };
  if (to !== null && !FILL_STAGES.has(to)) return { filled: [], problems: [`--to must be compile or package, not ${JSON.stringify(to)}`] };
  const root = path.resolve(repo);
  const targets = unfilledSealedReleases({ repo: root, commit });
  if (!targets.length) return { filled: [], problems: [] };

  const unsignedTargets = targets.filter((t) => !t.signed);
  const signedTargets = targets.filter((t) => t.signed);
  const filled = [];
  const problems = [];

  if (unsignedTargets.length) {
    const stored = readStored({ commit, repo: root });
    const record = gateAdmissionRecord({ commit, stored });
    if (!record) {
      for (const p of (stored?.problems?.length ? stored.problems : ["`gate stored` gave no clean pass with stored output"])) {
        problems.push(`gate admission not written: ${p}`);
      }
    } else {
      for (const { sealedDir, manifestPath } of unsignedTargets) {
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
    }
  }

  if (signedTargets.length) {
    const requestedStage = to === "build" ? "compile" : (to ?? "compile");
    const stored = readStored({ commit, repo: root, to: requestedStage, requireOutputs: false });
    const record = gateAdmissionRecord({ commit, stored, to: requestedStage, allowEmptyOutputs: true });
    if (!record) {
      const nothingStored = stored?.ok === true ? [`the gate stored no app output for ${commit}: a signed release is admitted only on the files the gate stored. Build the app in the gate (\`right-release build-app\`, the step the gate derives) and run \`right-release package\` again`] : null;
      for (const p of (stored?.problems?.length ? stored.problems : nothingStored ?? [`\`gate stored --to ${requestedStage}\` gave no clean pass`])) {
        problems.push(`gate admission not written: ${p}`);
      }
    } else {
      for (const { sealedDir, manifestPath } of signedTargets) {
        try {
          const { manifest } = verify(sealedDir);
          if (manifest.commit !== commit) throw new Error(`sealed manifest is for commit ${manifest.commit}, not ${commit}`);
          if (!hasSignedSealEvidence(manifest)) throw new Error("sealed manifest lacks verified signing receipts");
          const mismatch = finalFilesMismatch(manifest);
          if (mismatch) throw new Error(mismatch);

          let producerFiles;
          if (record.binding === "producer") {
            const existing = manifest.producer?.files;
            if (Array.isArray(existing) && existing.length > 0) {
              const loose = unboundSealedFiles(existing, record.entries.map((e) => e.sha256));
              if (loose.length) throw new Error(`sealed producer file(s) ${loose.join(", ")} are not output the gate stored for ${commit}`);
              producerFiles = existing;
            } else {
              producerFiles = record.entries.map((e) => ({
                workspace: e.workspace,
                step: e.step,
                rel: e.rel,
                name: path.basename(e.rel),
                sha256: e.sha256,
              }));
            }
          } else {
            if (Array.isArray(manifest.producer?.files) && manifest.producer.files.length > 0) {
              throw new Error(`sealed manifest lists producer.files but \`gate stored --to ${requestedStage}\` stored no outputs for ${commit}`);
            }
            producerFiles = [];
          }

          const updated = {
            ...manifest,
            producer: { files: producerFiles },
            final: { files: manifest.files },
            gateAdmission: record,
          };
          const temp = `${manifestPath}.tmp-${process.pid}`;
          fs.writeFileSync(temp, `${JSON.stringify(updated, null, 2)}\n`);
          fs.renameSync(temp, manifestPath);
          filled.push(sealedDir);
        } catch (error) {
          problems.push(`gate admission not written for ${sealedDir}: ${error.message}`);
        }
      }
    }
  }

  return { filled, problems };
}

// `right-release admit-seal [--repo <dir>] [--commit <40-hex>] [--to compile|package]`: write gateAdmission after the gate run passed. Exit 0 filled or nothing to fill, 1 not filled.
export function main(argv = process.argv.slice(2), { out = console.log, err = console.error, ...options } = {}) {
  const opt = (name) => { const i = argv.indexOf(name); return i < 0 ? undefined : argv[i + 1]; };
  for (const a of argv) if (a.startsWith("--") && !["--commit", "--repo", "--to"].includes(a)) { err(`right-release admit-seal: unknown option ${a}`); return 64; }
  const repo = path.resolve(opt("--repo") ?? process.cwd());
  const asked = opt("--commit") ?? "HEAD"; // a short id or a branch name is read as its full commit
  const commit = String(spawnSync("git", ["-C", repo, "rev-parse", "--verify", "--quiet", "--end-of-options", `${asked}^{commit}`], { encoding: "utf8", windowsHide: true }).stdout ?? "").trim() || asked;
  const to = opt("--to") ?? null;
  const result = fillGateAdmission({ repo, commit, to, ...options });
  for (const dir of result.filled) out(`right-release admit-seal: wrote gateAdmission for ${commit} into ${dir}`);
  for (const p of result.problems) err(`right-release admit-seal: ${p}`);
  if (!result.filled.length && !result.problems.length && !unfilledSealedReleases({ repo, commit, includeFilled: true }).length) {
    err(`right-release admit-seal: there is no sealed release of ${commit} in ${repo}; seal the release for this commit first`);
    return 1;
  }
  if (!result.filled.length && !result.problems.length) out(`right-release admit-seal: no sealed release of ${commit} lacks gateAdmission; the gate was not asked`);
  return result.problems.length ? 1 : 0;
}

if (invokedDirectly(import.meta.url)) process.exit(main());
