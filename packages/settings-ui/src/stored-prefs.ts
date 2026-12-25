// Per-device preferences in web storage, validated field by field on load.
import { useEffect, useState } from "react";

export interface StoredPrefsOptions<T extends object> {
  key: string;
  defaults: T;
  /** Allowed values per field. A field not listed must have the same type as its default. */
  allowed?: { [K in keyof T]?: readonly T[K][] };
}

export interface StoredPrefs<T extends object> {
  load(): T;
  save(prefs: T): void;
  /** Calls `listener` with the preferences after each `save` in this window. Returns the unsubscribe function. */
  subscribe(listener: (prefs: T) => void): () => void;
}

export function createStoredPrefs<T extends object>({ key, defaults, allowed }: StoredPrefsOptions<T>): StoredPrefs<T> {
  const listeners = new Set<(prefs: T) => void>();
  return {
    load() {
      try {
        const raw = localStorage.getItem(key);
        if (!raw) return { ...defaults };
        const p = JSON.parse(raw) as Partial<T>;
        const loaded: T = { ...defaults };
        for (const field of Object.keys(defaults) as (keyof T)[]) {
          const value = p[field] as T[keyof T];
          const values = allowed?.[field] as readonly T[keyof T][] | undefined;
          if (values ? values.includes(value) : typeof value === typeof defaults[field]) loaded[field] = value;
        }
        return loaded;
      } catch {
        return { ...defaults };
      }
    },
    save(prefs) {
      try {
        localStorage.setItem(key, JSON.stringify(prefs));
      } catch {
        /* storage unavailable: preference applies for this session only */
      }
      for (const listener of [...listeners]) listener(prefs);
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}

/** The current preferences of a `createStoredPrefs` store; a save in any mounted view updates every reader. */
export function useStoredPrefs<T extends object>(store: Pick<StoredPrefs<T>, "load" | "subscribe">): T {
  const [prefs, setPrefs] = useState(() => store.load());
  useEffect(() => store.subscribe(setPrefs), [store]);
  return prefs;
}
