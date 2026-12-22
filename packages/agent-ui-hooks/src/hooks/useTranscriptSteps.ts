import { useEffect, useState } from "react";
import { getTranscriptSteps } from "@rightkit/agent-ui-core/lib/daemon";
import type { DaemonConfig, TranscriptStep, TranscriptTurnRollup } from "@rightkit/agent-ui-core/lib/types";

export interface TranscriptStepsIndex {
  byCall: ReadonlyMap<string, TranscriptStep>;
  turns: readonly TranscriptTurnRollup[];
}

const EMPTY: TranscriptStepsIndex = { byCall: new Map(), turns: [] };

export function useTranscriptSteps(
  config: DaemonConfig | null,
  sessionId: string | null,
  working: boolean,
  messageCount: number,
): TranscriptStepsIndex {
  const [loaded, setLoaded] = useState<{ sessionId: string; index: TranscriptStepsIndex } | null>(
    null,
  );

  useEffect(() => {
    if (!config || !sessionId || working || messageCount === 0) return;
    let cancelled = false;
    void getTranscriptSteps(config, sessionId)
      .then((response) => {
        if (cancelled) return;
        setLoaded({
          sessionId,
          index: {
            byCall: new Map(response.steps.map((step) => [step.toolCallId, step])),
            turns: [...response.turns].sort((a, b) => a.turnIndex - b.turnIndex),
          },
        });
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [config, sessionId, working, messageCount]);

  return loaded && loaded.sessionId === sessionId ? loaded.index : EMPTY;
}
