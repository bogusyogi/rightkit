// Per-site rules: the owner's off switch for a host, the owner's opt-in for localhost and private-network origins, and a small
// versioned table of related origins with a strict parser. Pure. Rules are immutable values: every change returns new rules.
//
// Built-in data: BUILTIN_RELATED_TABLE is EMPTY on purpose. No related origin is trusted until a reviewed table says so, and
// the table reaches the extension only through parseRelatedTable, never through a file or a page.

import { proposeOrigin } from "./frames.js";

// The owner's choices. `disabled` holds exact host names the owner switched off; `optIns` holds exact origins the owner
// allowed for a localhost or private-network host.
export interface SiteRules {
  readonly disabled: readonly string[];
  readonly optIns: readonly string[];
}

export const NO_SITE_RULES: SiteRules = { disabled: [], optIns: [] };

// Upper bound on each list. A change beyond it is refused, never silently dropped.
export const MAX_SITE_RULE_ENTRIES = 1000;

export type HostClass = "public" | "localhost" | "private";

// Common LAN suffixes. ".box" is also a public gTLD, so a public ".box" host needs an opt-in too: that is the safe error.
const PRIVATE_SUFFIXES = [
  ".local",
  ".localdomain",
  ".lan",
  ".home.arpa",
  ".internal",
  ".intranet",
  ".corp",
  ".home",
  ".box",
];

// Localhost names, single-label names and the usual private-network suffixes are not public. Everything else is.
export function hostClass(host: string): HostClass {
  const name = host.toLowerCase().replace(/\.$/, "");
  if (name === "localhost" || name.endsWith(".localhost")) return "localhost";
  if (!name.includes(".") || PRIVATE_SUFFIXES.some((suffix) => name.endsWith(suffix))) return "private";
  return "public";
}

export type SiteVerdict =
  | { ok: true }
  | { ok: false; reason: "bad_origin" | "site_off" | "localhost_not_opted_in" | "private_not_opted_in" };

// May the extension act on this URL at all? A refused origin, a switched-off host, or an unapproved localhost or
// private-network origin is refused. IP literals are refused as bad origins before this is reached (frames.ts).
export function siteVerdict(rules: SiteRules, url: string): SiteVerdict {
  const origin = proposeOrigin(url);
  if (!origin.ok) return { ok: false, reason: "bad_origin" };
  const host = new URL(origin.origin).hostname;
  if (rules.disabled.includes(host)) return { ok: false, reason: "site_off" };
  const cls = hostClass(host);
  if (cls === "public") return { ok: true };
  if (rules.optIns.includes(origin.origin)) return { ok: true };
  return { ok: false, reason: cls === "localhost" ? "localhost_not_opted_in" : "private_not_opted_in" };
}

const HOST_NAME = /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?(\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)*$/;

// Switches a host off. The host is compared exactly (subdomains are not included). Idempotent.
export function disableSite(
  rules: SiteRules,
  host: string,
): { ok: true; rules: SiteRules } | { ok: false; reason: "bad_host" | "limit" } {
  const name = host.trim().toLowerCase();
  if (name.length > 253 || !HOST_NAME.test(name)) return { ok: false, reason: "bad_host" };
  if (rules.disabled.includes(name)) return { ok: true, rules };
  if (rules.disabled.length >= MAX_SITE_RULE_ENTRIES) return { ok: false, reason: "limit" };
  return { ok: true, rules: { ...rules, disabled: [...rules.disabled, name] } };
}

// Switches a host back on.
export function enableSite(rules: SiteRules, host: string): SiteRules {
  const name = host.trim().toLowerCase();
  return { ...rules, disabled: rules.disabled.filter((entry) => entry !== name) };
}

// Records the owner's opt-in for one localhost or private-network origin. Refused for a public origin (no opt-in is needed
// there, and none is recorded), for a bad origin, and at the limit.
export function optInOrigin(
  rules: SiteRules,
  url: string,
): { ok: true; rules: SiteRules } | { ok: false; reason: "bad_origin" | "public_host" | "limit" } {
  const origin = proposeOrigin(url);
  if (!origin.ok) return { ok: false, reason: "bad_origin" };
  if (hostClass(new URL(origin.origin).hostname) === "public") return { ok: false, reason: "public_host" };
  if (rules.optIns.includes(origin.origin)) return { ok: true, rules };
  if (rules.optIns.length >= MAX_SITE_RULE_ENTRIES) return { ok: false, reason: "limit" };
  return { ok: true, rules: { ...rules, optIns: [...rules.optIns, origin.origin] } };
}

// Withdraws an opt-in. The exact origin string is what was recorded.
export function withdrawOptIn(rules: SiteRules, origin: string): SiteRules {
  return { ...rules, optIns: rules.optIns.filter((entry) => entry !== origin) };
}

export const RELATED_TABLE_VERSION = 1;
// The largest table text the parser reads. A larger text is refused whole, never read in part.
export const MAX_RELATED_TABLE_BYTES = 65_536;
const MAX_GROUPS = 500;
const MAX_GROUP_ORIGINS = 20;
const GROUP_ID = /^[a-z0-9][a-z0-9-]{0,63}$/;

export interface RelatedGroup {
  readonly id: string;
  // Canonical origins only: exactly what proposeOrigin returns for each. Public hosts only.
  readonly origins: readonly string[];
}

export interface RelatedTable {
  readonly version: 1;
  readonly groups: readonly RelatedGroup[];
}

// The shipped table. Empty: the extension relates no origins until a reviewed, versioned table is supplied.
export const BUILTIN_RELATED_TABLE: RelatedTable = { version: 1, groups: [] };

export type ParseVerdict = { ok: true; table: RelatedTable } | { ok: false; reason: string };

function refuse(reason: string): ParseVerdict {
  return { ok: false, reason };
}

// A plain JSON object (not an array, not null), or null.
function plainRecord(value: unknown): Record<string, unknown> | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  return value as Record<string, unknown>;
}

// The record has exactly these keys and no others.
function exactKeys(record: Record<string, unknown>, keys: readonly string[]): boolean {
  const have = Object.keys(record).sort();
  const want = [...keys].sort();
  return have.length === want.length && have.every((key, index) => key === want[index]);
}

// Parses and checks a related-origins table from its JSON text. Strict: the size is bounded, the keys are exact, the
// version must be RELATED_TABLE_VERSION, every origin must be the canonical https origin of a public host, no origin
// may appear twice (in one group or in two), and group ids must be unique and well-formed. Any failure refuses the whole
// table; the error carries a short reason only, never the text.
export function parseRelatedTable(text: string): ParseVerdict {
  if (new TextEncoder().encode(text).length > MAX_RELATED_TABLE_BYTES) return refuse("too_large");
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    return refuse("malformed");
  }
  const top = plainRecord(raw);
  if (!top || !exactKeys(top, ["groups", "version"])) return refuse("malformed");
  if (top.version !== RELATED_TABLE_VERSION) return refuse("unsupported_version");
  const rawGroups = top.groups;
  if (!Array.isArray(rawGroups) || rawGroups.length > MAX_GROUPS) return refuse("malformed");

  const groups: RelatedGroup[] = [];
  const ids = new Set<string>();
  const seen = new Set<string>();
  for (const item of rawGroups) {
    const group = plainRecord(item);
    if (!group || !exactKeys(group, ["id", "origins"])) return refuse("malformed");
    const id = group.id;
    if (typeof id !== "string" || !GROUP_ID.test(id) || ids.has(id)) return refuse("bad_group_id");
    ids.add(id);
    const rawOrigins = group.origins;
    if (!Array.isArray(rawOrigins) || rawOrigins.length === 0 || rawOrigins.length > MAX_GROUP_ORIGINS) {
      return refuse("bad_group");
    }
    const origins: string[] = [];
    for (const candidate of rawOrigins) {
      if (typeof candidate !== "string") return refuse("bad_origin");
      const proposal = proposeOrigin(candidate);
      if (!proposal.ok || proposal.origin !== candidate) return refuse("bad_origin");
      if (hostClass(new URL(candidate).hostname) !== "public") return refuse("non_public_origin");
      if (seen.has(candidate)) return refuse("ambiguous_origin");
      seen.add(candidate);
      origins.push(candidate);
    }
    groups.push({ id, origins });
  }
  return { ok: true, table: { version: RELATED_TABLE_VERSION, groups } };
}

// The other origins related to `origin` in the table, in table order. Empty when the origin is in no group, or is not a
// canonical origin.
export function relatedOrigins(table: RelatedTable, origin: string): string[] {
  const proposal = proposeOrigin(origin);
  if (!proposal.ok || proposal.origin !== origin) return [];
  const group = table.groups.find((candidate) => candidate.origins.includes(origin));
  return group ? group.origins.filter((other) => other !== origin) : [];
}
