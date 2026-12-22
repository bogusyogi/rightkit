import { groupTranscriptMessages } from "./transcriptGroups.js";
import type { ProtocolEvent, TranscriptDensity, TranscriptMessage } from "./types.js";

export interface CheckpointInfo {
  userMessageId: string;
  at: string;
}

export interface ResultInfo {
  toolCount: number;
  startedAt: string;
  endedAt: string;
  costUsd: number | null;
}

export interface TurnAnnotations {
  checkpoints: Map<string, CheckpointInfo>;
  resultGroupId: string | null;
  result: ResultInfo | null;
  lastGroupId: string | null;
}

export function turnCostUsd(
  events: readonly ProtocolEvent[],
  startedAt: string,
  isFirstTurn: boolean,
): number | null {
  const start = Date.parse(startedAt);
  if (!Number.isFinite(start)) return null;
  let before: number | null = null;
  let last: number | null = null;
  let lastAt = Number.NEGATIVE_INFINITY;
  let beforeAt = Number.NEGATIVE_INFINITY;
  for (const event of events) {
    if (event.$kind !== "usageUpdated") continue;
    const at = Date.parse(event.createdAt);
    if (!Number.isFinite(at)) continue;
    if (at < start) {
      if (at >= beforeAt) {
        beforeAt = at;
        before = event.costUsd;
      }
    } else if (at >= lastAt) {
      lastAt = at;
      last = event.costUsd;
    }
  }
  if (last === null) return null;
  if (before === null) return isFirstTurn && last >= 0 ? last : null;
  return last >= before ? last - before : null;
}

function groupEndedAt(group: ReturnType<typeof groupTranscriptMessages>[number]): string | null {
  switch (group.kind) {
    case "human":
    case "assistant":
    case "compact":
      return group.message.createdAt;
    case "assistant:processing":
      return (
        group.toolResults[group.toolResults.length - 1]?.createdAt ??
        group.assistant?.createdAt ??
        null
      );
    default:
      return null;
  }
}

export function annotateTurns(
  messages: readonly TranscriptMessage[],
  events: readonly ProtocolEvent[],
  density: TranscriptDensity | "compact" | "comfortable" | null | undefined,
): TurnAnnotations {
  const groups = groupTranscriptMessages(messages as TranscriptMessage[], null, density);
  const checkpoints = new Map<string, CheckpointInfo>();
  let lastAt: string | null = null;
  let humanCount = 0;
  let turnStart: string | null = null;
  let turnToolCount = 0;
  let turnEnd: string | null = null;
  let turnLastGroupId: string | null = null;

  for (const group of groups) {
    if (group.kind === "human") {
      humanCount += 1;
      if (humanCount > 1 && lastAt) {
        checkpoints.set(group.id, { userMessageId: group.message.id, at: lastAt });
      }
      turnStart = group.message.createdAt;
      turnToolCount = 0;
      turnEnd = group.message.createdAt;
      turnLastGroupId = group.id;
    } else if (group.kind !== "assistant:clarification") {
      turnLastGroupId = group.id;
      if (group.kind === "assistant:processing") {
        turnToolCount += Math.max(group.toolCalls.length, group.toolResults.length);
      }
    }
    const endedAt = groupEndedAt(group);
    if (endedAt) {
      lastAt = endedAt;
      if (group.kind !== "compact") turnEnd = endedAt;
    }
  }

  const finished = turnStart !== null && turnLastGroupId !== null && turnToolCount > 0;
  return {
    checkpoints,
    resultGroupId: finished ? turnLastGroupId : null,
    result:
      finished && turnStart && turnEnd
        ? {
            toolCount: turnToolCount,
            startedAt: turnStart,
            endedAt: turnEnd,
            costUsd: turnCostUsd(events, turnStart, humanCount === 1),
          }
        : null,
    lastGroupId: groups.length > 0 ? groups[groups.length - 1].id : null,
  };
}

export function formatClock(iso: string): string | null {
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return null;
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

export function formatSpan(startIso: string, endIso: string): string | null {
  const ms = Date.parse(endIso) - Date.parse(startIso);
  if (!Number.isFinite(ms) || ms < 0) return null;
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${String(s % 60).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}
