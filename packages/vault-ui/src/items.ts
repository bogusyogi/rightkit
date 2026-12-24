/**
 * Item summaries and the trash calls. Nothing here keeps a secret. The labels take the app's words as parameters, so the
 * package holds no copy. Matching and ordering are the engine's (see `search.ts`); this file only shapes what a list shows.
 */
import type { EngineCall } from "./engine.js";
import type { ItemSummary } from "./vault.js";

/** The commands of the trash client. */
export type TrashCommand = "vault.trash.list" | "vault.trash.purge" | "vault.trash.restore";

/** The secret that Quick Access copies: `password` if the item has one, otherwise the first one the engine will reveal. */
export function primarySecretField(item: ItemSummary): string | undefined {
  const shown = item.secret_fields.filter((name) => !item.hidden_fields.includes(name));
  return shown.includes("password") ? "password" : shown[0];
}

/** An engine identifier as words: `card_number` reads `card number`. */
export const identifierWords = (id: string): string => id.replace(/_/g, " ");

/** The label of a secret field. `passwordLabel` is the app's word for the `password` field; others show their name. */
export const secretLabel = (field: string, passwordLabel: string): string => (field === "password" ? passwordLabel : identifierWords(field));

/** The plural name of an item's kind from the app's `names`. An unnamed kind shows as the engine's own word. */
export const kindLabel = (kind: string, names: Readonly<Record<string, string | undefined>>): string => names[kind] ?? kind;

/** Host part of an origin for display; the origin itself when it does not parse. */
export function hostOf(origin: string): string {
  try {
    return new URL(origin).host;
  } catch {
    return origin;
  }
}

/** An item in the trash, as the engine lists it. `trashed_at` is Unix seconds. */
export interface TrashedItem {
  item: ItemSummary;
  trashed_at: number;
}

/**
 * Trash calls. The engine has no purge for one item: `vault.trash.purge` removes every trashed item whose retention
 * period has ended, and leaves the rest. Restoring returns the item's summary.
 */
export function createTrashClient(call: EngineCall<TrashCommand>) {
  return {
    list: async (): Promise<TrashedItem[]> => (await call<{ items: TrashedItem[] }>("vault.trash.list")).items,
    restore: (id: string) => call<ItemSummary>("vault.trash.restore", { id }),
    purgeExpired: () => call<{ purged: number }>("vault.trash.purge"),
  };
}

export type TrashClient = ReturnType<typeof createTrashClient>;
