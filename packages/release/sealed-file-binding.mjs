// The names of the sealed manifest's files whose SHA-256 is not one of `digests` (the digests the gate stored for the commit).
// A sealed file the gate did not store is bytes the gate did not produce (orthic#36 RK-03, "bind admitted inputs to final bytes").
export function unboundSealedFiles(files, digests) {
  const known = new Set(digests);
  return (Array.isArray(files) ? files : []).filter((f) => !f || typeof f.sha256 !== "string" || !known.has(f.sha256)).map((f) => String(f?.name ?? "?"));
}
