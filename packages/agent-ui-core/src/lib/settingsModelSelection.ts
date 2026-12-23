import type { ModelCatalogEntry, OrchestrationSettings } from "./types.js";
import { inferenceSelectionKey, type InferenceSelection } from "./types/inference.js";

type ModelChoiceSource = Pick<
  OrchestrationSettings,
  "primaryOrchestratorModelId" | "models" | "agents"
>;

export interface ModelChoiceDraft {
  primarySelection?: InferenceSelection | null;
  roleSelections?: Record<string, InferenceSelection | null>;
}

export interface ModelChoiceBody {
  primaryOrchestratorModelId?: string;
  modelOverrides?: Record<string, string>;
}

export function selectionForEntry(entry: ModelCatalogEntry): InferenceSelection {
  return {
    schemaVersion: 1,
    authority: "config",
    connectionId: entry.provider,
    protocol: "openai_compatible",
    modelId: entry.modelSlug,
    routePolicyId: null,
  };
}

export function primarySelectionFromSettings(
  settings: ModelChoiceSource,
): InferenceSelection | null {
  const id = settings.primaryOrchestratorModelId;
  const entry =
    settings.models.find((model) => model.id === id) ??
    settings.models.find((model) => model.modelSlug === id);
  return entry ? selectionForEntry(entry) : null;
}

export function roleSelectionsFromSettings(
  settings: ModelChoiceSource,
): Record<string, InferenceSelection> {
  const selections: Record<string, InferenceSelection> = {};
  for (const agent of settings.agents) {
    const entry = settings.models.find((model) => model.id === agent.modelId);
    if (entry) selections[agent.id] = selectionForEntry(entry);
  }
  return selections;
}

function engineSlugFor(
  settings: ModelChoiceSource,
  selection: InferenceSelection,
  label: string,
): string {
  const matches =
    selection.authority === "config"
      ? settings.models.filter((model) => model.modelSlug === selection.modelId)
      : [];
  const entry = matches.find((model) => model.provider === selection.connectionId) ?? matches[0];
  if (!entry) {
    throw new Error(
      `${label}: the engine settings catalog has no model ${selection.modelId} for ${selection.connectionId}`,
    );
  }
  return entry.modelSlug;
}

export function modelChoiceBody(
  settings: ModelChoiceSource,
  draft: ModelChoiceDraft,
): ModelChoiceBody {
  const body: ModelChoiceBody = {};
  const primary = draft.primarySelection;
  if (
    primary &&
    inferenceSelectionKey(primary) !== inferenceSelectionKey(primarySelectionFromSettings(settings))
  ) {
    body.primaryOrchestratorModelId = engineSlugFor(settings, primary, "Conductor model");
  }
  const baseline = roleSelectionsFromSettings(settings);
  const overrides: Record<string, string> = {};
  for (const agent of settings.agents) {
    if (!draft.roleSelections || !Object.hasOwn(draft.roleSelections, agent.id)) continue;
    const selection = draft.roleSelections[agent.id];
    if (selection === null) {
      overrides[agent.id] = "";
      continue;
    }
    if (inferenceSelectionKey(selection) === inferenceSelectionKey(baseline[agent.id])) continue;
    overrides[agent.id] = engineSlugFor(settings, selection, `Model for ${agent.name}`);
  }
  if (Object.keys(overrides).length > 0) body.modelOverrides = overrides;
  return body;
}

export function entryMatchesSelection(
  entry: ModelCatalogEntry,
  selection: InferenceSelection | null | undefined,
): boolean {
  const key = inferenceSelectionKey(selection);
  return key !== "" && inferenceSelectionKey(selectionForEntry(entry)) === key;
}
