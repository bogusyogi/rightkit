/** Hands the window session's `locked` to every view below it, so each gets the guard without passing it down. */
import { createContext, createElement, useContext, type ReactNode } from "react";
import { useViewGuard } from "./guard.js";
import type { ViewGuard } from "./records.js";

const Locked = createContext<() => void>(() => undefined);

/** `onLocked` runs when the engine refuses a view's call as `locked`: drop what the window holds and ask to unlock. */
export function VaultSessionProvider({ onLocked, children }: { onLocked: () => void; children?: ReactNode }) {
  return createElement(Locked.Provider, { value: onLocked }, children);
}

/** The guard of this window: a `locked` refusal goes to the session, any other to the caller. */
export function useVaultGuard(): ViewGuard {
  return useViewGuard(useContext(Locked));
}
