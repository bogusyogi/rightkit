import type { ExecutionBackendConfig, ExecutionNetworkProfile } from "@rightkit/agent-ui-core/lib/types";
import type { NetworkProfileDraft, ResourceLimitsDraft } from "./types.js";

export function resourceLimitsDraft(backend: ExecutionBackendConfig): ResourceLimitsDraft {
  return {
    cpu: formatLimitInput(backend.resourceLimits.cpu),
    memoryMb: formatLimitInput(backend.resourceLimits.memoryMb),
    diskMb: formatLimitInput(backend.resourceLimits.diskMb),
  };
}

export function formatLimitInput(value?: number | null) {
  return value ? String(value) : "";
}

export function resourceDraftValid(draft: ResourceLimitsDraft) {
  return [draft.cpu, draft.memoryMb, draft.diskMb].every((value) => {
    if (!value.trim()) return true;
    const parsed = Number(value);
    return Number.isInteger(parsed) && parsed > 0;
  });
}

export function parseResourceLimitsDraft(draft: ResourceLimitsDraft) {
  return {
    cpu: parseOptionalPositiveInt(draft.cpu),
    memoryMb: parseOptionalPositiveInt(draft.memoryMb),
    diskMb: parseOptionalPositiveInt(draft.diskMb),
  };
}

export function parseOptionalPositiveInt(value: string) {
  const trimmed = value.trim();
  return trimmed ? Number(trimmed) : null;
}

export function initialResourceDraft(backend: ExecutionBackendConfig): ResourceLimitsDraft {
  return {
    cpu: formatLimitInput(backend.resourceLimits.cpu),
    memoryMb: formatLimitInput(backend.resourceLimits.memoryMb),
    diskMb: formatLimitInput(backend.resourceLimits.diskMb),
  };
}

export function emptyNetworkProfileDraft(): NetworkProfileDraft {
  return {
    id: "workspace-egress",
    name: "Workspace egress",
    defaultMode: "deny",
    allowHosts: "",
    allowPrivateNetworks: false,
    denyPrivateNetworks: true,
  };
}

export function networkProfileDraftFrom(profile: ExecutionNetworkProfile): NetworkProfileDraft {
  return {
    id: profile.id,
    name: profile.name,
    defaultMode: profile.default,
    allowHosts: profile.allowHosts.join("\n"),
    allowPrivateNetworks: profile.allowPrivateNetworks,
    denyPrivateNetworks: profile.denyPrivateNetworks,
  };
}

export function splitNetworkProfileHosts(value: string): string[] {
  return value
    .split(/[\n,]+/)
    .map((host) => host.trim())
    .filter(Boolean);
}
