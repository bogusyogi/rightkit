import { useMemo, useState } from "react";
import { deriveRoleRuns, type RunWording } from "@rightkit/agent-ui-core/lib/runRoles";
import type { ArtifactRow, DaemonConfig, ProtocolEvent } from "@rightkit/agent-ui-core/lib/types";
import { useRunEvents } from "./useRunEvents.js";
import { useRunRoster } from "./useRunRoster.js";

/** Run panel data: the latest role run of a session, its agent roster and the open step. */
export function useRunPanel({
  events: live,
  artifacts,
  config,
  sessionId,
  wording,
}: {
  events: ProtocolEvent[];
  artifacts: ArtifactRow[];
  config: DaemonConfig | null;
  sessionId: string | null;
  /** Keep this object stable (module level). */
  wording: RunWording;
}) {
  const events = useRunEvents(config, sessionId, live);
  const run = useMemo(() => deriveRoleRuns(events, artifacts, wording).pop() ?? null, [events, artifacts, wording]);
  const roster = useRunRoster(config, sessionId, events, run !== null);
  const [picked, setPicked] = useState<string | null>(null);
  const toggleStep = (key: string) => setPicked((current) => (current === key ? null : key));
  return { run, roster, picked, setPicked, toggleStep };
}
