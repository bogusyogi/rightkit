import { useCallback, useEffect, useState } from "react";
import { readSetupPending, reopenSetup } from "../lib/firstRun.js";

/** Whether first-run setup is unfinished (re-read on window focus), and reopening it. */
export function useSetupPending() {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(() => {
    void readSetupPending().then(setPending);
  }, []);

  useEffect(() => {
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refresh]);

  const reopen = useCallback(() => {
    setError(null);
    reopenSetup().catch((reason: unknown) => setError(String(reason)));
  }, []);

  return { pending, error, reopen };
}
