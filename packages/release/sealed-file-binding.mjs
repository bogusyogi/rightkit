import { createHash } from "node:crypto";
import { lstatSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";

// The names of the sealed manifest's files whose SHA-256 is not one of `digests` (the digests the gate stored for the commit).
// A sealed file the gate did not store is bytes the gate did not produce (orthic#36 RK-03, "bind admitted inputs to final bytes").
const HEX64 = /^[0-9a-f]{64}$/;

function lockFailure(name, reason) {
  throw Object.assign(new Error(`release lockfile ${name}: ${reason}`), { code: "RK_LOCKFILE_DRIFT" });
}

function gitBytes(repoRoot, args, name) {
  const result = spawnSync("git", ["--no-replace-objects", ...args], { cwd: repoRoot, maxBuffer: 64 * 1024 * 1024 });
  if (result.status !== 0 || result.error) lockFailure(name, "cannot read selected Git object");
  return result.stdout;
}

// Git owns the inventory, including nested workspaces. Gate snapshots have no .git,
// so read objects in the checkout and compare bytes in the actual source tree.
export function lockfileDigestsForBuild({ repoRoot, sourceRoot = repoRoot, commit }) {
  if (!/^[0-9a-f]{40}$/.test(commit ?? "")) lockFailure("inventory", "requires a full commit id");
  const root = realpathSync.native(sourceRoot);
  const tree = gitBytes(repoRoot, ["ls-tree", "-rz", "--full-tree", commit], "inventory");
  const digests = {};
  const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
  for (const record of tree.toString("utf8").split("\0")) {
    if (!record) continue;
    const tab = record.indexOf("\t");
    const name = record.slice(tab + 1);
    if (!/(^|\/)(Cargo\.lock|pnpm-lock\.yaml)$/.test(name)) continue;
    const [mode, type, oid] = record.slice(0, tab).split(" ");
    if (type !== "blob" || !/^100(644|755)$/.test(mode) || name.includes("\\") || name.split("/").some((p) => !p || p === ".." || p === ".")) {
      lockFailure(name, "expected a regular tracked file");
    }
    const file = path.join(root, name);
    let bytes;
    try {
      if (!lstatSync(file).isFile() || path.relative(file, realpathSync.native(file))) lockFailure(name, "source contains a link or non-file");
      bytes = readFileSync(file);
    } catch (error) {
      if (error.code === "RK_LOCKFILE_DRIFT") throw error;
      lockFailure(name, "missing or unreadable in the release source");
    }
    const expected = sha(gitBytes(repoRoot, ["cat-file", "blob", oid], name));
    // Git itself writes a text file with CRLF in a Windows checkout under `text=auto`: the same lock, as Git compares it. It was refused
    // as changed (ViewRight and MailRight on the Dell, 22 December 2026).
    const asCommitted = () => sha(Buffer.from(bytes.toString("latin1").replaceAll("\r\n", "\n"), "latin1"));
    if (sha(bytes) !== expected && asCommitted() !== expected) lockFailure(name, `source bytes differ from ${commit}`);
    digests[name] = expected;
  }
  return digests;
}

/** Require exactly the producer's inventory. A missing map can never account for a tracked lock. */
export function verifyLockfileDigestForSeal({ repoRoot, sourceRoot = repoRoot, commit, lockfiles }) {
  const current = lockfileDigestsForBuild({ repoRoot, sourceRoot, commit });
  if (lockfiles !== undefined && (!lockfiles || typeof lockfiles !== "object" || Array.isArray(lockfiles))) lockFailure("inventory", "invalid producer evidence");
  for (const [name, digest] of Object.entries(current)) {
    if (!lockfiles || !Object.hasOwn(lockfiles, name)) lockFailure(name, "missing build digest, rebuild the unsigned app");
    if (lockfiles[name] !== digest) lockFailure(name, "build digest differs from the selected commit");
  }
  for (const name of Object.keys(lockfiles ?? {})) {
    if (!Object.hasOwn(current, name)) lockFailure(name, "absent from the selected commit");
  }
  return current;
}

export function unboundSealedFiles(files, digests) {
  const known = new Set(digests);
  return (Array.isArray(files) ? files : []).filter((f) => !f || typeof f.sha256 !== "string" || !known.has(f.sha256)).map((f) => String(f?.name ?? f?.rel ?? "?"));
}

/**
 * True only when a sealed release manifest carries real post-gate signing receipts and the "signed" checkpoint.
 * Unsigned seals can never use producer-only gate admission to bypass manifest.files binding.
 */
export function hasSignedSealEvidence(manifest) {
  return Boolean(
    manifest && typeof manifest === "object"
    && Array.isArray(manifest.checkpoints) && manifest.checkpoints.includes("signed")
    && manifest.signing && typeof manifest.signing === "object"
    && Array.isArray(manifest.signing.receipts) && manifest.signing.receipts.length > 0
    && manifest.signing.receipts.every((r) => r && typeof r.file === "string" && r.file.length > 0 && HEX64.test(r.sha256 ?? ""))
    && Array.isArray(manifest.files) && manifest.files.length > 0,
  );
}

/**
 * When a manifest carries the explicit `final.files` split, confirm it matches top-level `files` 1-for-1.
 * Returns a refusal sentence on mismatch, or null.
 */
export function finalFilesMismatch(manifest) {
  if (!manifest || manifest.final === undefined) return null;
  const listed = manifest.final?.files;
  const top = manifest.files;
  if (!Array.isArray(listed) || !Array.isArray(top) || listed.length !== top.length) {
    return "sealed manifest final.files does not match manifest.files";
  }
  for (let i = 0; i < top.length; i += 1) {
    if (listed[i]?.name !== top[i]?.name || listed[i]?.sha256 !== top[i]?.sha256) {
      return `sealed manifest final.files[${i}] (${String(listed[i]?.name ?? "?")}) diverges from manifest.files[${i}] (${String(top[i]?.name ?? "?")})`;
    }
  }
  return null;
}
