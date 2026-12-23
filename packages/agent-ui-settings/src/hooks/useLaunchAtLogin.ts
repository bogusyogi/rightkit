import { useEffect, useState } from "react";
import {
  getAutostart,
  openLoginItemsSettings,
  setAutostart,
  type AutostartStatus,
} from "@rightkit/agent-ui-core/lib/shellAutostart";

export function useLaunchAtLogin() {
  const [status, setStatus] = useState<AutostartStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    getAutostart().then(
      (result) => {
        if (!cancelled) setStatus(result);
      },
      () => {
        if (!cancelled) setStatus({ supported: false, enabled: false, entry: null });
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  const change = async (next: boolean) => {
    setBusy(true);
    try {
      const result = await setAutostart(next);
      setStatus(result);
      setError(null);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusy(false);
    }
  };

  const openSettings = async () => {
    try {
      await openLoginItemsSettings();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  };

  return { status, busy, error, change, openSettings };
}
