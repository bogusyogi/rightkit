// A value shared by every component that reads it, and settings patched optimistically through the host: the new value shows
// at once and the old one returns if the host refuses it. Imports only `react`.
import { useCallback, useEffect, useSyncExternalStore } from "react";
import { errText } from "./errors.js";

export interface ValueStore<T> {
  get(): T;
  set(next: T | ((current: T) => T)): void;
  subscribe(listener: () => void): () => void;
}

export function createValueStore<T>(initial: T): ValueStore<T> {
  let value = initial;
  const listeners = new Set<() => void>();
  return {
    get: () => value,
    set: (next) => {
      value = typeof next === "function" ? (next as (current: T) => T)(value) : next;
      listeners.forEach((listener) => listener());
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
  };
}

export function useValueStore<T>(store: ValueStore<T>): T {
  return useSyncExternalStore(store.subscribe, store.get);
}

export interface PatchedSettingsClient<S> {
  load(): Promise<S>;
  /** Resolves with the settings the host now holds. */
  apply(patch: S): Promise<S>;
}

export interface PatchedSettingsState<S> {
  values: S | null;
  error: string;
}

/**
 * Each reply carries the whole document as the host held it when it answered, so a slow reply can be older than an edit
 * that is already on screen. A reply therefore never replaces a key that was edited after its request was sent, and a
 * refusal puts back only the refused key. A key that a load could not replace is read again once it is answered.
 */
export function createPatchedSettings<S extends object>(client: PatchedSettingsClient<S>) {
  type Key = keyof S;
  interface Edit {
    /** Requests for this key that have no answer yet. */
    pending: number;
    /** The request whose value is on screen; 0 when the screen shows `held`. */
    shown: number;
    /** When the last answer for this key arrived. */
    answered: number;
    /** The value the host last confirmed, and the request that confirmed it. */
    held: S[Key] | undefined;
    heldFrom: number;
  }
  const store = createValueStore<PatchedSettingsState<S>>({ values: null, error: "" });
  const edits = new Map<Key, Edit>();
  let clock = 0;
  let newestReply = 0;
  let loading: Promise<void> | null = null;
  /** Keys a load could not replace; the host may hold more under them than the screen shows. */
  const skipped = new Set<Key>();
  /** Whether the error on screen is a failed load. A good load removes only that one, never a refusal. */
  let loadFailed = false;

  /** What is on screen and may not be replaced by the reply to the request sent at `sent`. */
  const newerThan = (sent: number): Partial<S> => {
    const { values } = store.get();
    if (sent < newestReply) return values ?? {};
    newestReply = sent;
    return Object.fromEntries(
      Object.entries(values ?? {}).filter(([key]) => {
        const edit = edits.get(key as Key);
        return edit !== undefined && (edit.pending > 0 || edit.answered > sent);
      }),
    ) as Partial<S>;
  };

  const load = (): Promise<void> => {
    const sent = ++clock;
    loading ??= client.load().then(
      (reply) => {
        for (const [key, edit] of edits) {
          if (edit.pending === 0 && edit.answered <= sent) continue;
          skipped.add(key);
          // A refusal goes back to what the host holds now, unless a later request has already confirmed the key.
          if (edit.pending > 0 && sent > edit.heldFrom) edit.held = reply[key];
        }
        store.set((s) => ({ values: { ...reply, ...newerThan(sent) }, error: loadFailed ? "" : s.error }));
      },
      (error: unknown) => {
        loadFailed = true;
        store.set((s) => ({ ...s, error: errText(error) }));
      },
    ).finally(() => {
      loading = null;
      readSkipped();
    });
    return loading;
  };

  const readSkipped = (): void => {
    const answered = [...skipped].filter((key) => edits.get(key)!.pending === 0);
    if (answered.length === 0) return;
    answered.forEach((key) => skipped.delete(key));
    void load();
  };

  const patch = async <K extends keyof S>(key: K, value: S[K]): Promise<void> => {
    const sent = ++clock;
    const edit: Edit = edits.get(key) ?? { pending: 0, shown: 0, answered: 0, held: undefined, heldFrom: 0 };
    edits.set(key, edit);
    if (edit.pending === 0) edit.held = store.get().values?.[key];
    edit.pending += 1;
    edit.shown = sent;
    store.set((s) => ({ values: { ...(s.values ?? {}), [key]: value } as S, error: "" }));
    let reply: S;
    try {
      reply = await client.apply({ [key]: value } as unknown as S);
    } catch (error) {
      edit.pending -= 1;
      edit.answered = ++clock;
      loadFailed = false;
      store.set((s) => {
        if (edit.shown !== sent) return { ...s, error: errText(error) };
        edit.shown = 0;
        const values = { ...s.values } as S;
        if (edit.held === undefined) delete values[key];
        else values[key] = edit.held as S[K];
        const nothingRead = newestReply === 0 && Object.keys(values).length === 0;
        return { values: nothingRead ? null : values, error: errText(error) };
      });
      readSkipped();
      return;
    }
    edit.pending -= 1;
    edit.answered = ++clock;
    if (sent > edit.heldFrom) {
      edit.held = key in reply ? reply[key] : value;
      edit.heldFrom = sent;
    }
    const newer = newerThan(sent);
    store.set((s) => {
      const values = { ...(s.values ?? {}), ...reply, ...newer } as S;
      if (edit.shown === sent || edit.shown === 0) values[key] = edit.held as S[K];
      return { ...s, values };
    });
    readSkipped();
  };
  const reload = (): Promise<void> => {
    store.set((s) => ({ ...s, error: "" }));
    return load();
  };
  const clearError = (): void => store.set((s) => ({ ...s, error: "" }));
  return { store, load, patch, reload, clearError };
}

export type PatchedSettings<S extends object> = ReturnType<typeof createPatchedSettings<S>>;

/** Loads on first use. */
export function usePatchedSettings<S extends object>(settings: PatchedSettings<S>) {
  const state = useValueStore(settings.store);
  useEffect(() => {
    if (settings.store.get().values === null) void settings.load();
  }, [settings]);
  const patch = useCallback(<K extends keyof S>(key: K, value: S[K]) => settings.patch(key, value), [settings]);
  return { values: state.values, loaded: state.values !== null, error: state.error, patch, reload: settings.reload, clearError: settings.clearError };
}
