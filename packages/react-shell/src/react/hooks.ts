import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { ThemeChoice, ThemeStorage, ThemeStore } from "../theme.js";

/* Focus and dismiss hooks live in @rightkit/platform-ui/headless (no app-shell peer needed). */
export { useFocusTrap, useLatest, useModalDismiss } from "@rightkit/platform-ui/headless";

/** Media-query subscription (narrow layout, reduced motion). */
export function useMediaQuery(query: string): boolean {
  const [matches, setMatches] = useState(() => (typeof window !== "undefined" && window.matchMedia ? window.matchMedia(query).matches : false));
  useEffect(() => {
    if (typeof window === "undefined" || !window.matchMedia) return;
    const mq = window.matchMedia(query);
    const on = () => setMatches(mq.matches);
    on();
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, [query]);
  return matches;
}

export interface PersistedStateOptions<T> {
  /** Storage; default `window.localStorage` when available. `null` keeps the value in memory only. */
  storage?: ThemeStorage | null;
  /** Parse the stored string. Default `JSON.parse`. A throw falls back to the initial value. */
  parse?: (raw: string) => T;
  /** Serialise for storage. Default `JSON.stringify`. */
  serialize?: (value: T) => string;
}

function defaultPersistStorage(): ThemeStorage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

/**
 * `useState` that survives a reload. `key` null keeps the value in memory. Reads and writes never throw: unavailable or
 * corrupt storage yields the initial value and the write is dropped. The stored value is read once at mount, so change
 * `key` only together with a remount.
 */
export function usePersistedState<T>(key: string | null, initial: T, options: PersistedStateOptions<T> = {}): [T, (next: T | ((prev: T) => T)) => void] {
  // The setter is memoised on key only, so it reads the current storage and serializer through this ref at call time.
  const optionsRef = useRef(options);
  optionsRef.current = options;
  const storage = () => (optionsRef.current.storage !== undefined ? optionsRef.current.storage : defaultPersistStorage());
  const [value, setValue] = useState<T>(() => {
    if (key === null) return initial;
    try {
      const raw = storage()?.getItem(key);
      if (raw === null || raw === undefined) return initial;
      const { parse } = optionsRef.current;
      return parse ? parse(raw) : (JSON.parse(raw) as T);
    } catch {
      return initial;
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  });
  const latest = useRef(value);
  const set = useCallback(
    (next: T | ((prev: T) => T)) => {
      const resolved = typeof next === "function" ? (next as (prev: T) => T)(latest.current) : next;
      latest.current = resolved;
      if (key !== null) {
        try {
          const { serialize } = optionsRef.current;
          storage()?.setItem(key, serialize ? serialize(resolved) : JSON.stringify(resolved));
        } catch {
          /* storage unavailable or full */
        }
      }
      setValue(resolved);
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [key],
  );
  return [value, set];
}

/**
 * Draws a canvas frame by frame: `paint` gets a time that starts at `start` and grows by `step` each frame. While the
 * system asks for reduced motion it draws one still frame instead. Put the returned ref on the canvas.
 */
export function useCanvasAnimation(paint: (context: CanvasRenderingContext2D, time: number) => void, { start = 0, step }: { start?: number; step: number }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const latest = useRef(paint);
  latest.current = paint;
  const time = useRef(start);
  const still = useMediaQuery("(prefers-reduced-motion: reduce)");
  useEffect(() => {
    const context = canvas.current?.getContext("2d");
    if (!context) return;
    if (still) {
      latest.current(context, time.current);
      return;
    }
    const draw = () => {
      latest.current(context, time.current);
      time.current += step;
      frame = requestAnimationFrame(draw);
    };
    let frame = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(frame);
  }, [still, step]);
  return canvas;
}

/** The choice kept by a `createThemeStore` store, read again each time the store reports it, and its save. */
export function useStoredThemeChoice(store: Pick<ThemeStore, "read" | "save" | "subscribe">): [ThemeChoice, (choice: ThemeChoice) => void] {
  const choice = useSyncExternalStore(store.subscribe, store.read, store.read);
  return [choice, store.save];
}
