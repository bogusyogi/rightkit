import type { DaemonConfig } from "./types.js";
import { conductorRuntimeModelsFromCatalog } from "./conductorModels.js";
import { getOrchestrationSettings } from "./daemon/settings-plugins-remote.js";

/** The engine's conductor roster as a model picker reads it: the models and the primary one. */
export async function loadConductorRoster(config: DaemonConfig) {
  const roster = await getOrchestrationSettings(config, "");
  return {
    models: conductorRuntimeModelsFromCatalog(roster.models),
    primaryId: roster.primaryOrchestratorModelId,
  };
}
