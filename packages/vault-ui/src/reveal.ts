import { useCallback, useEffect, useRef, useState } from "react";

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
