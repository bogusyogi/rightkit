import { useState } from "react";
import { runPhases, type RoleRun, type RunWording } from "@rightkit/agent-ui-core/lib/runRoles";
import { formatSpan } from "@rightkit/agent-ui-core/lib/turnSummary";
import { agentsCost } from "./runFacts.js";
import type { RunRoster } from "./useRunRoster.js";

/** Run strip state: phases, the open phase (a failed one until the user picks), run span and total cost. */
export function useRunStrip(run: RoleRun, roster: RunRoster, wording: RunWording) {
  const [picked, setPicked] = useState<string | null | undefined>(undefined);
  const phases = runPhases(run, wording);
  const selected =
    picked === undefined
      ? (phases.find((phase) => phase.state === "fail") ?? null)
      : (phases.find((phase) => phase.key === picked) ?? null);
  const span = formatSpan(run.startedAt, run.endedAt);
  const cost = agentsCost(
    run.steps.flatMap((step) => step.agents),
    roster,
  );
  /** Picking the open phase closes it. */
  const togglePick = (key: string) => setPicked(selected?.key === key ? null : key);
  return { phases, selected, setPicked, togglePick, span, cost };
}
