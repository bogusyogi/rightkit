/**
 * The blocks of one item's detail: its earlier versions, its attached files and the agents that may use it. Loading, the
 * confirm questions and the write sequencing are here; the app draws them, picks the files and supplies the words.
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { agentsForItem, type AgentPrincipal } from "./agents.js";
import { errorText } from "./engine.js";
import {
  explainRefusal, replaceAttachment, runAction, saveAttachment,
  type AttachmentInfo, type PendingReplace, type RecordClient, type RefusalWords, type VersionInfo, type ViewGuard,
} from "./records.js";
import { createStore } from "./store.js";

export interface ItemVersionsSources {
  versions: Pick<RecordClient["versions"], "list" | "restore" | "clear">;
  guard: ViewGuard;
  /** The item. */
  id: string;
  onChanged: () => void;
  words: { restored: string; cleared: string; refusals: RefusalWords };
}

export interface ItemVersionsState {
  /** Undefined until the engine has answered. */
  list: VersionInfo[] | "failed" | undefined;
  note: string;
  confirmClear: boolean;
}

export function createItemVersions({ versions, guard, id, onChanged, words }: ItemVersionsSources) {
  const store = createStore<ItemVersionsState>({ list: undefined, note: "", confirmClear: false });
  const setNote = (note: string) => store.set({ note });
  const explain = (e: unknown) => explainRefusal(e, words.refusals, errorText);
  return {
    getState: store.getState,
    subscribe: store.subscribe,
    /** Reads the list. Returns a cancel, after which the reply is dropped. */
    load: () => {
      let live = true;
      void guard(() => versions.list(id), () => { if (live) store.set({ list: "failed" }); }).then((list) => {
        if (live && list) store.set({ list });
      });
      return () => { live = false; };
    },
    restore: (version: Pick<VersionInfo, "revision">) => runAction(guard, async () => {
      await versions.restore(id, version.revision);
      onChanged();
      return words.restored;
    }, setNote, explain),
    askClear: () => store.set({ confirmClear: true }),
    cancelClear: () => store.set({ confirmClear: false }),
    clear: () => {
      store.set({ confirmClear: false });
      runAction(guard, async () => {
        await versions.clear(id);
        onChanged();
        return words.cleared;
      }, setNote, explain);
    },
  };
}

/** `createItemVersions` for a React view. A new `revision` reads the list again. Other sources are read once per item. */
export function useItemVersions({ revision, ...sources }: ItemVersionsSources & { revision: number }) {
  const changed = useRef(sources.onChanged);
  useEffect(() => {
    changed.current = sources.onChanged;
  }, [sources.onChanged]);
  const make = () => ({ id: sources.id, store: createItemVersions({ ...sources, onChanged: () => changed.current() }) });
  const [held, setHeld] = useState(make);
  if (held.id !== sources.id) setHeld(make);
  const history = held.store;
  useEffect(() => history.load(), [history, revision]);
  const state = useSyncExternalStore(history.subscribe, history.getState);
  const { restore, askClear, cancelClear, clear } = history;
  return { ...state, restore, askClear, cancelClear, clear };
}

export interface ItemAttachmentsSources {
  attachments: RecordClient["attachments"];
  guard: ViewGuard;
  /** The item. */
  id: string;
  /** The host's pickers: a full path, or undefined when the person cancels. */
  pickFile: () => Promise<string | undefined>;
  pickSave: () => Promise<string | undefined>;
  onChanged: () => void;
  words: { added: string; saved: string; removed: string; refusals: RefusalWords };
}

export interface ItemAttachmentsState {
  list: AttachmentInfo[] | "failed" | undefined;
  note: string;
  /** A save that found a file at the chosen place. */
  pending: PendingReplace | undefined;
  confirmRemove: AttachmentInfo | undefined;
  confirmReplace: boolean;
}

export function createItemAttachments({ attachments, guard, id, pickFile, pickSave, onChanged, words }: ItemAttachmentsSources) {
  const store = createStore<ItemAttachmentsState>({
    list: undefined, note: "", pending: undefined, confirmRemove: undefined, confirmReplace: false,
  });
  const setNote = (note: string) => store.set({ note });
  const explain = (e: unknown) => explainRefusal(e, words.refusals, errorText);
  return {
    getState: store.getState,
    subscribe: store.subscribe,
    load: () => {
      let live = true;
      void guard(() => attachments.list(id), () => { if (live) store.set({ list: "failed" }); }).then((list) => {
        if (live && list) store.set({ list });
      });
      return () => { live = false; };
    },
    /** Seals a picked file into the item at `revision`. */
    add: (revision: number) => runAction(guard, async () => {
      const path = await pickFile();
      if (!path) return undefined;
      await attachments.add(id, revision, path);
      onChanged();
      return words.added;
    }, setNote, explain),
    /** Writes a file out. An existing one is never written over here: it waits in `pending`. */
    save: (file: Pick<AttachmentInfo, "id">) => runAction(guard, async () => {
      const path = await pickSave();
      if (!path) return undefined;
      const found = await saveAttachment(attachments, id, file.id, path);
      store.set({ pending: found });
      return found ? words.refusals.alreadyExists : words.saved;
    }, setNote, explain),
    askReplace: () => store.set({ confirmReplace: true }),
    cancelReplace: () => store.set({ confirmReplace: false }),
    replace: () => {
      const { pending } = store.getState();
      store.set({ confirmReplace: false });
      if (!pending) return;
      runAction(guard, async () => {
        await replaceAttachment(attachments, id, pending);
        store.set({ pending: undefined });
        return words.saved;
      }, setNote, explain);
    },
    askRemove: (file: AttachmentInfo) => store.set({ confirmRemove: file }),
    cancelRemove: () => store.set({ confirmRemove: undefined }),
    remove: (revision: number) => {
      const file = store.getState().confirmRemove;
      store.set({ confirmRemove: undefined });
      if (!file) return;
      runAction(guard, async () => {
        await attachments.remove(id, revision, file.id);
        onChanged();
        return words.removed;
      }, setNote, explain);
    },
  };
}

/** `createItemAttachments` for a React view. A new `revision` reads the list again. Other sources are read once per item. */
export function useItemAttachments({ revision, ...sources }: ItemAttachmentsSources & { revision: number }) {
  const changed = useRef(sources.onChanged);
  useEffect(() => {
    changed.current = sources.onChanged;
  }, [sources.onChanged]);
  const make = () => ({ id: sources.id, store: createItemAttachments({ ...sources, onChanged: () => changed.current() }) });
  const [held, setHeld] = useState(make);
  if (held.id !== sources.id) setHeld(make);
  const files = held.store;
  useEffect(() => files.load(), [files, revision]);
  const state = useSyncExternalStore(files.subscribe, files.getState);
  const { save, askReplace, cancelReplace, replace, askRemove, cancelRemove } = files;
  return {
    ...state, save, askReplace, cancelReplace, replace, askRemove, cancelRemove,
    add: () => files.add(revision),
    remove: () => files.remove(revision),
  };
}

export type ItemAgents = { state: "loading" } | { state: "failed" } | { state: "ok"; names: string[] };

/** The agents that may use one item. Nothing is claimed until the engine answers. Returns a cancel. */
export function loadItemAgents(
  principals: () => Promise<readonly AgentPrincipal[]>,
  itemId: string,
  accept: (agents: ItemAgents) => void,
): () => void {
  let live = true;
  accept({ state: "loading" });
  principals().then(
    (list) => { if (live) accept({ state: "ok", names: agentsForItem(list, itemId).map((p) => p.display_name) }); },
    () => { if (live) accept({ state: "failed" }); },
  );
  return () => { live = false; };
}

/** `loadItemAgents` for a React view. `principals` must keep its identity between renders. */
export function useItemAgents(principals: () => Promise<readonly AgentPrincipal[]>, itemId: string): ItemAgents {
  const [agents, setAgents] = useState<ItemAgents>({ state: "loading" });
  useEffect(() => loadItemAgents(principals, itemId, setAgents), [principals, itemId]);
  return agents;
}
