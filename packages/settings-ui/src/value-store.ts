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

export function createPatchedSettings<S extends object>(client: PatchedSettingsClient<S>) {
  const store = createValueStore<PatchedSettingsState<S>>({ values: null, error: "" });
  let loading: Promise<void> | null = null;
  const load = (): Promise<void> => {
    loading ??= client.load().then(
      (values) => store.set({ values, error: "" }),
      (error: unknown) => store.set((s) => ({ ...s, error: errText(error) })),
    ).finally(() => {
      loading = null;
    });
    return loading;
  };
  const patch = async <K extends keyof S>(key: K, value: S[K]): Promise<void> => {
    const before = store.get().values;
    store.set((s) => ({ values: { ...(s.values ?? {}), [key]: value } as S, error: "" }));
    try {
      const next = await client.apply({ [key]: value } as unknown as S);
      store.set((s) => ({ values: { ...(s.values ?? {}), ...next } as S, error: "" }));
    } catch (error) {
      store.set({ values: before, error: errText(error) });
    }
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
