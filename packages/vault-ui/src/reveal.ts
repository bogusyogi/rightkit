import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";

/** How long a revealed secret stays on screen. */
export const REVEAL_MS = 20_000;

/**
 * Holds one revealed value, and only while it is shown. It is dropped when the timer ends, on `hide`, when the page is
 * hidden, and on unmount (lock replaces the view, so locking unmounts it). Never logged, never put in storage, never
 * kept in a ref or closure beyond the state below.
 */
export function useTimedSecret(ms: number = REVEAL_MS) {
  const [value, setValue] = useState<string | undefined>();
  const [secondsLeft, setSecondsLeft] = useState(0);
  const timer = useRef<number | undefined>(undefined);
  // Bumped on every show and hide, so a reveal that returns after the user moved on is discarded.
  const epoch = useRef(0);

  const stop = useCallback(() => {
    if (timer.current !== undefined) window.clearInterval(timer.current);
    timer.current = undefined;
  }, []);

  const hide = useCallback(() => {
    epoch.current += 1;
    stop();
    setValue(undefined);
    setSecondsLeft(0);
  }, [stop]);

  /** Ask for a value with `load`; it is shown only if nothing else happened in between. */
  const show = useCallback(async (load: () => Promise<string>) => {
    const mine = ++epoch.current;
    const next = await load();
    if (mine !== epoch.current) return;
    stop();
    const until = Date.now() + ms;
    setValue(next);
    setSecondsLeft(Math.ceil(ms / 1000));
    timer.current = window.setInterval(() => {
      const left = Math.ceil((until - Date.now()) / 1000);
      if (left <= 0) hide();
      else setSecondsLeft(left);
    }, 1000);
  }, [ms, stop, hide]);

  useEffect(() => {
    const onVisibility = () => { if (document.hidden) hide(); };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      epoch.current += 1;
      stop();
    };
  }, [hide, stop]);

  return { value, secondsLeft, show, hide } as const;
}

export interface SecretRevealSources {
  /** Reads the value, once for each reveal and each copy. */
  load: () => Promise<string>;
  /** `copySecret` of `createSecretClipboard`, which reads through `load` so a lock during the read stops the copy. */
  copySecret: (load: () => Promise<string>) => Promise<void>;
  /** The app's wording for a refused read. */
  describe: (error: unknown) => string;
  /** The app's wording for a browser that refused the copy. */
  copyFailed: string;
}

export interface SecretRevealState {
  copied: boolean;
  error: string;
}

/** The reveal and copy sequence of one secret field. The value itself is only ever held by `show`. */
export function createSecretReveal(sources: SecretRevealSources) {
  let state: SecretRevealState = { copied: false, error: "" };
  const listeners = new Set<() => void>();
  const set = (patch: Partial<SecretRevealState>) => {
    state = { ...state, ...patch };
    for (const listener of listeners) listener();
  };
  return {
    getState: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    reveal: async (show: (load: () => Promise<string>) => Promise<void>): Promise<void> => {
      set({ error: "" });
      try {
        await show(sources.load);
      } catch (e) {
        set({ error: sources.describe(e) });
      }
    },
    copy: async (): Promise<void> => {
      set({ error: "", copied: false });
      try {
        await sources.copySecret(sources.load);
        set({ copied: true });
      } catch (e) {
        set({ error: e instanceof DOMException ? sources.copyFailed : sources.describe(e) });
      }
    },
  };
}

/**
 * `createSecretReveal` for a React view, with the value on a timer. A new `key` (another item or field) starts masked.
 * `sources` is read when `key` changes.
 */
export function useSecretReveal(key: string, sources: SecretRevealSources) {
  const { value, secondsLeft, show, hide } = useTimedSecret();
  const [held, setHeld] = useState(() => ({ key, field: createSecretReveal(sources) }));
  if (held.key !== key) setHeld({ key, field: createSecretReveal(sources) });
  useEffect(() => hide, [key, hide]);
  const { field } = held;
  const state = useSyncExternalStore(field.subscribe, field.getState);
  return { ...state, value, secondsLeft, hide, reveal: () => void field.reveal(show), copy: () => void field.copy() };
}

/**
 * The identity of each shown secret of an item: a view remounts (and so drops the value) when its key changes. A new
 * revision drops a revealed secret and one-time code. A counter code survives it, because asking for the next one is
 * itself a new revision; another item drops everything.
 */
export function revealKeys(item: { id: string; revision: number | string }) {
  return {
    secret: (field: string) => `${item.id}:${item.revision}:${field}`,
    totp: `totp:${item.id}:${item.revision}`,
    hotp: `hotp:${item.id}`,
  };
}
