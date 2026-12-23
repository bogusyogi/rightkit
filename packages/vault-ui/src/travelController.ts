/**
 * Travel mode, driven: which collections leave, the folder they go to, and bringing them back. The engine moves the data
 * and keeps the record of what is away. The app words each result.
 */
import { errorText } from "./engine.js";
import type { ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";
import { toggleChosen, travelAvailable, travelLeaveRequest, type TravelClient, type TravelStatus } from "./travel.js";
import type { Collection } from "./vault.js";

export interface TravelNote {
  tone: "info" | "warn" | "bad";
  text: string;
}

export interface TravelWords {
  failed: string;
  /** Shown when there is no folder, or nothing to take is chosen. */
  chooseOne: string;
  left: (count: number, syncStateMoved: boolean) => string;
  returned: (count: number, stillAway: number) => string;
}

export interface TravelPanelOptions {
  travel: Pick<TravelClient, "status" | "leave" | "back">;
  vault: { collections: () => Promise<Collection[]> };
  guard: ViewGuard;
  /** A full folder path, or undefined when the person cancels. */
  pickFolder: () => Promise<string | undefined>;
  words: TravelWords;
}

export interface TravelPanelState {
  status: TravelStatus | undefined;
  collections: readonly Collection[];
  chosen: readonly string[];
  leaveFolder: string;
  returnFolder: string;
  busy: boolean;
  notice: TravelNote | undefined;
}

export function createTravelPanel({ travel, vault, guard, pickFolder, words }: TravelPanelOptions) {
  const store = createStore<TravelPanelState>({ status: undefined, collections: [], chosen: [], leaveFolder: "", returnFolder: "", busy: false, notice: undefined });
  const bad = (text: string): TravelNote => ({ tone: "bad", text });
  const failed = (message: string) => store.set({ notice: bad(message || words.failed) });
  const awayIds = (): readonly string[] => store.get().status?.collections ?? [];
  const available = (): Collection[] => travelAvailable(store.get().collections, awayIds());

  const load = async () => {
    const status = await guard(() => travel.status(), failed);
    if (status) store.set({ status });
    const collections = await guard(() => vault.collections(), failed);
    if (collections) store.set({ collections });
  };

  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => void load(),
    stop: () => {},
    load,
    awayIds,
    available,
    nameOf: (id: string): string => store.get().collections.find((c) => c.id === id)?.name ?? id,
    toggle: (id: string, on: boolean) => store.set({ chosen: toggleChosen(store.get().chosen, id, on) }),
    setLeaveFolder: (leaveFolder: string) => store.set({ leaveFolder }),
    setReturnFolder: (returnFolder: string) => store.set({ returnFolder }),
    leaveReady: () => store.get().chosen.length > 0 && store.get().leaveFolder.trim() !== "",
    returnReady: () => awayIds().length > 0 && store.get().returnFolder.trim() !== "",
    browse: async (field: "leaveFolder" | "returnFolder") => {
      store.set({ notice: undefined });
      try {
        const picked = await pickFolder();
        if (picked) store.set(field === "leaveFolder" ? { leaveFolder: picked } : { returnFolder: picked });
      } catch (e) {
        failed(errorText(e));
      }
    },
    leave: async () => {
      store.set({ notice: undefined });
      const request = travelLeaveRequest(store.get().leaveFolder, store.get().chosen, available());
      if (!request) { store.set({ notice: bad(words.chooseOne) }); return; }
      store.set({ busy: true });
      const result = await guard(() => travel.leave(request.folder, request.collections), failed);
      store.set({ busy: false });
      if (result) store.set({ notice: { tone: "info", text: words.left(result.away.length, result.sync_state) }, chosen: [] });
      await load();
    },
    bringBack: async () => {
      store.set({ notice: undefined });
      const folder = store.get().returnFolder.trim();
      if (folder === "") { store.set({ notice: bad(words.chooseOne) }); return; }
      store.set({ busy: true });
      const result = await guard(() => travel.back(folder), failed);
      store.set({ busy: false });
      if (result) store.set({ notice: { tone: result.away.length > 0 ? "warn" : "info", text: words.returned(result.returned.length, result.away.length) } });
      await load();
    },
  };
}

export type TravelPanelController = ReturnType<typeof createTravelPanel>;

export const useTravelPanel = (options: TravelPanelOptions) => useController<TravelPanelState, TravelPanelController>(() => createTravelPanel(options));
