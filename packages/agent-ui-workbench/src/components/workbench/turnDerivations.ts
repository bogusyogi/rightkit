import type { ProtocolEvent, TranscriptMessage } from "@rightkit/agent-ui-core/lib/types";
import type { TranscriptGroup } from "@rightkit/agent-ui-core/lib/transcriptGroups";

export interface PromptCacheBreak {
  reason: string;
  expected: boolean;
  tokensLost: number;
  turn: number;
}

/** The session's latest prompt and cache-read token counts, and its last cache break. */
export function promptCacheUsage(events: readonly ProtocolEvent[]) {
  let promptTokens = 0;
  let cacheReadTokens = 0;
  let lastBreak: PromptCacheBreak | null = null;
  for (const event of events) {
    if (event.$kind === "usageUpdated") {
      promptTokens = event.promptTokens;
      cacheReadTokens = event.cacheReadTokens ?? 0;
    } else if (event.$kind === "promptCacheBreak") {
      lastBreak = {
        reason: event.reason,
        expected: event.expected,
        tokensLost: event.tokensLost,
        turn: event.turn,
      };
    }
  }
  return { promptTokens, cacheReadTokens, lastBreak };
}

/** The message a transcript group stands for, and its position. */
export function transcriptGroupMetadata(
  group: TranscriptGroup,
  messages: readonly TranscriptMessage[],
): { messageId: string; messageIndex: number } {
  const messageId =
    group.kind === "assistant:clarification"
      ? group.id
      : group.kind === "assistant:processing"
        ? (group.assistant?.id ?? group.toolResults[0]?.id ?? group.id)
        : group.message.id;
  return {
    messageId,
    messageIndex: messages.findIndex((message) => message.id === messageId),
  };
}
