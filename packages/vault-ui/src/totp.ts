/**
 * One-time codes on screen. The seed stays in the engine; this holds one time-limited code, counts it down, asks for the
 * next one when it ends, and never shows an expired code as current. Also the rule for how long a made HOTP code shows.
 */
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { HotpCode, ViewGuard } from "./records.js";
import type { TotpCode } from "./vault.js";

export interface TotpState {
  code: TotpCode | undefined;
  /** `none`: the first read failed, so there is nothing to show at all. */
  loaded: "pending" | "ok" | "none";
  secondsLeft: number;
  /** The last read was refused for a reason other than a lock. */
  failed: boolean;
  /** The guard's words for that refusal, empty when `failed` is false. */
  error: string;
}

const INITIAL: TotpState = { code: undefined, loaded: "pending", secondsLeft: 0, failed: false, error: "" };

export function createTotp(read: () => Promise<TotpCode>, guard: ViewGuard) {
  let state = INITIAL;
  const listeners = new Set<() => void>();
  let timer: ReturnType<typeof setInterval> | undefined;
  // Moves on every start and stop, so a reply for an earlier one is dropped.
  let run = 0;

  const set = (patch: Partial<TotpState>) => {
    state = { ...state, ...patch };
    for (const listener of listeners) listener();
  };
  const halt = () => {
    if (timer !== undefined) clearInterval(timer);
    timer = undefined;
  };

  const refresh = async (): Promise<void> => {
    const mine = run;
    set({ failed: false, error: "" });
    const next = await guard(read, (error) => { if (mine === run) set({ failed: true, error }); });
    if (mine !== run) return;
    halt();
    if (!next) {
      set({ code: undefined, secondsLeft: 0, loaded: state.loaded === "ok" ? "ok" : "none" });
      return;
    }
    set({ code: next, secondsLeft: Math.max(1, next.valid_for_seconds), loaded: "ok" });
    timer = setInterval(() => {
      const secondsLeft = Math.max(0, state.secondsLeft - 1);
      set({ secondsLeft });
      if (secondsLeft === 0) {
        halt();
        void refresh();
      }
    }, 1_000);
  };

  return {
    getState: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    /** Reads the code and keeps it current. Returns the stop, which drops the code. */
    start: () => {
      run += 1;
      void refresh();
      return () => {
        run += 1;
        halt();
        state = INITIAL;
      };
    },
  };
}

/** The live code of one item. `totp` and `guard` must keep their identity between renders. */
export function useTotp(totp: (id: string) => Promise<TotpCode>, id: string, guard: ViewGuard): TotpState {
  const source = useMemo(() => createTotp(() => totp(id), guard), [totp, id, guard]);
  useEffect(() => source.start(), [source]);
  return useSyncExternalStore(source.subscribe, source.getState);
}

/** How long a code asked for by hand stays on screen. Every read counts as activity, so it must end. */
export const TOTP_REVEAL_MS = 30_000;

export interface TotpRevealState {
  shown: boolean;
  code: string | undefined;
  secondsLeft: number;
  /** The last read was refused for a reason other than a lock. */
  failed: boolean;
  /** The guard's words for that refusal, empty when `failed` is false. */
  error: string;
}

const HIDDEN: TotpRevealState = { shown: false, code: undefined, secondsLeft: 0, failed: false, error: "" };

/**
 * A code that is read only when asked for, kept current while it shows, and dropped after `ms` or on `hide`. `read` and
 * `guard` are those of `createTotp`.
 */
export function createTotpReveal(read: () => Promise<TotpCode>, guard: ViewGuard, ms: number = TOTP_REVEAL_MS) {
  let state = HIDDEN;
  const listeners = new Set<() => void>();
  let release: (() => void) | undefined;
  const set = (next: TotpRevealState) => {
    state = next;
    for (const listener of listeners) listener();
  };
  const end = (next: TotpRevealState) => {
    release?.();
    release = undefined;
    set(next);
  };
  return {
    getState: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    show: () => {
      if (release) return;
      const source = createTotp(read, guard);
      const off = source.subscribe(() => {
        const { code, secondsLeft, failed, error } = source.getState();
        if (failed && !code) end({ ...HIDDEN, failed: true, error });
        else set({ shown: true, code: code?.code, secondsLeft, failed, error });
      });
      set({ ...HIDDEN, shown: true });
      const stop = source.start();
      const timer = setTimeout(() => end(HIDDEN), ms);
      release = () => {
        clearTimeout(timer);
        off();
        stop();
      };
    },
    hide: () => end(HIDDEN),
  };
}

/** `createTotpReveal` for a React view. It hides when the page is hidden, on a new `key` and on unmount. */
export function useTotpReveal(key: string, read: () => Promise<TotpCode>, guard: ViewGuard) {
  const [held, setHeld] = useState(() => ({ key, code: createTotpReveal(read, guard) }));
  if (held.key !== key) setHeld({ key, code: createTotpReveal(read, guard) });
  const { code } = held;
  useEffect(() => {
    const onVisibility = () => { if (document.hidden) code.hide(); };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      code.hide();
    };
  }, [code]);
  const state = useSyncExternalStore(code.subscribe, code.getState);
  return { ...state, show: code.show, hide: code.hide };
}

/** A made HOTP code shows only while the item has not moved past the revision that saved its counter. */
export const visibleHotp = (made: HotpCode | undefined, itemRevision: number): HotpCode | undefined =>
  made && itemRevision <= made.revision ? made : undefined;
