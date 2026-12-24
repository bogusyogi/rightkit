import { useCallback, useEffect, useMemo, useState, type Dispatch, type SetStateAction } from "react";
import { conductorRuntimeModelsFromCatalog, enabledConductorRuntimeModelLabel } from "@rightkit/agent-ui-core/lib/conductorModels";
import { conductorPillLabel } from "@rightkit/agent-ui-core/lib/conductorOptions";
import { changeClaudeModel, getInferenceLoad, listInferenceCatalog, patchSession } from "@rightkit/agent-ui-core/lib/daemon";
import type { DaemonConfig, DriverKind, ExternalDriverKind, SessionRow } from "@rightkit/agent-ui-core/lib/types";
import type { CatalogGroup, InferenceSelection, LoadSnapshot } from "@rightkit/agent-ui-core/lib/types/inference";
import { messageOf } from "@rightkit/agent-ui-core/lib/utils";
import { hostAppName } from "../../appName.js";
import { useConductorDiscovery } from "../useConductorDiscovery.js";
import { useDriverConductor } from "../useDriverConductor.js";

type ConductorSettings = {
  primaryOrchestratorModelId?: string | null;
  models: Parameters<typeof conductorRuntimeModelsFromCatalog>[0];
};

/** Which model and conductor the open (or next) session runs on, and switching either. */
export function useConductorSelection<Controls extends { model: string; driverKind?: DriverKind }>({
  config,
  settings,
  providerKeyStatuses,
  selected,
  newSessionControls,
  setNewSessionControls,
  setSessions,
  refresh,
  setStatus,
}: {
  config: DaemonConfig | null;
  settings: ConductorSettings | null | undefined;
  providerKeyStatuses: ReadonlyArray<{ provider: string; configured: boolean }>;
  selected: SessionRow | null;
  newSessionControls: Controls;
  setNewSessionControls: Dispatch<SetStateAction<Controls>>;
  setSessions: Dispatch<SetStateAction<SessionRow[]>>;
  refresh: () => Promise<unknown>;
  setStatus: (value: string) => void;
}) {
  const [catalogGroups, setCatalogGroups] = useState<CatalogGroup[]>([]);
  const [, setInferenceLoad] = useState<LoadSnapshot | null>(null);
  const [conductorModelPending, setConductorModelPending] = useState(false);
  useEffect(() => {
    const configured = settings?.primaryOrchestratorModelId?.trim();
    if (!configured) return;
    setNewSessionControls((controls) =>
      controls.model.trim() ? controls : { ...controls, model: configured },
    );
  }, [settings?.primaryOrchestratorModelId, setNewSessionControls]);
  const enabledModelOptions = useMemo(
    () => settings?.models.filter((model) => model.enabled) ?? [],
    [settings],
  );
  const providersWithKey = useMemo(
    () =>
      new Set(
        providerKeyStatuses
          .filter((status) => status.configured)
          .map((status) => status.provider.trim().toLowerCase()),
      ),
    [providerKeyStatuses],
  );
  const conductorRuntimeModels = useMemo(() => {
    return conductorRuntimeModelsFromCatalog(enabledModelOptions, providersWithKey);
  }, [enabledModelOptions, providersWithKey]);
  const primaryModelLabel = enabledConductorRuntimeModelLabel(
    selected?.model ?? settings?.primaryOrchestratorModelId,
    conductorRuntimeModels,
  );
  const modelUnavailable = Boolean(selected?.model && !primaryModelLabel);
  const [driverModelIds, setDriverModelIds] = useState<Partial<Record<ExternalDriverKind, string>>>(
    {},
  );
  const selectDriverModel = useCallback(
    (kind: ExternalDriverKind, modelId: string) => {
      setDriverModelIds((current) => ({ ...current, [kind]: modelId }));
      if (!config || !selected?.id || kind !== "claude" || selected.driverKind !== "claude") return;
      void changeClaudeModel(config, selected.id, modelId).then((message) => {
        if (message) setStatus(message);
      });
    },
    [config, selected?.id, selected?.driverKind, setStatus],
  );
  useEffect(() => {
    if (!config) {
      setCatalogGroups([]);
      return;
    }
    void Promise.all([listInferenceCatalog(config), getInferenceLoad(config)])
      .then(([groups, load]) => {
        setCatalogGroups(groups);
        setInferenceLoad(load);
      })
      .catch(() => {
        setCatalogGroups([]);
        setInferenceLoad(null);
      });
  }, [config]);
  const configRouteSelection: InferenceSelection | null =
    selected &&
    !selected.inferenceSelection &&
    selected.providerId &&
    catalogGroups.some(
      (group) => group.authority === "config" && group.connectionId === selected.providerId,
    )
      ? {
          schemaVersion: 1,
          authority: "config",
          connectionId: selected.providerId,
          protocol: "openai_compatible",
          modelId: selected.model,
          routePolicyId: null,
        }
      : null;
  const activeInferenceSelection = selected?.inferenceSelection ?? configRouteSelection ?? null;
  const setConductorRuntimeSelection = useCallback(
    async (selection: InferenceSelection) => {
      if (!config) return;
      try {
        setConductorModelPending(true);
        if (selected?.id) {
          await patchSession(
            config,
            selected.id,
            selection.authority === "config"
              ? { providerId: selection.connectionId, model: selection.modelId }
              : { inferenceSelection: selection },
          );
          await refresh();
        }
        setStatus(`Inference selection set to ${selection.modelId}`);
      } catch (error) {
        setStatus(messageOf(error, "Inference selection switch failed"));
      } finally {
        setConductorModelPending(false);
      }
    },
    [config, refresh, selected?.id, setStatus],
  );
  const conductorDiscovery = useConductorDiscovery(config, driverModelIds);
  const activeConductor: DriverKind =
    (selected ? selected.driverKind : newSessionControls.driverKind) ?? "native";
  const activeConductorModelId =
    activeConductor === "native" ? undefined : driverModelIds[activeConductor];
  const driverConductor = useDriverConductor({
    config,
    session: selected ?? null,
    modelId: activeConductorModelId,
  });
  const driverModelLabel = conductorPillLabel(activeConductor, driverConductor.binding);
  const setConductorRuntimeModel = useCallback(
    async (modelId: string) => {
      if (!config || !modelId.trim()) return;
      setNewSessionControls((controls) => ({ ...controls, model: modelId }));
      const label = conductorRuntimeModels.find((model) => model.id === modelId)?.label ?? modelId;
      if (!selected?.id) {
        setStatus(`Conductor model set to ${label}`);
        return;
      }
      try {
        setConductorModelPending(true);
        await patchSession(config, selected.id, { model: modelId });
        setSessions((rows) =>
          rows.map((row) => (row.id === selected.id ? { ...row, model: modelId } : row)),
        );
        setStatus(`Conductor model set to ${label}`);
      } catch (err) {
        setStatus(messageOf(err, "Conductor model switch failed"));
      } finally {
        setConductorModelPending(false);
      }
    },
    [config, conductorRuntimeModels, selected?.id, setNewSessionControls, setSessions, setStatus],
  );
  const changeConductor = useCallback(
    async (kind: DriverKind) => {
      if (!config) return;
      if (!selected) {
        setNewSessionControls((controls) => ({ ...controls, driverKind: kind }));
        return;
      }
      if (kind === (selected.driverKind ?? "native")) return;
      try {
        await patchSession(config, selected.id, { driverKind: kind });
        setNewSessionControls((controls) => ({ ...controls, driverKind: kind }));
        await refresh();
        setStatus(kind === "native" ? `Conductor: Native ${hostAppName()}` : `Conductor: ${kind}`);
      } catch (err) {
        setStatus(messageOf(err, "Could not change this session's conductor"));
      }
    },
    [config, selected, refresh, setStatus, setNewSessionControls],
  );
  return {
    catalogGroups,
    conductorModelPending,
    enabledModelOptions,
    conductorRuntimeModels,
    primaryModelLabel,
    modelUnavailable,
    selectDriverModel,
    activeInferenceSelection,
    setConductorRuntimeSelection,
    conductorOptions: conductorDiscovery.options,
    activeConductor,
    driverConductor,
    /** How a prompt reaches an external conductor; null when the native one runs the session. */
    driverSend: activeConductor === "native" ? null : driverConductor.send,
    driverModelLabel,
    setConductorRuntimeModel,
    changeConductor,
  };
}
