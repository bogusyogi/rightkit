import type { ExecutionBackendConfig } from "@rightkit/agent-ui-core/lib/types";

export function capabilityLabel(value: string) {
  return value.replace(/([A-Z])/g, " $1").replace(/^./, (match) => match.toUpperCase());
}

export function advertisedCapabilityLabels(supports: ExecutionBackendConfig["supports"]): string[] {
  return Object.entries(supports)
    .filter(([, enabled]) => enabled)
    .map(([name]) => capabilityLabel(name));
}
