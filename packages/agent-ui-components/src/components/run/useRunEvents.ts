import { useEffect, useMemo, useState } from "react";
import { replayEventPages } from "@rightkit/agent-ui-core/lib/daemon";
import type { DaemonConfig, ProtocolEvent } from "@rightkit/agent-ui-core/lib/types";

const RUN_KINDS = new Set<ProtocolEvent["$kind"]>([
  "userMessageSubmitted",
  "dispatchDecided",
  "subAgentSpawned",
  "subAgentOutput",
  "subAgentCompleted",
  "subAgentCancelled",
  "taskGraphUpdated",
  "verificationFinished",
]);

export function useRunEvents(
  config: DaemonConfig | null,
  sessionId: string | null,
  live: ProtocolEvent[],
): ProtocolEvent[] {
  const [saved, setSaved] = useState<{ sessionId: string; events: ProtocolEvent[] } | null>(null);

  useEffect(() => {
    if (!config || !sessionId) return;
    const abort = new AbortController();
    const events: ProtocolEvent[] = [];
    replayEventPages(
      config,
      sessionId,
      0,
      (event) => {
        if (RUN_KINDS.has(event.$kind)) events.push(event);
      },
      abort.signal,
    ).then(
      () => {
        if (!abort.signal.aborted) setSaved({ sessionId, events });
      },
      () => undefined,
    );
    return () => abort.abort();
  }, [config, sessionId]);

  return useMemo(() => {
    const past = saved?.sessionId === sessionId ? saved.events : [];
    const seen = new Set(past.map((event) => event.seq));
    return [...past, ...live.filter((event) => !seen.has(event.seq))];
  }, [live, saved, sessionId]);
}
