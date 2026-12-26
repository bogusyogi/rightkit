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

/** The network profile a backend is set to; blank means none. */
export function networkProfileSelection(draft: string): string | null {
  return draft.trim() || null;
}

/** What a network profile is called while it may still be unnamed. */
export function networkProfileDisplayName(draft: { name: string }, draftId: string): string {
  return draft.name.trim() || draftId;
}

const DOCTOR_CHECKS_SHOWN = 3;

export function doctorCheckPreview<Check>(checks: readonly Check[]): Check[] {
  return checks.slice(0, DOCTOR_CHECKS_SHOWN);
}

/**
 * The core sandbox diagnostics check. Without one the tier is unproven (warn), and there is nothing to
 * fix (pass).
 */
export function coreSandboxStatus<Check extends { id: string; status: "pass" | "warn" | "block" }>(
  report: { checks: readonly Check[] } | null,
) {
  const check = report?.checks.find((item) => item.id === "core_sandbox");
  return { check, status: check?.status ?? "warn", fixStatus: check?.status ?? "pass" } as const;
}

/** The caps a backend has, worded by the host; `none` when nothing is capped. */
export function formatResourceLimits(
  limits: ExecutionBackendConfig["resourceLimits"],
  words: {
    cpu: (count: number) => string;
    memory: (mb: number) => string;
    disk: (mb: number) => string;
    none: string;
  },
): string {
  const parts = [
    limits.cpu ? words.cpu(limits.cpu) : null,
    limits.memoryMb ? words.memory(limits.memoryMb) : null,
    limits.diskMb ? words.disk(limits.diskMb) : null,
  ].filter(Boolean);
  return parts.length ? parts.join(" · ") : words.none;
}
