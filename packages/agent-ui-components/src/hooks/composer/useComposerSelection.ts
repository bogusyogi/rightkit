import { isClaudeProvider, type Account } from "@rightkit/agent-ui-core/lib/accounts/accounts";
import type { PermissionMode } from "@rightkit/agent-ui-core/lib/daemon";
import type { ConductorRuntimeModel } from "@rightkit/agent-ui-core/lib/conductorModels";
import type { ConductorOption } from "@rightkit/agent-ui-core/lib/conductorOptions";
import type { DriverKind, ExternalDriverKind } from "@rightkit/agent-ui-core/lib/types";
import {
  inferenceSelectionKey,
  selectionForCatalogModel,
  type CatalogGroup,
  type InferenceSelection,
} from "@rightkit/agent-ui-core/lib/types/inference";
import type { ComposerEffort } from "@rightkit/agent-ui-core/state/composerStore";

export type EffortTier = "faster" | "balanced" | "deeper";

/** Which fallback model prompt applies when no model label is selected. */
export function modelPromptKey(modelUnavailable: boolean, modelOptionsCount: number): "connect" | "choose" {
  return !modelUnavailable && modelOptionsCount === 0 ? "connect" : "choose";
}
/** Which prompt the empty editor shows: goal mode wins over a fresh session. */
export function composerPromptKey(showGoalComposer: boolean, fresh: boolean): "goal" | "fresh" | "session" {
  if (showGoalComposer) return "goal";
  return fresh ? "fresh" : "session";
}

/** The name of the external conductor bringing its own model, or nothing while the native one conducts. */
export function externalConductorName(activeConductor: DriverKind, conductorOptions: ConductorOption[]): string | null {
  if (activeConductor === "native") return null;
  return conductorOptions.find((option) => option.kind === activeConductor)?.label ?? activeConductor;
}

export const EFFORT_TIERS: readonly EffortTier[] = ["faster", "balanced", "deeper"];
export function effortTier(effort: ComposerEffort): EffortTier {
  return effort === "smarter" ? "deeper" : effort;
}

const PERMISSION_ORDER: PermissionMode[] = ["plan", "ask", "accept-edits", "auto-safe", "bypass"];
/** Permission modes from the most restrictive to the least. */
export function orderPermissionModes(modes: readonly PermissionMode[]): PermissionMode[] {
  return [...modes].sort((a, b) => PERMISSION_ORDER.indexOf(a) - PERMISSION_ORDER.indexOf(b));
}

const concreteModels = (group: CatalogGroup) =>
  group.models.filter((model) => !model.id.startsWith("auto/"));

/** The selectable rows of one catalog group. */
export function catalogChoices(group: CatalogGroup, activeSelection: InferenceSelection | null) {
  return concreteModels(group).map((model) => {
    const selection = selectionForCatalogModel(group, model.id);
    return {
      model,
      selection,
      selected: inferenceSelectionKey(selection) === inferenceSelectionKey(activeSelection),
      disabled: !model.selectable || group.state !== "ready",
    };
  });
}

const normalizeModelName = (value: string) => value.toLowerCase().replace(/[^a-z0-9.]/g, "");

/** Which model the composer is on. The host words the states that have no model name. */
export function resolveModelSelection({
  primaryModelLabel,
  driverModelLabel,
  modelUnavailable,
  modelOptions,
  catalogGroups,
  activeSelection,
}: {
  primaryModelLabel: string | null;
  driverModelLabel?: string | null;
  modelUnavailable: boolean;
  modelOptions: ConductorRuntimeModel[];
  catalogGroups: CatalogGroup[];
  activeSelection: InferenceSelection | null;
}) {
  const primary = normalizeModelName(primaryModelLabel ?? "");
  const activeModel = modelOptions.find((option) =>
    [option.id, option.label, ...option.aliases].some(
      (candidate) => normalizeModelName(candidate) === primary,
    ),
  );
  // A config route session names a catalog model that has no entry in modelOptions.
  const activeCatalogModelId =
    activeSelection &&
    catalogGroups.some(
      (group) =>
        group.authority === activeSelection.authority &&
        group.connectionId === activeSelection.connectionId &&
        group.models.some((model) => model.id === activeSelection.modelId),
    )
      ? activeSelection.modelId
      : null;
  const concreteCatalogGroups = catalogGroups.filter((group) => concreteModels(group).length > 0);
  return {
    activeModel,
    selectedModelLabel: driverModelLabel ?? activeModel?.label ?? activeCatalogModelId,
    modelStateUnavailable:
      !driverModelLabel &&
      !activeModel &&
      !activeCatalogModelId &&
      (modelUnavailable || modelOptions.length === 0),
    concreteCatalogGroups,
    hasConcreteCatalogModels: concreteCatalogGroups.length > 0,
  };
}

/** The vendor accounts to offer per provider, with that conductor's models and selection. */
export function accountModelGroups(
  providerKinds: readonly ("claude" | "codex")[],
  accounts: readonly Account[],
  conductorOptions: ConductorOption[],
  activeConductor: DriverKind,
) {
  return providerKinds.flatMap((providerKind) => {
    const providerAccounts = accounts.filter((account) =>
      providerKind === "claude"
        ? isClaudeProvider(account.provider)
        : account.provider.toLowerCase() === providerKind,
    );
    if (providerAccounts.length === 0) return [];
    const option = conductorOptions.find((entry) => entry.kind === providerKind);
    return [
      {
        providerKind,
        accounts: providerAccounts,
        models: (option?.models ?? []).map((model) => ({ id: model.id, label: model.label })),
        selectedModelId: activeConductor === providerKind ? (option?.selectedModelId ?? null) : null,
      },
    ];
  });
}

/** Whether a conductor's model is the one in use. */
export function isConductorModelSelected(
  conductor: { kind: DriverKind; selectedModelId?: string | null },
  activeConductor: DriverKind,
  modelId: string,
): boolean {
  return conductor.kind === activeConductor && conductor.selectedModelId === modelId;
}

/** The model menu's picks. Each one applies the change and closes the menu. */
export function modelMenuActions({
  activeConductor,
  close,
  onSelectionChange,
  onConductorChange,
  onConductorModelChange,
  onConductorModelSelect,
  onSelectAccount,
  onOpenModelSettings,
}: {
  activeConductor: DriverKind;
  close: () => void;
  onSelectionChange?: (selection: InferenceSelection) => void;
  onConductorChange: (kind: DriverKind) => void;
  onConductorModelChange: (modelId: string) => void;
  onConductorModelSelect: (kind: ExternalDriverKind, modelId: string) => void;
  onSelectAccount?: (accountId: string) => void;
  onOpenModelSettings?: () => void;
}) {
  return {
    openModelSettings() {
      close();
      onOpenModelSettings?.();
    },
    chooseSelection(selection: InferenceSelection) {
      onSelectionChange?.(selection);
      close();
    },
    chooseConductor(kind: DriverKind) {
      onConductorChange(kind);
      close();
    },
    chooseNativeModel(modelId: string) {
      if (activeConductor !== "native") onConductorChange("native");
      onConductorModelChange(modelId);
      close();
    },
    chooseConductorModel(kind: ExternalDriverKind, modelId: string) {
      onConductorChange(kind);
      onConductorModelSelect(kind, modelId);
      close();
    },
    chooseAccountModel(kind: ExternalDriverKind, accountId: string, modelId: string) {
      onSelectAccount?.(accountId);
      if (activeConductor !== kind) onConductorChange(kind);
      onConductorModelSelect(kind, modelId);
      close();
    },
  };
}

/** Whether a native model option is the one in use, and whether it cannot be picked. */
export function modelOptionState(
  option: { id: string; unavailableReason?: string | null },
  activeConductor: DriverKind,
  activeModelId: string | null | undefined,
): { selected: boolean; blocked: boolean } {
  return {
    selected: activeConductor === "native" && option.id === activeModelId,
    blocked: Boolean(option.unavailableReason),
  };
}
