/** The owner event log as a view holds it: the rows, a read under way and a refusal. */
import { useEffect, useState, useSyncExternalStore } from "react";
import type { EventsClient, VaultEvent } from "./events.js";
import type { ViewGuard } from "./records.js";
import { createStore } from "./requestQueue.js";

/** The app's words for an event kind. A kind it does not name (a newer engine's) shows as `unknown`. */
export const eventLabel = (kind: string, names: Readonly<Record<string, string | undefined>>, unknown: string): string =>
  names[kind] ?? unknown;

export interface OwnerEventsState {
  rows: VaultEvent[] | undefined;
  busy: boolean;
  /** The last read was refused. */
  failed: boolean;
  /** The refusal's words, empty when it had none. */
  problem: string;
}

export function createOwnerEvents(events: Pick<EventsClient, "list">, guard: ViewGuard) {
  const store = createStore<OwnerEventsState>({ rows: undefined, busy: false, failed: false, problem: "" });
  return {
    getState: store.get,
    subscribe: store.subscribe,
    load: async (): Promise<void> => {
      store.set({ busy: true, failed: false, problem: "" });
      const rows = await guard(() => events.list(), (problem) => store.set({ failed: true, problem }));
      store.set({ busy: false });
      if (rows) store.set({ rows });
    },
  };
}

/** `createOwnerEvents` for a React view: read on open and on `load`. Arguments are read once. */
export function useOwnerEvents(events: Pick<EventsClient, "list">, guard: ViewGuard) {
  const [log] = useState(() => createOwnerEvents(events, guard));
  useEffect(() => { void log.load(); }, [log]);
  const state = useSyncExternalStore(log.subscribe, log.getState);
  return { ...state, load: log.load };
}
