/**
 * The enrolled workloads, driven: the list, revoking one, and the signed revocation list to carry to a machine.
 * Enrolling is `enrollController.ts`. The app supplies the words.
 */
import type { ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";
import type { Workload, WorkloadClient } from "./workloads.js";

export interface WorkloadListOptions {
  workloads: Pick<WorkloadClient, "list" | "revoke" | "revocations">;
  guard: ViewGuard;
  words: { failed: string };
  copyText: (text: string) => Promise<unknown>;
}

export interface WorkloadListState {
  list: readonly Workload[];
  /** The sequence number of the current revocation list. */
  seq: number;
  loaded: boolean;
  /** The revocation list while it is shown. */
  document: string | undefined;
  copied: boolean;
  notice: string;
}

export function createWorkloadList({ workloads, guard, words, copyText }: WorkloadListOptions) {
  const store = createStore<WorkloadListState>({ list: [], seq: 0, loaded: false, document: undefined, copied: false, notice: "" });
  const load = async () => {
    const next = await guard(() => workloads.list(), (notice) => store.set({ notice }));
    if (next) store.set({ list: next.workloads, seq: next.revocation_seq, loaded: true });
  };
  const failed = () => store.set({ notice: words.failed });
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => void load(),
    stop: () => {},
    load,
    /** Revokes a workload and shows the new list. Ask the person first. */
    revoke: async (workload: Pick<Workload, "id">) => {
      store.set({ notice: "", copied: false });
      await guard(async () => {
        const r = await workloads.revoke(workload.id);
        store.set({ document: r.document });
        await load();
      }, failed);
    },
    toggleDocument: async () => {
      if (store.get().document !== undefined) { store.set({ document: undefined }); return; }
      store.set({ copied: false });
      await guard(async () => { store.set({ document: (await workloads.revocations()).document }); }, failed);
    },
    copy: async () => {
      await guard(async () => {
        const { document } = store.get();
        if (!document) return;
        await copyText(document);
        store.set({ copied: true });
      });
    },
  };
}

export type WorkloadListController = ReturnType<typeof createWorkloadList>;

export const useWorkloadList = (options: WorkloadListOptions) => useController<WorkloadListState, WorkloadListController>(() => createWorkloadList(options));
