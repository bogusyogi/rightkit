/**
 * Reveal and copy of one value. A secret is read on the person's action only, shown for a limited time, and copied without
 * being rendered. The outcome comes out as `copied` or the refusal's words; the app words the success.
 */
import { useState, useSyncExternalStore } from "react";
import type { SecretClipboard } from "./clipboard.js";
import type { ViewGuard } from "./records.js";
import { useTimedSecret } from "./reveal.js";
import { createStore } from "./requestQueue.js";

export function createCopyAction(guard: ViewGuard) {
  const store = createStore({ copied: false, problem: "" });
  const fail = (problem: string) => store.set({ problem });
  const clear = () => store.set({ copied: false, problem: "" });
  return {
    getState: store.get,
    subscribe: store.subscribe,
    clear,
    fail,
    /** Runs one copy under the guard: `copied` when it stayed, the words of the refusal when not. */
    run: async (work: () => Promise<void>): Promise<void> => {
      clear();
      await guard(async () => {
        await work();
        store.set({ copied: true });
      }, fail);
    },
  };
}

/** `createCopyAction` for a React view. */
export function useCopyAction(guard: ViewGuard) {
  const [action] = useState(() => createCopyAction(guard));
  const state = useSyncExternalStore(action.subscribe, action.getState);
  return { ...state, run: action.run, clear: action.clear, fail: action.fail };
}

/** One secret field: `load` asks the engine for it, each time it is revealed or copied. */
export function useSecretField(load: () => Promise<string>, clipboard: Pick<SecretClipboard, "copySecret">, guard: ViewGuard) {
  const { value, secondsLeft, show, hide } = useTimedSecret();
  const { copied, problem, run, clear, fail } = useCopyAction(guard);
  const revealed = value !== undefined;
  const toggle = () => {
    clear();
    if (revealed) { hide(); return; }
    void guard(() => show(load), fail);
  };
  const copy = () => void run(() => clipboard.copySecret(load));
  return { value, secondsLeft, revealed, toggle, copy, copied, problem };
}
