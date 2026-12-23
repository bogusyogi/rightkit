/**
 * Vault health, the opt-in k-anonymity breach check and the developer file scan (`vault.health.*`). The shapes follow the
 * engine's health types. No password, hash or hash prefix ever crosses the engine boundary, and the client names the calls only.
 */
import type { EngineCall } from "./engine.js";

/** The commands of the health client. */
export type HealthCommand = "vault.health.breach_check" | "vault.health.dev_files" | "vault.health.report";

/** `WeakReason`, snake case. */
export type WeakReason =
  | "too_short"
  | "few_character_classes"
  | "common_password"
  | "keyboard_pattern"
  | "sequence"
  | "repetition"
  | "low_variety"
  | "contains_account_name";

/** `AdviceReason`, snake case. */
export type AdviceReason = "breached" | "weak" | "reused" | "two_factor_offered" | "passkey_offered" | "nothing_due";

/** `Advice` is externally tagged: one key for the step, its value the reason. */
export type Advice =
  | { change_password: AdviceReason }
  | { enable_two_factor: AdviceReason }
  | { add_passkey: AdviceReason }
  | { none: AdviceReason };

export interface ItemHealth {
  item_id: string;
  /** `reuse-N` when another item has the same password. Absent otherwise. */
  reused_group?: string;
  /** `dup-N` when another item has the same site and username. Absent otherwise. */
  duplicate_group?: string;
  weak_score: number;
  weak: boolean;
  weak_reasons: WeakReason[];
  /** `null` unless the breach check ran and answered for this item. `null` is unknown, never safe. */
  breached: boolean | null;
  old: boolean;
  missing_2fa_hint: boolean;
  /** The single most urgent step for this item. */
  advice: Advice;
}

export interface HealthSummary {
  items: number;
  reused_items: number;
  reused_groups: number;
  duplicate_items: number;
  duplicate_groups: number;
  weak: number;
  old: number;
  missing_2fa_hint: number;
  /** `null` when no lookup answered. */
  breached: number | null;
  /** Lookups that failed. Those items stay `null`. */
  lookups_failed: number;
}

export interface HealthReport {
  items: ItemHealth[];
  summary: HealthSummary;
}

/** `FindingKind`: unit kinds are plain strings; `expired_token` carries the expiry time (unix seconds). */
export type FindingKind = "env_file" | "unencrypted_private_key" | "loose_key_permissions" | "credentials_file" | { expired_token: { at: number } };

export interface DevFinding {
  path: string;
  kind: FindingKind;
}

/** The engine accepts 1 to this many folders for the developer scan. */
export const MAX_DEV_FOLDERS = 16;

export function createHealthClient(call: EngineCall<HealthCommand>) {
  return {
    /** Pure local analysis. Makes no network call. */
    report: (oldAfterDays?: number) => call<HealthReport>("vault.health.report", oldAfterDays ? { old_after_days: oldAfterDays } : {}),
    /** Explicit opt-in HIBP 5-character SHA-1 prefix k-anonymity check. Only after the owner has said yes. */
    breachCheck: (oldAfterDays?: number) =>
      call<HealthReport>("vault.health.breach_check", {
        confirm: true,
        ...(oldAfterDays ? { old_after_days: oldAfterDays } : {}),
      }),
    /** Scans the given full folder paths for files that often hold secrets. Local only. Holds no file content. Only after the owner has said yes. */
    devFiles: (folders: readonly string[]) => call<{ findings: DevFinding[] }>("vault.health.dev_files", { folders, confirm: true }),
  };
}

export type HealthClient = ReturnType<typeof createHealthClient>;

/** What counts as a problem with an item. A breach that was not checked (`null`) is not counted as one. */
export const hasIssue = (h: ItemHealth): boolean =>
  h.weak || Boolean(h.reused_group) || Boolean(h.duplicate_group) || h.old || h.missing_2fa_hint || h.breached === true;

export type HealthFilter = "all" | "breached" | "weak" | "reused" | "old" | "2fa";

/** The items a filter lists. `all` lists every item with a problem. */
export function filterHealth(items: readonly ItemHealth[], filter: HealthFilter): ItemHealth[] {
  return items.filter((h) => {
    if (filter === "breached") return h.breached === true;
    if (filter === "weak") return h.weak;
    if (filter === "reused") return Boolean(h.reused_group) || Boolean(h.duplicate_group);
    if (filter === "old") return h.old;
    if (filter === "2fa") return h.missing_2fa_hint;
    return hasIssue(h);
  });
}

/** The step and its reason from the engine's externally tagged `Advice`. */
export function adviceParts(advice: Advice): { step: string; reason: string } {
  const [step, reason] = Object.entries(advice)[0] ?? ["none", "nothing_due"];
  return { step, reason: String(reason) };
}

/** A finding's kind, and for an expired token the time it expired (unix seconds). */
export const findingParts = (kind: FindingKind): { kind: string; expiredAt?: number } =>
  typeof kind === "string" ? { kind } : { kind: "expired_token", expiredAt: kind.expired_token.at };
