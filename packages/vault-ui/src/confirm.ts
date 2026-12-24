/**
 * Ask before acting: what the person is being asked about is held until they confirm or cancel. `confirm` closes the
 * question and then acts, once; with nothing asked it does nothing. The app words and draws the question.
 */
import { useRef } from "react";
import { createStore, useController } from "./requestQueue.js";

export interface ConfirmState<T> {
  /** What is being asked about. Undefined while nothing is. */
  pending: T | undefined;
}

export function createConfirm<T>(act: (value: T) => void) {
  const store = createStore<ConfirmState<T>>({ pending: undefined });
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: () => {},
    ask: (value: T) => store.set({ pending: value }),
    cancel: () => store.set({ pending: undefined }),
    confirm: () => {
      const { pending } = store.get();
      if (pending === undefined) return;
      store.set({ pending: undefined });
      act(pending);
    },
  };
}

export type ConfirmController<T> = ReturnType<typeof createConfirm<T>>;

/** One question for one view. `act` is always the latest. A question with nothing to carry is asked with `true`. */
export function useConfirm<T = true>(act: (value: T) => void) {
  const latest = useRef(act);
  latest.current = act;
  return useController<ConfirmState<T>, ConfirmController<T>>(() => createConfirm<T>((value) => latest.current(value)));
}
