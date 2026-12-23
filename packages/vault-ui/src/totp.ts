/**
 * One-time codes on screen. The seed stays in the engine; this holds one time-limited code, counts it down, asks for the
 * next one when it ends, and never shows an expired code as current. Also the rule for how long a made HOTP code shows.
 */
import { useEffect, useMemo, useSyncExternalStore } from "react";
import type { HotpCode, ViewGuard } from "./records.js";
import type { TotpCode } from "./vault.js";

export interface TotpState {
  code: TotpCode | undefined;
  /** `none`: the first read failed, so there is nothing to show at all. */
  loaded: "pending" | "ok" | "none";
  secondsLeft: number;
  /** The last read was refused for a reason other than a lock. */
  failed: boolean;
}

const INITIAL: TotpState = { code: undefined, loaded: "pending", secondsLeft: 0, failed: false };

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
    set({ failed: false });
    const next = await guard(read, () => { if (mine === run) set({ failed: true }); });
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

/** A made HOTP code shows only while the item has not moved past the revision that saved its counter. */
export const visibleHotp = (made: HotpCode | undefined, itemRevision: number): HotpCode | undefined =>
  made && itemRevision <= made.revision ? made : undefined;
