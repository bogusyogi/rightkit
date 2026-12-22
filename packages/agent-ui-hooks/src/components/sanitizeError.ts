const MAX_SUMMARY_LEN = 180;

function firstLine(value: string): string {
  const idx = value.indexOf("\n");
  return idx >= 0 ? value.slice(0, idx) : value;
}

function cleanMessage(raw: string): string {
  return raw.replace(/\s+/g, " ").trim();
}

const NETWORK_FAILURE = /^(load failed|failed to fetch|networkerror\b.*|network request failed)$/i;

export function isNetworkFailureMessage(message: string): boolean {
  return NETWORK_FAILURE.test(cleanMessage(message));
}

export function sanitizeError(
  error: unknown,
  fallback = "Something went wrong.",
): { summary: string; details: string | null } {
  let raw = "";
  if (error instanceof Error) {
    raw = error.message;
  } else if (typeof error === "string") {
    raw = error;
  } else if (error == null) {
    raw = "";
  } else {
    try {
      raw = JSON.stringify(error);
    } catch {
      raw = String(error);
    }
  }

  const cleaned = cleanMessage(raw);
  if (!cleaned) {
    return { summary: fallback, details: null };
  }
  if (isNetworkFailureMessage(cleaned)) {
    return { summary: fallback, details: `${cleaned} — the request did not reach the engine.` };
  }

  const summaryCandidate = firstLine(cleaned);
  const summary =
    summaryCandidate.length > MAX_SUMMARY_LEN
      ? `${summaryCandidate.slice(0, MAX_SUMMARY_LEN - 1)}…`
      : summaryCandidate;

  const stack = error instanceof Error && typeof error.stack === "string" ? error.stack : null;
  const details = stack && stack !== raw ? stack : cleaned.length > summary.length ? cleaned : null;

  return { summary, details };
}
