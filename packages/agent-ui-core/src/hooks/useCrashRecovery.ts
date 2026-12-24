import { useCallback, useState, type ErrorInfo } from "react";
import { extractComponentName } from "../lib/crashSubsystem.js";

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
    reload: (reset: () => void) => {
      setRemountKey((key) => key + 1);
      reset();
    },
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
    resume: (reset: () => void) => {
      setSubsystem(null);
      reset();
    },
  };
}
