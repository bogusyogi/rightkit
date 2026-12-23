const RUN_FAILURE_TITLES = new Map<string, string>([
  ["network", "Network problem"],
  ["timeout", "Timed out"],
  ["rate_limited", "Rate limit reached"],
  ["auth", "Sign-in problem"],
  ["provider_error", "Provider error"],
  ["budget", "Budget limit reached"],
]);

export function runFailureTitle(kind: unknown): string {
  return (typeof kind === "string" && RUN_FAILURE_TITLES.get(kind)) || "Run failed";
}
