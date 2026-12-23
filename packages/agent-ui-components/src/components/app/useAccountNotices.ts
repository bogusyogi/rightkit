import { useEffect, useState } from "react";
import { fetchSessionAuthMethod, type Account, type SessionAuthMethod } from "@rightkit/agent-ui-core/lib/accounts/accounts";
import { writeStored } from "@rightkit/agent-ui-core/lib/failures";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";

/** How one session authenticated; null until known or when the daemon cannot say. */
export function useSessionAuthMethod(config: DaemonConfig | null, sessionId: string) {
  const [auth, setAuth] = useState<SessionAuthMethod | null>(null);
  useEffect(() => {
    setAuth(null);
    if (!config) return;
    let cancelled = false;
    void fetchSessionAuthMethod(config, sessionId)
      .then((value) => {
        if (!cancelled) setAuth(value);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [config, sessionId]);
  return auth;
}

export function readNoticeDismissed(storageKey: string): boolean {
  try {
    return localStorage.getItem(storageKey) === "1";
  } catch {
    return false;
  }
}

/** A once-dismissible notice shown while any account uses a subscription. */
export function useSubscriptionNotice(accounts: Account[], storageKey: string) {
  const [dismissed, setDismissed] = useState(() => readNoticeDismissed(storageKey));
  const hasSubscription = accounts.some((a) => a.kind === "subscription");
  const dismiss = () => {
    writeStored(storageKey, "1");
    setDismissed(true);
  };
  return { visible: !dismissed && hasSubscription, dismiss };
}
