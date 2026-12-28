import { usageRows, type UsageLimit } from "./overview.js";

/** A usage window of one saved login, with the epoch second at which it resets. */
export interface GlimpseWindow extends UsageLimit {
  resetsAt?: number | null;
}

/** What the host's usage snapshot says about one provider. */
export interface GlimpseSource {
  id: string;
  name: string;
  connected: boolean;
  limits?: readonly UsageLimit[] | null;
  lastReadAt?: string;
  lastError?: string;
  claudeAccounts?: readonly {
    id: string;
    name: string;
    active: boolean;
    capturedAt: number | null;
    windows: readonly GlimpseWindow[];
  }[];
}

export interface GlimpseRow {
  key: string;
  name: string;
  /** `percent` is null when it is not known; an empty list means nothing is known. */
  windows: { label: string; percent: number | null }[];
  /** Minutes since the reading, only once it is old; null for a fresh or undated one. */
  oldMinutes: number | null;
  failed: boolean;
}

/** A reading this old shows its age: twice the slowest usual refresh. */
export const OLD_AFTER_MS = 10 * 60_000;

type WindowWords = { fiveHour: string; weekly: string };

const oldMinutes = (readAtMs: number, now: number): number | null =>
  Number.isFinite(readAtMs) && now - readAtMs >= OLD_AFTER_MS ? Math.floor((now - readAtMs) / 60_000) : null;

const percentOf = (fraction: number): number | null =>
  Number.isFinite(fraction) ? Math.round(Math.min(Math.max(fraction, 0), 1) * 100) : null;

const windowsOf = (limits: readonly UsageLimit[], words: WindowWords) =>
  usageRows(limits, words).map((row) => ({ label: row.label, percent: percentOf(row.fraction) }));

function providerRow(source: GlimpseSource, words: WindowWords, now: number): GlimpseRow {
  return {
    key: source.id,
    name: source.name,
    windows: windowsOf(source.limits ?? [], words),
    oldMinutes: oldMinutes(Date.parse(source.lastReadAt ?? ""), now),
    failed: Boolean(source.lastError),
  };
}

/** One row per connected provider: the login in use. */
export const activeRows = (sources: readonly GlimpseSource[], words: WindowWords, now: number): GlimpseRow[] =>
  sources.filter((source) => source.connected).map((source) => providerRow(source, words, now));

/** Every saved login. A window that has reset since it was read is unknown, not zero. */
export function rosterRows(sources: readonly GlimpseSource[], words: WindowWords, now: number): GlimpseRow[] {
  return sources.flatMap((source) => {
    if (!source.claudeAccounts?.length) return [providerRow(source, words, now)];
    return source.claudeAccounts.map((account) => {
      const windows = account.windows.map((w) =>
        w.resetsAt != null && w.resetsAt * 1000 <= now ? { ...w, usedFraction: Number.NaN } : w,
      );
      return {
        key: `${source.id}/${account.id}`,
        name: `${source.name} · ${account.name}`,
        windows: windowsOf(windows, words),
        oldMinutes: account.capturedAt == null ? null : oldMinutes(account.capturedAt * 1000, now),
        failed: account.active && Boolean(source.lastError),
      };
    });
  });
}

/** Changes when a provider is added or removed or switches to another login. */
export const accountGeneration = (sources: readonly GlimpseSource[]): string =>
  JSON.stringify(sources.map((s) => [s.id, s.connected, s.claudeAccounts?.find((a) => a.active)?.id ?? null]));
