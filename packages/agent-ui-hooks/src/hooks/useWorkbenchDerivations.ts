import { useEffect, useMemo } from "react";
import { deriveRoleRuns } from "@rightkit/agent-ui-core/lib/runRoles";
import { annotateTurns } from "@rightkit/agent-ui-core/lib/turnSummary";

export function useTranscriptTurns(...[messages, events, density]: Parameters<typeof annotateTurns>) {
  return useMemo(() => annotateTurns(messages, events, density), [messages, events, density]);
}

export function useRoleRuns(...[events, artifacts, wording]: Parameters<typeof deriveRoleRuns>) {
  return useMemo(() => deriveRoleRuns(events, artifacts, wording), [events, artifacts, wording]);
}

/** Puts a dismissal flag back to false whenever `key` changes, e.g. on a session switch. */
export function useClearOnKeyChange(key: unknown, setFlag: (value: boolean) => void) {
  useEffect(() => {
    void key;
    setFlag(false);
  }, [key, setFlag]);
}
