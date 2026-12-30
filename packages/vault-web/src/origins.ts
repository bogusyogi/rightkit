// The origins a saved item may name: exact https origins, one per line. The browser refuses early with the same rules the
// vault core applies on save (`WebOrigin::parse` in rightkit-password-vault): the https scheme, no whitespace, control
// character or backslash, no userinfo, a non-empty authority and the length ceiling. A host or port that the browser would
// rewrite is refused here too, since the core sees only the saved origin; its other host, port and script rules stay in
// the core. Anything refused here is refused for the whole list.

/** The longest accepted origin line in bytes, the vault core's `MAX_URL`. */
export const MAX_ORIGIN_CHARS = 2048;

export interface ParsedOrigins {
  /** The normalised origins (`scheme://host[:port]`), in input order. Empty when `bad` is true. */
  readonly origins: string[];
  /** True when any non-empty line is refused. */
  readonly bad: boolean;
}

const WHITESPACE_CONTROL_OR_BACKSLASH = /[\s\u0000-\u001f\u007f-\u009f\\]/;
const HTTPS_PREFIX = /^https:\/\//i;
// Characters the URL parser drops or folds into a host dot, and `%` escapes it decodes.
const REWRITTEN = /[%\u3002]|\p{Default_Ignorable_Code_Point}/u;

/** A port as typed: absent, or digits with no leading zero. The URL parser drops an empty port and leading zeros. */
function portAsTyped(authority: string): boolean {
  const afterHost = authority.startsWith("[") ? authority.slice(authority.indexOf("]") + 1) : authority;
  const colon = afterHost.indexOf(":");
  return colon === -1 || /^[1-9][0-9]{0,4}$/.test(afterHost.slice(colon + 1));
}

/** The core sees the saved origin only, so a host the browser would rewrite is refused here. */
function keptAsTyped(authority: string, url: URL): boolean {
  if (REWRITTEN.test(authority) || !portAsTyped(authority)) return false;
  // The core lowercases ASCII only, and neither case-maps nor compatibility-folds anything else.
  if (/[^\u0000-\u007f]/.test(authority)) {
    const lowered = authority.replace(/[A-Z]+/g, (run) => run.toLowerCase());
    return lowered === lowered.toLowerCase() && lowered === lowered.normalize("NFKC");
  }
  return url.host === authority.toLowerCase().replace(/:443$/, "");
}

function httpsOrigin(line: string): string | undefined {
  if (new TextEncoder().encode(line).length > MAX_ORIGIN_CHARS || WHITESPACE_CONTROL_OR_BACKSLASH.test(line)) return undefined;
  if (!HTTPS_PREFIX.test(line)) return undefined;
  const authority = line.slice("https://".length).split(/[/?#]/)[0] ?? "";
  if (authority === "" || authority.includes("@")) return undefined;
  try {
    const url = new URL(line);
    return url.protocol === "https:" && keptAsTyped(authority, url) ? url.origin : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Parse the origins a person typed, one per line. Blank lines are skipped. A single refused line refuses the whole list,
 * so nothing is saved with an origin the person did not mean.
 */
export function parseHttpsOrigins(text: string): ParsedOrigins {
  const origins: string[] = [];
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (line === "") continue;
    const origin = httpsOrigin(line);
    if (origin === undefined) return { origins: [], bad: true };
    origins.push(origin);
  }
  return { origins, bad: false };
}

// ---- the sync server's address ----

/** The bare https origin the app was built with, lower-cased, or undefined when it is missing or not an https origin. */
export function normalizeSyncOrigin(raw: string | undefined): string | undefined {
  const trimmed = raw?.trim();
  if (!trimmed || !/^https:\/\/[a-z0-9.-]+(:\d+)?$/i.test(trimmed)) return undefined;
  return trimmed.toLowerCase();
}

/**
 * The sync origin a build is given: empty when none is set (no network), and a throw with the app's `invalid` sentence when
 * one is set but refused, so a mistyped origin fails the build instead of shipping without sync.
 */
export function requireSyncOrigin(raw: string | undefined, invalid: string): string {
  const origin = normalizeSyncOrigin(raw);
  if (origin === undefined && (raw ?? "").trim() !== "") throw new Error(invalid);
  return origin ?? "";
}
