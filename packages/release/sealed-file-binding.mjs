// The names of the sealed manifest's files whose SHA-256 is not one of `digests` (the digests the gate stored for the commit).
// A sealed file the gate did not store is bytes the gate did not produce (orthic#36 RK-03, "bind admitted inputs to final bytes").
const HEX64 = /^[0-9a-f]{64}$/;

export function unboundSealedFiles(files, digests) {
  const known = new Set(digests);
  return (Array.isArray(files) ? files : []).filter((f) => !f || typeof f.sha256 !== "string" || !known.has(f.sha256)).map((f) => String(f?.name ?? f?.rel ?? "?"));
}

/**
 * True only when a sealed release manifest carries real post-gate signing receipts and the "signed" checkpoint.
 * Unsigned seals can never use producer-only or commit-qualified gate admission to bypass manifest.files binding.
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
