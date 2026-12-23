/**
 * The vault exports, driven. A sealed export takes a passphrase that leaves state after every run. A plain export writes
 * every secret unencrypted, so it is sent only after the person was asked and said yes.
 */
import type { ExportResult, MigrationClient, PlaintextKind } from "./migration.js";
import type { ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";

/** How much of a sealed export's content was not carried: versions left out and fields not carried. */
export const exportLeftOut = (result: ExportResult): number => result.report.versions_left_out + result.report.not_carried.length;

export interface SealedExportOptions {
  migration: Pick<MigrationClient, "exportSealed">;
  guard: ViewGuard;
  /** A full path to write to, or undefined when the person cancels. */
  pickPath: () => Promise<string | undefined>;
}

export interface SealedExportState {
  path: string;
  passphrase: string;
  overwrite: boolean;
  busy: boolean;
  done: ExportResult | undefined;
  error: string;
}

export function createSealedExport({ migration, guard, pickPath }: SealedExportOptions) {
  const store = createStore<SealedExportState>({ path: "", passphrase: "", overwrite: false, busy: false, done: undefined, error: "" });
  const fail = (error: string) => store.set({ error });
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: () => store.set({ passphrase: "" }),
    setPath: (path: string) => store.set({ path, done: undefined }),
    setPassphrase: (passphrase: string) => store.set({ passphrase }),
    setOverwrite: (overwrite: boolean) => store.set({ overwrite }),
    ready: () => store.get().path.trim() !== "" && store.get().passphrase !== "",
    choose: async () => {
      const picked = await guard(() => pickPath(), fail);
      if (picked) store.set({ path: picked, done: undefined });
    },
    run: async () => {
      store.set({ busy: true, error: "", done: undefined });
      const { path, passphrase, overwrite } = store.get();
      const done = await guard(() => migration.exportSealed(path.trim(), passphrase, overwrite), fail);
      // The passphrase leaves state on success and on refusal alike.
      store.set({ busy: false, passphrase: "", ...(done ? { done } : {}) });
    },
  };
}

export type SealedExportController = ReturnType<typeof createSealedExport>;

export const useSealedExport = (options: SealedExportOptions) => useController<SealedExportState, SealedExportController>(() => createSealedExport(options));

export interface PlainExportOptions {
  migration: Pick<MigrationClient, "exportPlaintext">;
  guard: ViewGuard;
  pickPath: () => Promise<string | undefined>;
  /** The kind chosen at first. */
  kind: PlaintextKind;
}

export interface PlainExportState {
  kind: PlaintextKind;
  path: string;
  overwrite: boolean;
  /** True while the person is being asked. */
  asking: boolean;
  busy: boolean;
  done: ExportResult | undefined;
  error: string;
}

export function createPlainExport({ migration, guard, pickPath, kind: first }: PlainExportOptions) {
  const store = createStore<PlainExportState>({ kind: first, path: "", overwrite: false, asking: false, busy: false, done: undefined, error: "" });
  const fail = (error: string) => store.set({ error });
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: () => store.set({ asking: false }),
    setKind: (kind: PlaintextKind) => store.set({ kind, done: undefined }),
    setPath: (path: string) => store.set({ path, done: undefined }),
    setOverwrite: (overwrite: boolean) => store.set({ overwrite }),
    ready: () => store.get().path.trim() !== "",
    choose: async () => {
      const picked = await guard(() => pickPath(), fail);
      if (picked) store.set({ path: picked, done: undefined });
    },
    ask: () => store.set({ asking: true }),
    cancel: () => store.set({ asking: false }),
    /** The person's yes. Without a question standing, nothing is written. */
    confirm: async () => {
      const { asking, kind, path, overwrite } = store.get();
      if (!asking) return;
      store.set({ asking: false, busy: true, error: "", done: undefined });
      const done = await guard(() => migration.exportPlaintext(kind, path.trim(), overwrite), fail);
      store.set({ busy: false, ...(done ? { done } : {}) });
    },
  };
}

export type PlainExportController = ReturnType<typeof createPlainExport>;

export const usePlainExport = (options: PlainExportOptions) => useController<PlainExportState, PlainExportController>(() => createPlainExport(options));
