import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { setVisibleInterval } from "@rightkit/agent-ui-core/lib/visibleInterval";
import type {
  DaemonConfig,
  DriverBindingStatus,
  DriverLease,
  DriverSessionStatus,
  ExternalDriverKind,
  SessionRow,
} from "@rightkit/agent-ui-core/lib/types";
import {
  type Attachment,
  discoverDriver,
  getDriverStatus,
  isCanonicalAgentRuntimeAlreadyOpen,
  isCanonicalAgentRuntimeMissing,
  issueDriverLease,
  openAgentRuntime,
  permissionModeSettled,
  promptAgentRuntime,
  promptDriver,
  resumeAgentRuntime,
  resumeDriver,
  startDriver,
  watchPermissionModeWrites,
} from "@rightkit/agent-ui-core/lib/daemon";

const DRIVER_STATUS_POLL_MS = 4000;

const PROMPTABLE_LIFECYCLES = new Set<DriverBindingStatus["lifecycle"]>([
  "ready",
  "running",
  "completed",
]);

function canAcceptPrompt(
  binding: DriverBindingStatus | null,
  driverKind: ExternalDriverKind,
): boolean {
  if (!binding) return false;
  if (PROMPTABLE_LIFECYCLES.has(binding.lifecycle)) return true;
  return driverKind === "claude" && binding.lifecycle === "starting";
}

function driverLabel(kind: ExternalDriverKind): string {
  return (
    (
      {
        claude: "Claude",
      } as Record<string, string>
    )[kind] ?? kind
  );
}

const RESUMABLE_ON_OPEN = new Set(["stopped", "completed", "interrupted"]);

const VENDOR_SESSION_TIMEOUT_MS = 30_000;
const VENDOR_SESSION_POLL_MS = 250;

export interface UseDriverConductorOptions {
  config: DaemonConfig | null;
  session: SessionRow | null;
  modelId?: string;
}

export interface UseDriverConductorResult {
  status: DriverSessionStatus | null;
  binding: DriverBindingStatus | null;
  lifecycle: DriverBindingStatus["lifecycle"] | null;
  ready: boolean;
  starting: boolean;
  error: string | null;
  send: (text: string, requestLabel?: string, attachments?: Attachment[]) => Promise<void>;
}

export function useDriverConductor({
  config,
  session,
  modelId,
}: UseDriverConductorOptions): UseDriverConductorResult {
  const sessionId = session?.id ?? null;
  const kind = session?.driverKind;
  const externalKind: ExternalDriverKind | null = kind && kind !== "native" ? kind : null;

  const [status, setStatus] = useState<DriverSessionStatus | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const leaseRef = useRef<DriverLease | null>(null);
  const bindingRef = useRef<DriverBindingStatus | null>(null);

  const binding = useMemo(
    () => status?.drivers.find((row) => row.driverKind === externalKind) ?? null,
    [status, externalKind],
  );
  bindingRef.current = binding;

  const refresh = useCallback(async () => {
    if (!config || !sessionId || !externalKind) return;
    const next = await getDriverStatus(config, sessionId);
    setStatus(next);
    bindingRef.current = next.drivers.find((row) => row.driverKind === externalKind) ?? null;
  }, [config, sessionId, externalKind]);

  useEffect(() => {
    void sessionId;
    void externalKind;
    leaseRef.current = null;
    bindingRef.current = null;
    setStatus(null);
    setError(null);
  }, [sessionId, externalKind]);

  useEffect(() => {
    if (!config || !sessionId || !externalKind) return;
    const poll = () => {
      void refresh();
    };
    poll();
    return setVisibleInterval(poll, DRIVER_STATUS_POLL_MS);
  }, [config, sessionId, externalKind, refresh]);

  const autoResumedRef = useRef<string | null>(null);
  useEffect(() => {
    if (!config || !sessionId || !externalKind || !binding) return;
    if (!binding.vendorSessionId) return;
    if (!RESUMABLE_ON_OPEN.has(binding.lifecycle)) return;
    if (autoResumedRef.current === binding.bindingId) return;
    autoResumedRef.current = binding.bindingId;
    const vendorSessionId = binding.vendorSessionId;
    void (async () => {
      try {
        try {
          await resumeAgentRuntime(config, sessionId, sessionId);
        } catch (error) {
          if (!isCanonicalAgentRuntimeMissing(error)) throw error;
          const discovery = await discoverDriver(config, externalKind);
          if (!discovery.installed || discovery.authRequired) return;
          const lease = await issueDriverLease(config, sessionId, {
            driverKind: externalKind,
            binaryVersion: binding.version.binaryVersion ?? discovery.version.binaryVersion ?? "",
            schemaHash: binding.version.schemaHash ?? discovery.version.schemaHash ?? "",
          });
          leaseRef.current = lease;
          await resumeDriver(
            config,
            sessionId,
            lease.capabilityToken,
            lease.bindingId,
            vendorSessionId,
          );
        }
        await refresh();
      } catch {
        autoResumedRef.current = null;
      }
    })();
  }, [config, sessionId, externalKind, binding, refresh]);

  const waitForVendorSession = useCallback(
    async (bindingId: string): Promise<string> => {
      const deadline = Date.now() + VENDOR_SESSION_TIMEOUT_MS;
      for (;;) {
        const binding = bindingRef.current;
        if (binding?.bindingId === bindingId && binding.vendorSessionId) {
          return binding.vendorSessionId;
        }
        if (Date.now() >= deadline) {
          throw new Error(
            `${driverLabel(externalKind ?? "claude")} started but never reported a session to prompt.`,
          );
        }
        await new Promise((resolve) => setTimeout(resolve, VENDOR_SESSION_POLL_MS));
        await refresh();
      }
    },
    [externalKind, refresh],
  );

  const ensureLeaseAndStarted = useCallback(async (): Promise<DriverLease | null> => {
    if (!config || !sessionId || !externalKind) {
      throw new Error("No external driver session is selected.");
    }
    const current = bindingRef.current;
    if (leaseRef.current && canAcceptPrompt(current, externalKind)) {
      return leaseRef.current;
    }
    setStarting(true);
    try {
      try {
        await openAgentRuntime(config, sessionId, sessionId, {
          providerId: externalKind,
          modelId: modelId ?? session?.model,
          accountProfileId: `${externalKind}/default`,
          role: session?.role ?? "root",
          worktreeId: session?.executionWorkspaceId ?? undefined,
          toolCeiling: session?.allowedTools ?? [],
        });
        await refresh();
        return null;
      } catch (error) {
        if (current && isCanonicalAgentRuntimeAlreadyOpen(error)) return null;
        if (isCanonicalAgentRuntimeAlreadyOpen(error)) {
          throw new Error(
            `${driverLabel(externalKind)} cannot start yet. Add a Claude account in Settings > Providers (a Claude Code folder you signed in to yourself), pick it for this chat, then run the harness check shown above the chat.`,
          );
        }
        if (!isCanonicalAgentRuntimeMissing(error)) throw error;
      }
      const discovery = await discoverDriver(config, externalKind);
      const label = driverLabel(externalKind);
      if (!discovery.installed) {
        throw new Error(`${label} is not installed on this machine.`);
      }
      if (discovery.authRequired) {
        throw new Error(
          `${label} is not signed in. Open a terminal, run \`${externalKind}\` and sign in there (/login), then try again.`,
        );
      }
      const binaryVersion = current?.version.binaryVersion ?? discovery.version.binaryVersion;
      const schemaHash = current?.version.schemaHash ?? discovery.version.schemaHash;
      if (!binaryVersion || !schemaHash) {
        throw new Error(`${label} discovery did not report a version and schema fingerprint.`);
      }
      const lease = await issueDriverLease(config, sessionId, {
        driverKind: externalKind,
        binaryVersion,
        schemaHash,
      });
      leaseRef.current = lease;
      if (!canAcceptPrompt(current, externalKind)) {
        await startDriver(
          config,
          sessionId,
          lease.capabilityToken,
          lease.bindingId,
          discovery.version.executable,
          modelId,
        );
      }
      return lease;
    } finally {
      setStarting(false);
    }
  }, [config, sessionId, externalKind, modelId, refresh, session]);

  const send = useCallback(
    async (text: string, requestLabel?: string, attachments?: Attachment[]) => {
      if (!externalKind) {
        const failure = new Error(
          "This session has no external driver to prompt — it runs on the native engine.",
        );
        setError(failure.message);
        throw failure;
      }
      if (!config || !sessionId) {
        const failure = new Error("No active session to prompt.");
        setError(failure.message);
        throw failure;
      }
      setError(null);
      // Starting can take long enough for the user to pick another mode meanwhile.
      const unchanged = watchPermissionModeWrites(sessionId);
      try {
        const lease = await ensureLeaseAndStarted();
        if (lease === null) {
          await permissionModeSettled(sessionId, unchanged);
          await promptAgentRuntime(
            config,
            sessionId,
            sessionId,
            text,
            requestLabel,
            attachments,
          );
          await refresh();
          return;
        }
        const vendorSessionId = await waitForVendorSession(lease.bindingId);
        await permissionModeSettled(sessionId, unchanged);
        await promptDriver(
          config,
          sessionId,
          lease.capabilityToken,
          lease.bindingId,
          vendorSessionId,
          text,
          requestLabel,
          attachments,
        );
        await refresh();
      } catch (cause) {
        const failure = cause instanceof Error ? cause : new Error("Driver prompt failed.");
        setError(failure.message);
        throw failure;
      }
    },
    [config, sessionId, externalKind, ensureLeaseAndStarted, refresh, waitForVendorSession],
  );

  return {
    status,
    binding,
    lifecycle: binding?.lifecycle ?? null,
    ready: externalKind !== null && canAcceptPrompt(binding, externalKind),
    starting,
    error,
    send,
  };
}
