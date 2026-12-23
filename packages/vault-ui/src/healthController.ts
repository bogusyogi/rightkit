/**
 * The health screen, driven: the local report, the opt-in breach check, and the developer file scan with its folder
 * list. The person says yes before either opt-in call is made; the view asks. No wording lives here.
 */
import { filterHealth, MAX_DEV_FOLDERS, type DevFinding, type HealthClient, type HealthFilter, type HealthReport, type ItemHealth } from "./health.js";
import type { ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";

/** A picked folder joins the list unless it is there already or the engine would take no more. */
export function addDevFolder(folders: readonly string[], picked: string): { folders: string[] } | "present" | "full" {
  if (folders.includes(picked)) return "present";
  if (folders.length >= MAX_DEV_FOLDERS) return "full";
  return { folders: [...folders, picked] };
}

/** The rows a filter lists, each with the item it reports on when the window holds it. */
export function healthRows<I extends { id: string }>(report: HealthReport | undefined, items: readonly I[], filter: HealthFilter): { health: ItemHealth; item: I | undefined }[] {
  if (!report) return [];
  const byId = new Map(items.map((i) => [i.id, i]));
  return filterHealth(report.items, filter).map((health) => ({ health, item: byId.get(health.item_id) }));
}

export interface HealthViewOptions {
  health: Pick<HealthClient, "report" | "breachCheck" | "devFiles">;
  guard: ViewGuard;
  /** A full folder path, or undefined when the person cancels. */
  pickFolder: () => Promise<string | undefined>;
  words: { failed: string; scanFailed: string; foldersFull: string };
}

export interface HealthViewState {
  report: HealthReport | undefined;
  busy: boolean;
  breaching: boolean;
  error: string;
  folders: readonly string[];
  findings: readonly DevFinding[] | undefined;
  scanning: boolean;
  scanError: string;
  folderError: string;
}

export function createHealthView({ health, guard, pickFolder, words }: HealthViewOptions) {
  const store = createStore<HealthViewState>({ report: undefined, busy: false, breaching: false, error: "", folders: [], findings: undefined, scanning: false, scanError: "", folderError: "" });

  const load = async () => {
    store.set({ busy: true, error: "" });
    const next = await guard(() => health.report(), () => store.set({ error: words.failed }));
    store.set({ busy: false, ...(next ? { report: next } : {}) });
  };

  return {
    get: store.get,
    subscribe: store.subscribe,
    // Read once when the view opens. A later read would wipe the breach answers, so it happens only when asked.
    start: () => void load(),
    stop: () => {},
    load,
    breachCheck: async () => {
      store.set({ breaching: true, error: "" });
      const next = await guard(() => health.breachCheck(), (error) => store.set({ error }));
      store.set({ breaching: false, ...(next ? { report: next } : {}) });
    },
    addFolder: async () => {
      store.set({ folderError: "" });
      const picked = await guard(() => pickFolder(), (folderError) => store.set({ folderError }));
      if (!picked) return;
      const added = addDevFolder(store.get().folders, picked);
      if (added === "present") return;
      if (added === "full") { store.set({ folderError: words.foldersFull }); return; }
      store.set({ folders: added.folders, findings: undefined });
    },
    removeFolder: (folder: string) => store.set({ folders: store.get().folders.filter((f) => f !== folder), findings: undefined }),
    scan: async () => {
      store.set({ scanning: true, scanError: "", findings: undefined });
      const next = await guard(() => health.devFiles(store.get().folders), (message) => store.set({ scanError: message || words.scanFailed }));
      store.set({ scanning: false, ...(next ? { findings: next.findings } : {}) });
    },
  };
}

export type HealthViewController = ReturnType<typeof createHealthView>;

export const useHealthView = (options: HealthViewOptions) => useController<HealthViewState, HealthViewController>(() => createHealthView(options));
