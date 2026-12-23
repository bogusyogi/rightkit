/**
 * The locked-session rule for a view: a `locked` refusal ends the window's session, every other refusal is shown as words.
 * The app says what ending the session does and where the words go.
 */
import { useEffect, useRef, useState } from "react";
import { errorText, isLocked } from "./engine.js";
import type { ViewGuard } from "./records.js";

/** The guard over `onLocked`. A locked refusal never reaches `fail`; either way the call resolves to `undefined`. */
export function createViewGuard(onLocked: () => void): ViewGuard {
  return async <T>(work: () => Promise<T>, fail?: (message: string) => void): Promise<T | undefined> => {
    try {
      return await work();
    } catch (e) {
      if (isLocked(e)) onLocked();
      else fail?.(errorText(e));
      return undefined;
    }
  };
}

/** `createViewGuard` with one identity for the life of the view, so effects that depend on it run once. */
export function useViewGuard(onLocked: () => void): ViewGuard {
  // The latest `onLocked` is read from a ref, so a parent re-render never changes the guard.
  const lockedRef = useRef(onLocked);
  useEffect(() => {
    lockedRef.current = onLocked;
  }, [onLocked]);
  const [guard] = useState(() => createViewGuard(() => lockedRef.current()));
  return guard;
}
