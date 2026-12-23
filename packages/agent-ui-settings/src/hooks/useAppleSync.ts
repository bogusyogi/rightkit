import { useCallback, useEffect, useState } from "react";
import {
  getProBridgeStatus,
  reasonOf,
  setProBridgeSyncEnabled,
  type ProBridgeStatus,
} from "@rightkit/agent-ui-core/state/proBridge";

export type AppleSyncTone = "ok" | "warn" | "muted";

export interface AppleSyncLabels {
  off: string;
  on: string;
  partly: string;
  waitingKeychain: string;
  changeFailed: string;
}

const DEFAULT_LABELS: AppleSyncLabels = {
  off: "Off",
  on: "On",
  partly: "Partly on",
  waitingKeychain: "Waiting on iCloud Keychain",
  changeFailed: "Could not change Apple device sync",
};

/** One line for users: the worst of the keychain and Pro-resolution channels. */
export function summarizeAppleSync(
  status: ProBridgeStatus,
  labels: AppleSyncLabels = DEFAULT_LABELS,
): { text: string; tone: AppleSyncTone } {
  const enabled = status.keychainSyncEnabled || status.proResolutionEnabled;
  if (!enabled) return { text: labels.off, tone: "muted" };
  if (status.keychainSyncEnabled && !status.keychainReady) {
    return { text: status.keychainDetail || labels.waitingKeychain, tone: "warn" };
  }
  if (status.proResolutionStatus === "blocked_no_keychain") {
    return { text: labels.waitingKeychain, tone: "warn" };
  }
  if (status.keychainSyncEnabled && status.proResolutionEnabled) return { text: labels.on, tone: "ok" };
  return { text: labels.partly, tone: "warn" };
}

export function appleSyncFullyOn(status: ProBridgeStatus): boolean {
  return status.keychainSyncEnabled && status.proResolutionEnabled;
}

export function useAppleSync(labels: AppleSyncLabels = DEFAULT_LABELS) {
  const [status, setStatus] = useState<ProBridgeStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setStatus(await getProBridgeStatus());
    } catch {
      setStatus(null);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const toggle = async (next: boolean) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await setProBridgeSyncEnabled(next);
    } catch (err) {
      setError(reasonOf(err, labels.changeFailed));
    } finally {
      await refresh();
      setBusy(false);
    }
  };

  return { status, busy, error, toggle };
}
