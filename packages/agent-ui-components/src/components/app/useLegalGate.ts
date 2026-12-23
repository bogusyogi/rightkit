import { useEffect } from "react";
import { useLegalStore } from "@rightkit/agent-ui-core/state/legal";

/** Loads the saved acceptance and says which of the gate's three screens applies. */
export function useLegalGate() {
  const status = useLegalStore((state) => state.status);
  const receipt = useLegalStore((state) => state.receipt);
  const load = useLegalStore((state) => state.load);
  const retry = useLegalStore((state) => state.retry);
  useEffect(() => {
    void load();
  }, [load]);
  const gate: "loading" | "stalled" | "unaccepted" | "accepted" =
    status === "loading" || status === "stalled" ? status : receipt === null ? "unaccepted" : "accepted";
  return { gate, retry };
}
