import { useCallback, useEffect, useRef, useState } from "react";

import { getDriverStatus } from "@rightkit/agent-ui-core/lib/daemon";
import {
  describeDriverRecovery,
  describeDriverStatusError,
  didResumeFromSnapshot,
  isReconnectingBinding,
  type DriverPollSnapshot,
} from "@rightkit/agent-ui-core/lib/daemon/drivers";
import type {
  DaemonConfig,
  DriverBindingStatus,
  ExternalDriverKind,
} from "@rightkit/agent-ui-core/lib/types";
import { setVisibleInterval } from "@rightkit/agent-ui-core/lib/visibleInterval";

const POLL_MS = 2_000;

function activeBinding(drivers: DriverBindingStatus[], driverKind: ExternalDriverKind) {
  return drivers.find((driver) => driver.driverKind === driverKind) ?? null;
}

/** Poll one driver's status for a session and derive what the status strip should show. */
export function useDriverLifecycle({
  config,
  sessionId,
  driverKind,
  notConnectedMessage = "Daemon not connected.",
}: {
  config: DaemonConfig | null;
  sessionId: string;
  driverKind: ExternalDriverKind;
  notConnectedMessage?: string;
}) {
  const [binding, setBinding] = useState<DriverBindingStatus | null>(null);
  const [aggregateLifecycle, setAggregateLifecycle] = useState<
    "ready" | "authentication_required" | "not_resumed" | null
  >(null);
  const [error, setError] = useState<string | null>(null);
  const [errorStatus, setErrorStatus] = useState<number | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [justResumed, setJustResumed] = useState(false);
  const previousSnapshotRef = useRef<DriverPollSnapshot | null>(null);

  const refresh = useCallback(async () => {
    if (!config) {
      setError(notConnectedMessage);
      setErrorStatus(null);
      return;
    }
    setRefreshing(true);
    try {
      const next = await getDriverStatus(config, sessionId);
      const nextBinding = activeBinding(next.drivers, driverKind);
      const snapshot: DriverPollSnapshot | null = nextBinding
        ? { lifecycle: nextBinding.lifecycle, vendorSessionId: nextBinding.vendorSessionId }
        : null;
      setJustResumed(didResumeFromSnapshot(previousSnapshotRef.current, snapshot));
      previousSnapshotRef.current = snapshot;
      setBinding(nextBinding);
      setAggregateLifecycle(
        next.lifecycle === "authentication_required" || next.lifecycle === "not_resumed"
          ? next.lifecycle
          : "ready",
      );
      setError(null);
      setErrorStatus(null);
    } catch (cause) {
      const described = describeDriverStatusError(cause);
      setError(described.message);
      setErrorStatus(described.status);
    } finally {
      setRefreshing(false);
    }
  }, [config, driverKind, notConnectedMessage, sessionId]);

  useEffect(() => {
    setBinding(null);
    setAggregateLifecycle(null);
    setError(null);
    setErrorStatus(null);
    setJustResumed(false);
    previousSnapshotRef.current = null;
    void refresh();
    return setVisibleInterval(() => void refresh(), POLL_MS);
  }, [refresh]);

  const recoveryReason = describeDriverRecovery(binding, error ? errorStatus : null);
  const reconnecting = !recoveryReason && !error && isReconnectingBinding(binding);
  const resumed = !recoveryReason && !error && !reconnecting && justResumed;

  const lifecycle = error
    ? "status_unavailable"
    : (binding?.lifecycle ??
      (aggregateLifecycle === "authentication_required"
        ? "authentication_required"
        : "not_started"));

  return {
    binding,
    error,
    refreshing,
    refresh,
    recoveryReason,
    reconnecting,
    resumed,
    lifecycle,
  } as const;
}
