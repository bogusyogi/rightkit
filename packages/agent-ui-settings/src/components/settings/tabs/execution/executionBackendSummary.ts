import type { ExecutionBackendRegistry } from "@rightkit/agent-ui-core/lib/types";

export function executionBackendSummary(registry: ExecutionBackendRegistry | null) {
  const backends = registry?.backends ?? [];
  const profiles = registry?.networkProfiles ?? [];
  const enabledCount = backends.filter((backend) => backend.enabled).length;
  return {
    backends,
    profiles,
    defaultBackend: registry?.defaultBackend ?? "local",
    enabledCount,
    profilesStatus: profiles.length > 0 ? ("pass" as const) : ("warn" as const),
    enabledStatus: enabledCount > 0 ? ("pass" as const) : ("block" as const),
  };
}
