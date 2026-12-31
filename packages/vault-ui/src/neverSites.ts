/**
 * The settings list of sites the browser never offers to save on: read it, take a site back. The engine answers only an
 * unlocked vault, so a lock goes to the guard.
 */
import { useEffect, useState, useSyncExternalStore } from "react";
import type { BrowserClient } from "./browsers.js";
import { createLatest } from "./latest.js";
import type { ViewGuard } from "./records.js";
import { createStore } from "./requestQueue.js";

export interface NeverSitesSources {
  client: Pick<BrowserClient, "neverSites" | "allowSite">;
  guard: ViewGuard;
}

export interface NeverSitesState {
  /** Undefined until first read. */
  sites: readonly string[] | undefined;
  /** What the last call failed at; the app words it. */
  problem: "load" | "action" | undefined;
}

export function createNeverSites({ client, guard }: NeverSitesSources) {
  const store = createStore<NeverSitesState>({ sites: undefined, problem: undefined });
  // Replies to a read that has been overtaken are dropped.
  const latest = createLatest();
  const read = () => {
    latest.run(
      () => guard(() => client.neverSites(), () => store.set({ problem: "load" })),
      (sites) => store.set({ sites }),
    );
  };
  return {
    getState: store.get,
    subscribe: store.subscribe,
    load: () => {
      store.set({ problem: undefined });
      read();
    },
    remove: async (origin: string): Promise<void> => {
      store.set({ problem: undefined });
      await guard(() => client.allowSite(origin), () => store.set({ problem: "action" }));
      read();
    },
  };
}

/** `createNeverSites` for a React view: read on open. `client` and `guard` are read once. */
export function useNeverSites(sources: NeverSitesSources) {
  const [list] = useState(() => createNeverSites(sources));
  useEffect(() => { list.load(); }, [list]);
  const state = useSyncExternalStore(list.subscribe, list.getState);
  const { remove } = list;
  return { ...state, remove };
}
