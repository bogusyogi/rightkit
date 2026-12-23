/**
 * The trash view's sequencing: the list, restore and purge, and when to read again. Outcomes come out as reasons; the app
 * words them.
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { TrashClient, TrashedItem } from "./items.js";
import { createLatest } from "./latest.js";
import type { ViewGuard } from "./records.js";
import { createStore } from "./requestQueue.js";

export interface TrashSources {
  trash: TrashClient;
  guard: ViewGuard;
  /** The vault's items changed. */
  onChanged: () => void;
}

export interface TrashState {
  entries: readonly TrashedItem[] | undefined;
  problem: "load" | "action" | undefined;
  notice: { kind: "restored" } | { kind: "purged"; count: number } | undefined;
  busy: boolean;
  /** The purge question is open. */
  purgeAsk: boolean;
}

export function createTrash({ trash, guard, onChanged }: TrashSources) {
  const store = createStore<TrashState>({ entries: undefined, problem: undefined, notice: undefined, busy: false, purgeAsk: false });
  // Replies to a request that has been overtaken are dropped.
  const latest = createLatest();
  const load = () => {
    latest.run(
      () => guard(() => trash.list(), () => store.set({ problem: "load" })),
      (entries) => store.set({ problem: undefined, entries }),
    );
  };
  const failed = () => store.set({ problem: "action" });
  const begin = () => store.set({ busy: true, notice: undefined, problem: undefined });
  return {
    getState: store.get,
    subscribe: store.subscribe,
    load,
    restore: async (id: string): Promise<void> => {
      begin();
      const done = await guard(() => trash.restore(id), failed);
      store.set({ busy: false });
      if (done === undefined) return;
      store.set({ notice: { kind: "restored" } });
      onChanged();
      load();
    },
    askPurge: () => store.set({ purgeAsk: true }),
    cancelPurge: () => store.set({ purgeAsk: false }),
    purge: async (): Promise<void> => {
      store.set({ purgeAsk: false });
      begin();
      const result = await guard(() => trash.purgeExpired(), failed);
      store.set({ busy: false });
      if (result === undefined) return;
      store.set({ notice: { kind: "purged", count: result.purged } });
      if (result.purged > 0) onChanged();
      load();
    },
  };
}

/** `createTrash` for a React view: read on open. `trash` and `guard` are read once. */
export function useTrash(sources: TrashSources) {
  const changed = useRef(sources.onChanged);
  useEffect(() => {
    changed.current = sources.onChanged;
  }, [sources.onChanged]);
  const [bin] = useState(() => createTrash({ ...sources, onChanged: () => changed.current() }));
  useEffect(() => { bin.load(); }, [bin]);
  const state = useSyncExternalStore(bin.subscribe, bin.getState);
  const { restore, askPurge, cancelPurge, purge } = bin;
  return { ...state, restore, askPurge, cancelPurge, purge };
}
