import { useEffect, useState } from "react";
import {
  buildProviderCardSnapshots,
  readyOnlyChildPolicy,
  type CliProviderCardSnapshot,
} from "@rightkit/agent-ui-core/lib/cliProviders";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";
import type { CliDelegationPolicy } from "@rightkit/agent-ui-core/lib/types/cliProviders";
import {
  getCliDelegationPolicy,
  listCliProviders,
  mutateCliProvider,
  setCliDelegationPolicy,
  type CliProviderMutation,
  type DaemonCliProvider,
} from "@rightkit/agent-ui-core/lib/daemon/cli-providers";

export interface UseProvidersTabOptions {
  config?: DaemonConfig | null;
  sessionId?: string | null;
  /** Models the host has configured, counted per provider. */
  settings: { models: readonly { provider: string }[] } | null;
  onLoginCliProvider?: (provider: string) => void | Promise<void>;
}

/** The sign-in button verifies an unqualified harness and signs in otherwise. */
export function providerCardAction(snapshot: CliProviderCardSnapshot): CliProviderMutation {
  return snapshot.auth.state === "unqualified" ? "verify-harness" : "login";
}

export type ProviderHarnessState =
  | { kind: "awaiting" }
  | { kind: "verified"; ageLabel: string | null }
  | { kind: "failed"; failedProbes: number };

/** What a provider card says about one provider and whether its button can be used. */
export function providerCardFacts(
  snapshot: CliProviderCardSnapshot,
  options: { pending: boolean; defaultIsolationMode: string },
) {
  const row = snapshot.attestation;
  const harness: ProviderHarnessState = !row
    ? { kind: "awaiting" }
    : row.qualified
      ? { kind: "verified", ageLabel: row.ageLabel ?? null }
      : { kind: "failed", failedProbes: row.attestation.failedProbes.length };
  return {
    signIn: snapshot.auth.launchReady
      ? ("launchReady" as const)
      : snapshot.auth.detectedSignedIn
        ? ("signedInElsewhere" as const)
        : ("none" as const),
    harness,
    binaryVersion: row?.attestation.binaryVersion ?? null,
    isolationMode: row?.attestation.isolationMode ?? options.defaultIsolationMode,
    disabled: options.pending || !snapshot.binaryInstalled,
    action: providerCardAction(snapshot),
  };
}

/** CLI providers, the session's child provider policy and the counts a providers pane shows. */
export function useProvidersTab({
  config,
  sessionId,
  settings,
  onLoginCliProvider,
}: UseProvidersTabOptions) {
  const [providers, setProviders] = useState<DaemonCliProvider[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [pendingProvider, setPendingProvider] = useState<string | null>(null);
  const [delegationPolicy, setDelegationPolicy] = useState<CliDelegationPolicy | null>(null);

  useEffect(() => {
    let cancelled = false;
    const load = async () => {
      if (!config) return;
      try {
        const snapshot = await listCliProviders(config);
        if (!cancelled) {
          setProviders(snapshot.providers);
          setError(null);
        }
        if (!sessionId) {
          if (!cancelled) setDelegationPolicy(null);
          return;
        }
        try {
          const policy = await getCliDelegationPolicy(config, sessionId);
          if (!cancelled) setDelegationPolicy(policy);
        } catch (reason) {
          if (!cancelled) {
            setDelegationPolicy(null);
            setError(reason instanceof Error ? reason.message : "Delegation policy unavailable");
          }
        }
      } catch (reason) {
        if (!cancelled) setError(reason instanceof Error ? reason.message : "unavailable");
      }
    };
    void load();
    return () => {
      cancelled = true;
    };
  }, [config, sessionId]);

  const updateDelegationPolicy = async (next: CliDelegationPolicy) => {
    if (!config || !sessionId) return;
    const policy = readyOnlyChildPolicy(next, providers);
    const previous = delegationPolicy;
    setDelegationPolicy(policy);
    try {
      setDelegationPolicy(await setCliDelegationPolicy(config, sessionId, policy));
      setError(null);
    } catch (reason) {
      setDelegationPolicy(previous);
      setError(reason instanceof Error ? reason.message : "Delegation policy update failed");
    }
  };

  const runProviderAction = async (provider: string, action: CliProviderMutation) => {
    if (!config) return;
    setPendingProvider(provider);
    setError(null);
    try {
      const snapshot = await mutateCliProvider(config, provider, action);
      setProviders(snapshot.providers);
      if (action === "login") await onLoginCliProvider?.(provider);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : "Provider action failed");
    } finally {
      setPendingProvider(null);
    }
  };

  const snapshots = buildProviderCardSnapshots({ providers });
  const configuredCount = snapshots.filter((s) => s.auth.launchReady).length;
  const detectedCount = snapshots.filter((s) => s.auth.detectedSignedIn).length;

  const providerCounts = new Map<string, number>();
  if (settings) {
    for (const model of settings.models) {
      providerCounts.set(model.provider, (providerCounts.get(model.provider) ?? 0) + 1);
    }
  }

  return {
    snapshots,
    error,
    setError,
    pendingProvider,
    delegationPolicy,
    updateDelegationPolicy,
    runProviderAction,
    providerCounts,
    configuredCount,
    detectedCount,
    unconfiguredCount: snapshots.length - configuredCount,
  };
}
