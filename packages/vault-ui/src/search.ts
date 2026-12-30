/**
 * Search over the vault, as the engine answers it (`vault.search`). The engine does the matching, the filtering and the
 * ordering; this file only names the request. Results are item summaries: no secret values.
 */
import { useEffect, useState } from "react";
import type { EngineCall } from "./engine.js";
import { createLatest } from "./latest.js";
import type { ViewGuard } from "./records.js";
import type { ItemKind, ItemSummary } from "./vault.js";

/** The commands of the search client. */
export type SearchCommand = "vault.search";

/** How the engine orders hits. `relevance` is the engine's default; equal scores fall back to title order. */
export type SortKey = "relevance" | "title" | "updated" | "revision";

export const SORT_KEYS: readonly SortKey[] = ["relevance", "title", "updated", "revision"];

/** The most hits one search returns. The engine caps any larger limit at this value. */
export const SEARCH_LIMIT = 10_000;

export interface SearchRequest {
  /** Words that must all be found in the title, user name, websites and type. Empty lists every item that passes the filters. */
  text: string;
  sort: SortKey;
  favoritesOnly: boolean;
  /** Keep only items in this collection. Omitted keeps every collection. */
  collection?: string;
  /** Keep only items of these kinds. Omitted or empty keeps every kind. */
  kinds?: readonly ItemKind[];
  /** Most hits to return. Omitted means `SEARCH_LIMIT`. */
  limit?: number;
}

/** Filters that a sidebar destination implies: `vault:<collection>`, `kind:<kind>`, or nothing for everything. */
export function scopeFor(destination: string): Pick<SearchRequest, "collection" | "kinds"> {
  if (destination.startsWith("vault:")) return { collection: destination.slice("vault:".length) };
  if (destination.startsWith("kind:")) return { kinds: [destination.slice("kind:".length) as ItemKind] };
  return {};
}

/** The items of a sidebar destination, by the same rule as `scopeFor`, for a list already in hand. */
export function itemsIn<T extends Pick<ItemSummary, "collection" | "kind">>(items: readonly T[], destination: string): readonly T[] {
  const { collection, kinds } = scopeFor(destination);
  if (collection !== undefined) return items.filter((item) => item.collection === collection);
  if (kinds) return items.filter((item) => kinds.includes(item.kind));
  return items;
}

export function createSearchClient(call: EngineCall<SearchCommand>) {
  return {
    /** One search through the engine. The caller decides which reply is current. */
    items: async (request: SearchRequest): Promise<readonly ItemSummary[]> => {
      const query: Record<string, unknown> = {
        text: request.text,
        sort: request.sort,
        favorites_only: request.favoritesOnly,
        kinds: request.kinds ?? [],
        limit: request.limit ?? SEARCH_LIMIT,
      };
      if (request.collection !== undefined) query.collection = request.collection;
      return (await call<{ items: ItemSummary[] }>("vault.search", { query })).items;
    },
  };
}

export type SearchClient = ReturnType<typeof createSearchClient>;

export interface VaultSearchState<Hit = ItemSummary> {
  readonly hits: readonly Hit[] | undefined;
  readonly status: "searching" | "ready" | "failed";
  readonly error: string;
}

export type SearchStatus = VaultSearchState["status"];

export interface VaultSearchOptions<Hit = ItemSummary> {
  /** `createSearchClient`, or another host's search with its own hit shape. */
  search: { items: (request: SearchRequest) => Promise<readonly Hit[]> };
  guard: ViewGuard;
  request: SearchRequest;
  /** How long typing settles before the engine is asked. */
  delayMs: number;
  /** A new value asks again, for when the vault changed. */
  revision?: unknown;
}

/**
 * The engine's answer to the newest request. `hits` is undefined until the first answer, and stays while a later request
 * is under way or has failed. An earlier request's answer or failure is dropped.
 */
export function useVaultSearch<Hit = ItemSummary>({ search, guard, request, delayMs, revision }: VaultSearchOptions<Hit>) {
  const [latest] = useState(createLatest);
  const [hits, setHits] = useState<readonly Hit[] | undefined>();
  const [status, setStatus] = useState<SearchStatus>("searching");
  // What the guard said about the newest request, when it was refused.
  const [error, setError] = useState("");
  // The request by value: an equal request built on a later render does not ask again.
  const asked = JSON.stringify(request);

  useEffect(() => {
    setStatus("searching");
    return latest.run(
      (current) => guard(() => search.items(JSON.parse(asked) as SearchRequest), (message) => { if (current()) { setStatus("failed"); setError(message); } }),
      (found) => { setHits(found); setStatus("ready"); setError(""); },
      delayMs,
    );
  }, [latest, search, guard, asked, delayMs, revision]);

  return { hits, status, error } as const;
}
