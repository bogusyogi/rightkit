/**
 * The rows of a search-and-copy palette, built from search hits (summaries, no secrets). Running a row asks the engine for
 * that one secret and copies it. The app supplies the words and draws the palette.
 */
import { hostOf, kindLabel, primarySecretField } from "./items.js";
import type { ViewGuard } from "./records.js";
import { useVaultSearch, type SearchClient, type SearchRequest } from "./search.js";
import type { ItemSummary } from "./vault.js";

/** One palette row. The shape of `@rightkit/react-shell`'s `Command`, declared here so no dependency is needed. */
export interface QuickAccessCommand {
  id: string;
  label: string;
  sublabel: string;
  keywords: string[];
  group: string;
  kind: string;
  run: () => void;
}

export interface QuickAccessLabels {
  secretGroup: string;
  usernameGroup: string;
  kindNames: Readonly<Record<string, string | undefined>>;
}

export interface QuickAccessActions {
  guard: ViewGuard;
  reveal: (id: string, field: string) => Promise<string>;
  /** Given the read itself, so a lock during the read stops the copy. */
  copySecret: (read: () => Promise<string>) => Promise<void>;
  copyText: (value: string) => Promise<void>;
  copied: (what: "secret" | "text") => void;
  failed: () => void;
}

export function quickAccessCommands(
  hits: readonly ItemSummary[],
  labels: QuickAccessLabels,
  { guard, reveal, copySecret, copyText, copied, failed }: QuickAccessActions,
): QuickAccessCommand[] {
  const rows: QuickAccessCommand[] = [];
  for (const item of hits) {
    const keywords = [item.username ?? "", ...item.origins.map(hostOf)].filter(Boolean);
    const kind = kindLabel(item.kind, labels.kindNames);
    const sublabel = item.username ?? (item.origins[0] ? hostOf(item.origins[0]) : kind);
    const secret = primarySecretField(item);
    if (secret) {
      rows.push({
        id: `qa-secret:${item.id}`, label: item.title, sublabel, keywords, group: labels.secretGroup, kind,
        run: () => void guard(async () => { await copySecret(() => reveal(item.id, secret)); copied("secret"); }, failed),
      });
    }
    const username = item.username;
    if (username) {
      rows.push({
        id: `qa-user:${item.id}`, label: item.title, sublabel: username, keywords, group: labels.usernameGroup, kind,
        run: () => void guard(async () => { await copyText(username); copied("text"); }, failed),
      });
    }
  }
  return rows;
}

/** Hits asked of the engine for each palette query. */
export const QUICK_ACCESS_HITS = 50;
/** Typing settles this long before the engine is asked, so a fast typist sends one search, not one per key. */
export const QUICK_ACCESS_SETTLE_MS = 120;

/** The palette searches everything, best match first. */
export const quickAccessRequest = (text: string): SearchRequest => ({ text, sort: "relevance", favoritesOnly: false, limit: QUICK_ACCESS_HITS });

/** The palette's search for a React view. */
export const useQuickAccessSearch = ({ search, guard, query }: { search: SearchClient; guard: ViewGuard; query: string }) =>
  useVaultSearch({ search, guard, request: quickAccessRequest(query), delayMs: QUICK_ACCESS_SETTLE_MS });

/** A palette ranker for hits the engine already ranked and limited: it must not filter them a second time. */
export const keepRanked = <T>(commands: readonly T[], _query: string, limit: number): readonly T[] => commands.slice(0, limit);
