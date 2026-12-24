import type { HarnessRadarSnapshot } from "@rightkit/agent-ui-core/lib/types";

const ISSUES_SHOWN = 3;

export function deriveHarnessRadar(snapshot: HarnessRadarSnapshot) {
  return {
    capabilityEntries: snapshot.capabilities.map((capability) => ({
      capability,
      count: snapshot.capabilityMap[capability] ?? 0,
    })),
    primaryValidation: snapshot.validations[0],
    primaryIssues: snapshot.validations[0]?.issues.slice(0, ISSUES_SHOWN) ?? [],
    actionableChanges: snapshot.changes.filter((change) => change.status !== "unchanged"),
    changesByProject: new Map(snapshot.changes.map((change) => [change.projectName, change])),
  };
}
