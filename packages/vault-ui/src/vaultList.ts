/**
 * The controller of a list-and-detail vault view: the query, the selection, the editor, adding a vault, and what the list
 * has to say when it is capped or empty. The list is the engine's answer to `vault.search`. The app draws it.
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { ViewGuard } from "./records.js";
import { SEARCH_LIMIT, scopeFor, useVaultSearch, type SearchClient, type SortKey } from "./search.js";
import { createStore } from "./requestQueue.js";
import type { ItemSummary, VaultClient } from "./vault.js";

/** Typing settles this long before the list asks the engine, so a fast typist sends one search, not one per key. */
export const VAULT_SETTLE_MS = 150;

/** A new vault needs a name. */
export const vaultNameReady = (name: string): boolean => name.trim() !== "";

export interface VaultListSources {
  addCollection: VaultClient["addCollection"];
  guard: ViewGuard;
  onChanged: () => void;
}

export interface VaultListState {
  query: string;
  sort: SortKey;
  favoritesOnly: boolean;
  selectedId: string | undefined;
  /** The item open in the editor. */
  editing: ItemSummary | "new" | undefined;
  /** The new-vault question is open. */
  newVault: boolean;
  addFailed: boolean;
}

export function createVaultList({ addCollection, guard, onChanged }: VaultListSources) {
  const store = createStore<VaultListState>({
    query: "", sort: "relevance", favoritesOnly: false, selectedId: undefined, editing: undefined, newVault: false, addFailed: false,
  });
  return {
    getState: store.get,
    subscribe: store.subscribe,
    setQuery: (query: string) => store.set({ query }),
    setSort: (sort: SortKey) => store.set({ sort }),
    setFavoritesOnly: (favoritesOnly: boolean) => store.set({ favoritesOnly }),
    choose: (selectedId: string) => store.set({ selectedId, editing: undefined, addFailed: false }),
    newItem: () => store.set({ editing: "new", addFailed: false }),
    edit: (item: ItemSummary) => store.set({ editing: item, addFailed: false }),
    cancelEdit: () => store.set({ editing: undefined }),
    /** The editor wrote: select what it saved (nothing after a delete). */
    saved: (item?: ItemSummary) => {
      store.set({ editing: undefined, selectedId: item?.id });
      onChanged();
    },
    askVault: () => store.set({ newVault: true }),
    cancelVault: () => store.set({ newVault: false }),
    addVault: async (name: string): Promise<void> => {
      if (!vaultNameReady(name)) return;
      store.set({ newVault: false });
      await guard(async () => { await addCollection(name.trim()); onChanged(); }, () => store.set({ addFailed: true }));
    },
  };
}

/** What the list and detail panes show for the hits of the current search. */
export function vaultListView(hits: readonly ItemSummary[] | undefined, items: readonly ItemSummary[], selectedId: string | undefined) {
  const shown = hits ?? [];
  const current = shown.find((i) => i.id === selectedId) ?? shown[0];
  const none = items.length === 0;
  return {
    shown,
    current,
    searched: hits !== undefined,
    /** The engine cut the list short. */
    capped: shown.length >= SEARCH_LIMIT && items.length > shown.length,
    /** Why the list is empty, once searched. */
    empty: hits === undefined || shown.length > 0 ? undefined : none ? ("no-items" as const) : ("no-results" as const),
    /** Why the detail pane has no item. */
    detail: current ? undefined : hits === undefined ? ("searching" as const) : none ? ("no-items" as const) : ("unselected" as const),
  };
}

export interface VaultListOptions extends VaultListSources {
  search: SearchClient;
  /** A collection, a kind or everything, as `scopeFor` reads it. */
  destination: string;
  /** The vault's items. A new array means the vault changed, so the search is asked again. */
  items: readonly ItemSummary[];
  /** How long typing settles before the engine is asked. An empty query is asked at once. `VAULT_SETTLE_MS` when omitted. */
  settleMs?: number;
}

/** `createVaultList` and the search for a React view. `addCollection` and `guard` are read once by the controller. */
export function useVaultList({ search, destination, items, settleMs = VAULT_SETTLE_MS, ...sources }: VaultListOptions) {
  const changed = useRef(sources.onChanged);
  useEffect(() => {
    changed.current = sources.onChanged;
  }, [sources.onChanged]);
  const [list] = useState(() => createVaultList({ ...sources, onChanged: () => changed.current() }));
  const state = useSyncExternalStore(list.subscribe, list.getState);
  const { hits, status } = useVaultSearch({
    search,
    guard: sources.guard,
    request: { text: state.query, sort: state.sort, favoritesOnly: state.favoritesOnly, ...scopeFor(destination) },
    delayMs: state.query.trim() === "" ? 0 : settleMs,
    revision: items,
  });
  const { setQuery, setSort, setFavoritesOnly, choose, newItem, edit, cancelEdit, saved, askVault, cancelVault, addVault } = list;
  return {
    ...state, ...vaultListView(hits, items, state.selectedId), searchFailed: status === "failed",
    setQuery, setSort, setFavoritesOnly, choose, newItem, edit, cancelEdit, saved, askVault, cancelVault, addVault,
  };
}
