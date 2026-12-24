import { useCallback, useEffect, useRef, useState } from "react";
import { getProviderDisplay } from "@rightkit/agent-ui-core/lib/cliProviders";
import type {
  DaemonConfig,
  DriverBindingStatus,
  DriverDiscovery,
  DriverLease,
  DriverSessionStatus,
  ExternalDriverKind,
  SessionRow,
} from "@rightkit/agent-ui-core/lib/types";
import {
  discoverDriver,
  getDriverStatus,
  interruptDriver,
  issueDriverLease,
  resumeDriver,
  startDriver,
  stopDriver,
} from "@rightkit/agent-ui-core/lib/daemon";

/** The driver kinds CodeRight can start as an external program. */
export const EXTERNAL_DRIVER_KINDS: readonly ExternalDriverKind[] = ["claude"];

/** The command that signs a driver's own program in again: the provider's own login command. */
export function driverRepairCommand(kind: ExternalDriverKind): string {
  return getProviderDisplay(kind).loginCommand;
}

/** The external driver a session runs on, or null for a native or unknown one. */
export function externalDriverKind(kind: string | null | undefined): ExternalDriverKind | null {
  return EXTERNAL_DRIVER_KINDS.find((known) => known === kind) ?? null;
}

export function useDriverDiscovery(config: DaemonConfig | null, kind: ExternalDriverKind, discoveryFailed: string) {
  const [discovery, setDiscovery] = useState<DriverDiscovery | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);

  const refresh = useCallback(async () => {
    if (!config) return;
    setPending(true);
    setError(null);
    try {
      const next = await discoverDriver(config, kind);
      setDiscovery(next);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : discoveryFailed);
    } finally {
      setPending(false);
    }
  }, [config, kind, discoveryFailed]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const diagnostic = error ?? discovery?.diagnostic ?? null;

  return { discovery, error, diagnostic, pending, refresh };
}

export function useSessionDriver(
  config: DaemonConfig | null,
  session: SessionRow | null,
  externalKind: ExternalDriverKind | null,
  messages: { statusFailed: string; versionRequired: string; actionFailed: (action: string) => string },
) {
  const [discovery, setDiscovery] = useState<DriverDiscovery | null>(null);
  const [status, setStatus] = useState<DriverSessionStatus | null>(null);
  const [pending, setPending] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const statusFailed = messages.statusFailed;
  const leaseRef = useRef<DriverLease | null>(null);

  const refresh = useCallback(async () => {
    if (!config || !session || !externalKind) return;
    setError(null);
    try {
      const [nextDiscovery, nextStatus] = await Promise.all([
        discoverDriver(config, externalKind),
        getDriverStatus(config, session.id),
      ]);
      setDiscovery(nextDiscovery);
      setStatus(nextStatus);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : statusFailed);
    }
  }, [config, externalKind, session, statusFailed]);

  useEffect(() => {
    leaseRef.current = null;
    setDiscovery(null);
    setStatus(null);
    void refresh();
  }, [refresh]);

  const binding = status?.drivers.find((item) => item.driverKind === externalKind) ?? null;
  const diagnostic = error ?? binding?.diagnostic ?? discovery?.diagnostic ?? null;

  async function withAction(name: string, action: () => Promise<void>) {
    setPending(name);
    setError(null);
    try {
      await action();
      await refresh();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : messages.actionFailed(name));
    } finally {
      setPending(null);
    }
  }

  async function leaseFor(bindingForLease?: DriverBindingStatus | null) {
    if (!config || !session || !discovery?.version.binaryVersion || !discovery.version.schemaHash) {
      throw new Error(messages.versionRequired);
    }
    const lease = await issueDriverLease(config, session.id, {
      driverKind: externalKind as ExternalDriverKind,
      binaryVersion: bindingForLease?.version.binaryVersion ?? discovery.version.binaryVersion,
      schemaHash: bindingForLease?.version.schemaHash ?? discovery.version.schemaHash,
    });
    leaseRef.current = lease;
    return lease;
  }

  const start = () =>
    withAction("start", async () => {
          if (!config || !session) return;
          const lease = await leaseFor();
          await startDriver(
            config,
            session.id,
            lease.capabilityToken,
            lease.bindingId,
            discovery?.version.executable,
          );
    });

  const resume = () =>
    withAction("resume", async () => {
          if (!config || !session || !binding?.vendorSessionId) return;
          const lease = leaseRef.current ?? (await leaseFor(binding));
          await resumeDriver(
            config,
            session.id,
            lease.capabilityToken,
            binding.bindingId,
            binding.vendorSessionId,
          );
    });

  const interrupt = () =>
    withAction("interrupt", async () => {
          if (
            !config ||
            !session ||
            !binding?.vendorSessionId ||
            !binding.vendorTurnId ||
            !leaseRef.current
          )
            return;
          await interruptDriver(
            config,
            session.id,
            leaseRef.current.capabilityToken,
            binding.bindingId,
            binding.vendorSessionId,
            binding.vendorTurnId,
          );
    });

  const stop = () =>
    withAction("stop", async () => {
          if (!config || !session || !binding || !leaseRef.current) return;
          await stopDriver(
            config,
            session.id,
            leaseRef.current.capabilityToken,
            binding.bindingId,
          );
          leaseRef.current = null;
    });

  const refreshStatus = () => withAction("refresh", refresh);

  return {
    binding,
    diagnostic,
    pending,
    refreshStatus,
    start,
    resume,
    interrupt,
    stop,
    canStart: pending === null && Boolean(discovery?.installed) && !discovery?.authRequired,
    canResume: pending === null && Boolean(binding?.vendorSessionId) && Boolean(leaseRef.current),
    canInterrupt:
      pending === null &&
      Boolean(binding?.vendorSessionId) &&
      Boolean(binding?.vendorTurnId) &&
      Boolean(leaseRef.current),
    canStop: pending === null && Boolean(binding) && Boolean(leaseRef.current),
  };
}
