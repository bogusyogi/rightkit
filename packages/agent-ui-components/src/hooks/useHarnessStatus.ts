import { useCallback, useEffect, useState } from "react";

export interface UseHarnessStatusOptions<Config, Provider extends HarnessProvider, Attestation extends { id: string }, ProviderId extends string> {
  /** The provider asked for. Without one the first of `providerIds` is shown. */
  providerId?: ProviderId | null;
  providerIds: readonly ProviderId[];
  config: Config | null;
  onRefresh?: () => void;
  listProviders: (config: Config) => Promise<{ providers: Provider[] }>;
  getAttestation: (config: Config, providerId: ProviderId) => Promise<Attestation | null>;
  verifyHarness: (config: Config, providerId: ProviderId) => Promise<{ providers: Provider[] }>;
  loadFailedMessage: string;
  verifyFailedMessage: string;
}

export interface HarnessProvider {
  providerId: string;
  installed?: boolean;
  harness: { attestationId?: string | null };
}

export function harnessTarget<ProviderId extends string>(
  providerId: ProviderId | null | undefined,
  providerIds: readonly ProviderId[],
): ProviderId {
  return providerId ?? providerIds[0];
}

/** Loads one provider's harness attestation and re-verifies it on request. */
export function useHarnessStatus<
  Config,
  Provider extends HarnessProvider,
  Attestation extends { id: string },
  ProviderId extends string,
>({
  providerId,
  providerIds,
  config,
  onRefresh,
  listProviders,
  getAttestation,
  verifyHarness,
  loadFailedMessage,
  verifyFailedMessage,
}: UseHarnessStatusOptions<Config, Provider, Attestation, ProviderId>) {
  const target = harnessTarget(providerId, providerIds);
  const [rows, setRows] = useState<(Attestation & { attestationId: string })[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [provider, setProvider] = useState<Provider | null>(null);

  const apply = useCallback(
    async (current: Provider | null, from: Config) => {
      setProvider(current);
      const attestation = current?.harness.attestationId ? await getAttestation(from, target) : null;
      setRows(attestation ? [{ attestationId: attestation.id, ...attestation }] : []);
      setError(null);
    },
    [getAttestation, target],
  );

  const refresh = useCallback(async () => {
    if (!config) return;
    setLoading(true);
    try {
      const snapshot = await listProviders(config);
      await apply(snapshot.providers.find((item) => item.providerId === target) ?? null, config);
    } catch (err) {
      setRows([]);
      setError(err instanceof Error ? err.message : loadFailedMessage);
    } finally {
      setLoading(false);
    }
    onRefresh?.();
  }, [apply, config, listProviders, loadFailedMessage, onRefresh, target]);

  const verify = async () => {
    if (!config) return;
    setLoading(true);
    try {
      const snapshot = await verifyHarness(config, target);
      await apply(snapshot.providers.find((item) => item.providerId === target) ?? null, config);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : verifyFailedMessage);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void refresh();
  }, [refresh]);

  /** Only an installed harness can be verified, and not while another load is running. */
  const canVerify = !loading && Boolean(provider?.installed);

  return { target, rows, error, loading, provider, refresh, verify, canVerify };
}

const ATTESTATION_STALE_AFTER_SECONDS = 24 * 60 * 60;

/** Age of an attestation and whether it is older than the allowed window, a day unless the host sets another. */
export function attestationAge(verifiedAt: string | null, staleAfterSeconds = ATTESTATION_STALE_AFTER_SECONDS) {
  const ageMs = verifiedAt !== null ? Date.now() - Date.parse(verifiedAt) : null;
  return { ageMs, isStale: ageMs !== null && ageMs > staleAfterSeconds * 1000 };
}
