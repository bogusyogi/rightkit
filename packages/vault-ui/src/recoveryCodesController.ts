/**
 * The one-time recovery codes of one item, driven. Taking a code consumes it: the engine returns it once and it is held
 * only until it is hidden or the view unmounts. Replacing is a whole-list write. Each write takes the item as it is shown
 * now, so the engine checks the revision the person was looking at.
 */
import { useEffect, useRef } from "react";
import { runAction, type RecordClient, type RecoveryCodeStatus, type ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";
import type { ItemSummary } from "./vault.js";

export interface RecoveryCodesOptions {
  records: Pick<RecordClient, "recoveryCodes">;
  guard: ViewGuard;
  /** The words for a refusal. */
  explain: (e: unknown) => string;
  copySecret: (text: string) => Promise<unknown>;
  words: { taken: string; replaced: string; copied: string };
  onChanged: () => void;
}

export interface RecoveryCodesState {
  status: RecoveryCodeStatus | "failed" | undefined;
  note: string;
  /** A taken code, while it is shown. */
  taken: string | undefined;
  editing: boolean;
  /** The new list being typed, one code per line. */
  draft: string;
}

type CodedItem = Pick<ItemSummary, "id" | "revision">;

/** The count of codes, once it has been read. */
export const codesLeft = (status: RecoveryCodesState["status"]): RecoveryCodeStatus | undefined =>
  typeof status === "object" ? status : undefined;

/** Whether a code can be taken: the count is known and one is left. */
export const canTakeCode = (status: RecoveryCodesState["status"]): boolean => (codesLeft(status)?.left ?? 0) !== 0;

export function createRecoveryCodes({ records, guard, explain, copySecret, words, onChanged }: RecoveryCodesOptions) {
  const store = createStore<RecoveryCodesState>({ status: undefined, note: "", taken: undefined, editing: false, draft: "" });
  const run = (work: () => Promise<string | undefined>) => runAction(guard, work, (note) => store.set({ note }), explain);
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: () => store.set({ taken: undefined, draft: "" }),
    /** Reads how many codes are left. Returns a cancel, for an answer that is no longer wanted. */
    watch: (id: string): (() => void) => {
      let live = true;
      void guard(() => records.recoveryCodes.status(id), () => { if (live) store.set({ status: "failed" }); })
        .then((status) => { if (live && status) store.set({ status }); });
      return () => { live = false; };
    },
    /** Consumes a code. Ask the person first. */
    take: (item: CodedItem) => run(async () => {
      const taken = await records.recoveryCodes.take(item.id, item.revision);
      store.set({ taken });
      onChanged();
      return words.taken;
    }),
    copy: () => {
      const { taken } = store.get();
      if (taken === undefined) return;
      run(async () => { await copySecret(taken); return words.copied; });
    },
    hide: () => store.set({ taken: undefined }),
    toggleEditing: () => store.set({ editing: !store.get().editing, note: "" }),
    cancel: () => store.set({ editing: false, draft: "" }),
    setDraft: (draft: string) => store.set({ draft }),
    ready: () => store.get().draft.trim() !== "",
    /** Replaces the whole list. Ask the person first. */
    save: (item: CodedItem) => {
      const { draft } = store.get();
      run(async () => {
        const status = await records.recoveryCodes.replace(item.id, item.revision, draft);
        store.set({ status, draft: "", editing: false });
        onChanged();
        return words.replaced;
      });
    },
  };
}

export type RecoveryCodesController = ReturnType<typeof createRecoveryCodes>;

/**
 * The codes of one item for one view. The count is read again whenever the item or its revision changes. Key the view by
 * item id, so a taken code never carries to another item. `onChanged` is always the latest.
 */
export function useRecoveryCodes(options: RecoveryCodesOptions, item: CodedItem) {
  const changed = useRef(options.onChanged);
  changed.current = options.onChanged;
  const bound = useController<RecoveryCodesState, RecoveryCodesController>(() => createRecoveryCodes({ ...options, onChanged: () => changed.current() }));
  const controller = bound[1];
  useEffect(() => controller.watch(item.id), [controller, item.id, item.revision]);
  return bound;
}
