// Per-site rules, decided by the core: the owner's off switch for a host, the opt-in for localhost and private-network
// origins, and the versioned table of related origins with its strict parser. Rules are immutable values.
//
// Built-in data: BUILTIN_RELATED_TABLE is EMPTY on purpose. No related origin is trusted until a reviewed table says so.
import { core } from "./loader.js";

export interface SiteRules {
  readonly disabled: readonly string[];
  readonly optIns: readonly string[];
}

export const NO_SITE_RULES: SiteRules = { disabled: [], optIns: [] };

export const MAX_SITE_RULE_ENTRIES = 1000;

export type HostClass = "public" | "localhost" | "private";

export function hostClass(host: string): HostClass {
  return core.host_class(host) as HostClass;
}

export type SiteVerdict =
  | { ok: true }
  | { ok: false; reason: "bad_origin" | "site_off" | "localhost_not_opted_in" | "private_not_opted_in" };

export function siteVerdict(rules: SiteRules, url: string): SiteVerdict {
  return core.site_verdict(rules, url) as SiteVerdict;
}

export function disableSite(
  rules: SiteRules,
  host: string,
): { ok: true; rules: SiteRules } | { ok: false; reason: "bad_host" | "limit" } {
  return core.disable_site(rules, host) as ReturnType<typeof disableSite>;
}

export function enableSite(rules: SiteRules, host: string): SiteRules {
  return core.enable_site(rules, host) as SiteRules;
}

export function optInOrigin(
  rules: SiteRules,
  url: string,
): { ok: true; rules: SiteRules } | { ok: false; reason: "bad_origin" | "public_host" | "limit" } {
  return core.opt_in_origin(rules, url) as ReturnType<typeof optInOrigin>;
}

export function withdrawOptIn(rules: SiteRules, origin: string): SiteRules {
  return core.withdraw_opt_in(rules, origin) as SiteRules;
}

export const RELATED_TABLE_VERSION = 1;
export const MAX_RELATED_TABLE_BYTES = 65_536;

export interface RelatedGroup {
  readonly id: string;
  readonly origins: readonly string[];
}

export interface RelatedTable {
  readonly version: 1;
  readonly groups: readonly RelatedGroup[];
}

export const BUILTIN_RELATED_TABLE: RelatedTable = { version: 1, groups: [] };

export type ParseVerdict = { ok: true; table: RelatedTable } | { ok: false; reason: string };

export function parseRelatedTable(text: string): ParseVerdict {
  return core.parse_related_table(text) as ParseVerdict;
}

export function relatedOrigins(table: RelatedTable, origin: string): string[] {
  return core.related_origins(table, origin) as string[];
}
