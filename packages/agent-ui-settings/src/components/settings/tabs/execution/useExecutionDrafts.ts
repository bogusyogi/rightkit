import { useEffect, useState } from "react";
import type { CoreSandboxSettings, CoreSandboxTier, ExecutionBackendConfig, ExecutionNetworkDefault, ExecutionNetworkProfile } from "@rightkit/agent-ui-core/lib/types";
import type { BackendDoctorReport } from "@rightkit/agent-ui-core/lib/types";
import type { NetworkProfileDraft, ResourceLimitsDraft } from "./types.js";
import { emptyNetworkProfileDraft, initialResourceDraft, resourceDraftValid, resourceLimitsDraft, splitNetworkProfileHosts } from "./drafts.js";

export function useExecutionBackendDrafts(backend: ExecutionBackendConfig, doctorReport?: BackendDoctorReport) {
  const [resourceDraft, setResourceDraft] = useState<ResourceLimitsDraft>(() =>
    initialResourceDraft(backend),
  );
  const [networkDraft, setNetworkDraft] = useState(backend.networkProfile ?? "");
  const verdict = doctorReport?.verdict ?? (backend.enabled ? "warn" : "block");
  const networkDirty = networkDraft !== (backend.networkProfile ?? "");
  return { resourceDraft, setResourceDraft, networkDraft, setNetworkDraft, networkDirty, verdict };
}

/** The default backend stays enabled, and only an enabled backend can become the default. */
export function executionBackendActions(backend: {
  enabled: boolean;
  isDefault: boolean;
  enabledPending: boolean;
  defaultPending: boolean;
}) {
  return {
    canToggleEnabled: !backend.isDefault && !backend.enabledPending,
    canSetDefault: !backend.isDefault && backend.enabled && !backend.defaultPending,
  };
}

export function resourceLimitsFormState(
  backend: ExecutionBackendConfig,
  draft: ResourceLimitsDraft,
  pending = false,
) {
  const baseline = resourceLimitsDraft(backend);
  const dirty =
    draft.cpu !== baseline.cpu ||
    draft.memoryMb !== baseline.memoryMb ||
    draft.diskMb !== baseline.diskMb;
  const valid = resourceDraftValid(draft);
  /** Only a changed, valid draft is saved, one save at a time. */
  return { dirty, valid, canSave: dirty && valid && !pending };
}

export function useCoreSandboxTierDraft(settings: CoreSandboxSettings | null) {
  const [draftTier, setDraftTier] = useState<CoreSandboxTier>(
    settings?.workspaceTier ?? settings?.tier ?? "landlock-seccomp",
  );
  const savedWorkspaceTier = settings?.workspaceTier ?? settings?.tier;
  useEffect(() => {
    if (savedWorkspaceTier) {
      setDraftTier(savedWorkspaceTier);
    }
  }, [savedWorkspaceTier]);
  const tierDirty = settings ? draftTier !== savedWorkspaceTier : draftTier !== "landlock-seccomp";
  return { draftTier, setDraftTier, savedWorkspaceTier, tierDirty };
}

export type NetworkProfileDefinitionBody = {
  name?: string;
  default?: ExecutionNetworkDefault;
  allowHosts?: string[];
  allowPrivateNetworks?: boolean;
  denyPrivateNetworks?: boolean;
};

export function useNetworkProfileDraft(
  pendingId: string | null,
  onSaveDefinition: (profileId: string, body: NetworkProfileDefinitionBody) => void,
) {
  const [draft, setDraft] = useState<NetworkProfileDraft>(() => emptyNetworkProfileDraft());
  const [confirmDeleteOpen, setConfirmDeleteOpen] = useState(false);
  const draftId = draft.id.trim();
  const saving = draftId ? pendingId === `profile:${draftId}` : false;
  const deleting = draftId ? pendingId === `profile-delete:${draftId}` : false;
  const saveDisabled = !draftId || saving || deleting;
  const deleteDisabled = !draftId || saving || deleting;
  const save = () =>
    onSaveDefinition(draftId, {
      name: draft.name.trim() || draftId,
      default: draft.defaultMode,
      allowHosts: splitNetworkProfileHosts(draft.allowHosts),
      allowPrivateNetworks: draft.allowPrivateNetworks,
      denyPrivateNetworks: draft.denyPrivateNetworks,
    });
  return { draft, setDraft, draftId, saving, deleting, saveDisabled, deleteDisabled, save, confirmDeleteOpen, setConfirmDeleteOpen };
}
