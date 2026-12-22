import { useEffect, useMemo, useState } from "react";

import { listCliProviders, type DaemonCliProvider } from "@rightkit/agent-ui-core/lib/daemon/cli-providers";
import { buildConductorOptions, type ConductorOption } from "@rightkit/agent-ui-core/lib/conductorOptions";
import type { CliProviderId } from "@rightkit/agent-ui-core/lib/types/cliProviders";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";

export function useConductorDiscovery(
  config: DaemonConfig | null,
  selectedModelIds?: Partial<Record<CliProviderId, string>>,
): {
  options: ConductorOption[];
  loading: boolean;
} {
  const [providers, setProviders] = useState<DaemonCliProvider[]>([]);
  const [loading, setLoading] = useState(Boolean(config));

  useEffect(() => {
    let cancelled = false;
    if (!config) {
      setProviders([]);
      setLoading(false);
      return;
    }
    setLoading(true);
    void listCliProviders(config)
      .then((snapshot) => {
        if (!cancelled) setProviders(snapshot.providers);
      })
      .catch(() => {
        if (!cancelled) setProviders([]);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [config]);

  const options = useMemo(
    () => buildConductorOptions({ providers, loading, selectedModelIds }),
    [providers, loading, selectedModelIds],
  );

  return { options, loading };
}
