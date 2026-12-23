import { useEffect, useState } from "react";

export interface LatestValue<T> {
  value: T | undefined;
  error: string;
}

/**
 * The value `load` answers for `key`, read again when `key` changes. The old value is dropped at once, and a reply for an
 * earlier key is dropped. `load` and `describe` are read when `key` changes.
 */
export function useLatestValue<T>(key: string, load: () => Promise<T>, describe: (error: unknown) => string): LatestValue<T> {
  const [state, setState] = useState<LatestValue<T> & { key: string }>({ key, value: undefined, error: "" });
  useEffect(() => {
    let live = true;
    setState({ key, value: undefined, error: "" });
    load().then(
      (value) => { if (live) setState({ key, value, error: "" }); },
      (e: unknown) => { if (live) setState({ key, value: undefined, error: describe(e) }); },
    );
    return () => { live = false; };
  }, [key]);
  // The render between a new key and its effect must not show the old key's value.
  return state.key === key ? { value: state.value, error: state.error } : { value: undefined, error: "" };
}

/** Latest reply wins: each run takes a ticket, and a reply that is no longer the newest ticket is dropped. */
export function createLatest() {
  let ticket = 0;
  return {
    /**
     * Runs `work`, at once or after `delayMs`, and hands its answer to `accept` only if no later run started. `work` can
     * ask `current` before acting on a failure. Returns a cancel for a run still waiting on its delay.
     */
    run<T>(work: (current: () => boolean) => Promise<T | undefined>, accept: (value: T) => void, delayMs?: number): () => void {
      const mine = ++ticket;
      const current = () => mine === ticket;
      const go = async () => {
        const found = await work(current);
        if (current() && found !== undefined) accept(found);
      };
      if (delayMs === undefined) {
        void go();
        return () => undefined;
      }
      const timer = setTimeout(() => void go(), delayMs);
      return () => clearTimeout(timer);
    },
  };
}
