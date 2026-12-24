import { useCallback, useState, type ErrorInfo } from "react";
import { extractComponentName } from "../lib/crashSubsystem.js";

/** Reloading a pane gives its children a new key first, then clears the boundary, so they mount fresh. */
export function reloadPane(setRemountKey: (next: (key: number) => number) => void, reset: () => void): void {
  setRemountKey((key) => key + 1);
  reset();
}

/** Carrying on forgets what crashed before the boundary clears, so a second crash is named afresh. */
export function resumeAfterCrash(forget: () => void, reset: () => void): void {
  forget();
  reset();
}

/** A pane that can be reloaded after a crash: reloading remounts its children under a new key. */
export function usePaneRecovery(logMessage: string) {
  const [remountKey, setRemountKey] = useState(0);
  const onError = useCallback(
    (error: Error, info: ErrorInfo) => {
      console.error(logMessage, error, info.componentStack);
    },
    [logMessage],
  );
  return {
    remountKey,
    onError,
    reload: (reset: () => void) => reloadPane(setRemountKey, reset),
  };
}

/** What crashed at the top of an app, and the two ways back: reload the window or try to carry on. */
export function useRootRecovery(logMessage: string) {
  const [subsystem, setSubsystem] = useState<string | null>(null);
  return {
    subsystem,
    onError: (error: Error, info: ErrorInfo) => {
      console.error(logMessage, error, info.componentStack);
      setSubsystem(extractComponentName(info.componentStack));
    },
    reload: () => window.location.reload(),
    resume: (reset: () => void) => resumeAfterCrash(() => setSubsystem(null), reset),
  };
}
