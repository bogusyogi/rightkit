export const PUBLISHED = "published";
export const PUBLISHED_BY_EARLIER_ATTEMPT = "published-by-earlier-attempt";
export const SUCCESSFUL_PUBLICATION_OUTCOMES = Object.freeze([PUBLISHED, PUBLISHED_BY_EARLIER_ATTEMPT]);

export function publicationRowProblem(row) {
  if (!row || typeof row !== "object") return "no row";
  if (row.published !== true) return "it is not recorded as published";
  if (row.registryVerified !== true) return "it is not registry-verified";
  if (!SUCCESSFUL_PUBLICATION_OUTCOMES.includes(row.outcome)) return `its outcome is ${JSON.stringify(row.outcome ?? null)}, not one of ${SUCCESSFUL_PUBLICATION_OUTCOMES.join(" or ")}`;
  if (!/^[0-9a-f]{64}$/.test(row.sha256 ?? "")) return "it carries no sha256";
  if (row.outcome === PUBLISHED_BY_EARLIER_ATTEMPT && row.publishedBy !== "earlier-attempt") return "its provenance is ambiguous (a reconciled prior publication must name publishedBy: earlier-attempt)";
  return null;
}
