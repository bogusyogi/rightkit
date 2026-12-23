import { useAttentionStore } from "@rightkit/agent-ui-core/state/attentionStore";

/** The attention density the list and the transcript share, defaulting to normal. */
export function useAttentionDensity() {
  return useAttentionStore((s) => s.density?.density ?? s.list?.density ?? "normal");
}
