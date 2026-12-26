import type { RegistryHealthProjection } from "@rightkit/agent-ui-core/lib/daemon/marketplaces";

export type RegistryHealthState = "unknown" | "available" | "unavailable";

/** Unknown until the registry has answered. */
export function registryHealthState(health: RegistryHealthProjection | null | undefined): RegistryHealthState {
  if (!health) return "unknown";
  return health.available ? "available" : "unavailable";
}
