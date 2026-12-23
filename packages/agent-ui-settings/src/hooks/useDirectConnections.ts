import { useCallback, useEffect, useState } from "react";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";
import type { CatalogGroup, DirectConnection, LoadSnapshot } from "@rightkit/agent-ui-core/lib/types/inference";
import {
  createDirectConnection,
  deleteDirectConnection,
  getInferenceLoad,
  listInferenceCatalog,
  listInferenceConnections,
  probeInferenceConnection,
} from "@rightkit/agent-ui-core/lib/daemon/inference";

/** Direct inference connections and load, with add, probe and delete. */
export function useDirectConnections({
  config,
  onError,
  withCatalog = false,
}: {
  config: DaemonConfig | null;
  onError: (message: string) => void;
  withCatalog?: boolean;
}) {
  const [connections, setConnections] = useState<DirectConnection[]>([]);
  const [catalogGroups, setCatalogGroups] = useState<CatalogGroup[]>([]);
  const [load, setLoad] = useState<LoadSnapshot | null>(null);
  const fail = (fallback: string) => (error: unknown) =>
    onError(error instanceof Error ? error.message : fallback);

  const refreshInference = useCallback(async () => {
    if (!config) return;
    const [nextConnections, nextCatalog, nextLoad] = await Promise.all([
      listInferenceConnections(config),
      withCatalog ? listInferenceCatalog(config) : null,
      getInferenceLoad(config),
    ]);
    setConnections(nextConnections);
    if (nextCatalog) setCatalogGroups(nextCatalog);
    setLoad(nextLoad);
  }, [config, withCatalog]);
  useEffect(() => {
    void refreshInference().catch(fail("Inference authority unavailable"));
  }, [refreshInference]);

  const addConnection = async () => {
    if (!config) return;
    try {
      await createDirectConnection(config, {
        name: "New Direct connection",
        protocol: "openai_compatible",
        normalizedBaseUrl: "http://127.0.0.1:11434",
        authKind: "none",
        authHeaderName: null,
        publicHeaders: {},
        manualModelIds: [],
        trustPrivateNetwork: false,
      });
      await refreshInference();
    } catch (error) {
      fail("Could not add Direct connection")(error);
    }
  };
  const probeConnection = (id: string) => {
    if (!config) return;
    void probeInferenceConnection(config, "direct", id).then(refreshInference).catch(fail("Probe failed"));
  };
  const deleteConnection = (id: string) => {
    if (!config) return;
    void deleteDirectConnection(config, id).then(refreshInference).catch(fail("Delete failed"));
  };

  return { connections, catalogGroups, load, refreshInference, addConnection, probeConnection, deleteConnection };
}
