import type { ProtocolEvent } from "@rightkit/agent-ui-core/lib/types";
import { createEditedFileCollector, type EditedFileChange } from "./transcriptParsing.js";

export function sortEventsBySeq<T extends { seq: number }>(events: readonly T[]): T[] {
  return [...events].sort((a, b) => a.seq - b.seq);
}

export function withdrawnToolCallIds(events: readonly ProtocolEvent[]): Set<string> {
  const withdrawn = new Set<string>();
  for (const event of events) {
    if (event.$kind === "toolApprovalResolved" && event.reason === "cancelled") {
      withdrawn.add(event.toolCallId);
    }
  }
  return withdrawn;
}

/** Pairs each item with how many earlier items share its key. */
export function withOccurrenceIndex<T>(
  items: readonly T[],
  keyOf: (item: T) => string,
): Array<{ item: T; occurrence: number }> {
  const occurrences = new Map<string, number>();
  return items.map((item) => {
    const key = keyOf(item);
    const occurrence = occurrences.get(key) ?? 0;
    occurrences.set(key, occurrence + 1);
    return { item, occurrence };
  });
}

export type TranscriptItem =
  | { kind: "editedFiles"; key: string; files: EditedFileChange[] }
  | { kind: "toolCall"; key: string; name: string; argumentsJson: string }
  | { kind: "toolResult"; key: string; toolCallId: string | null; summary: string }
  | { kind: "approvalWithdrawn"; key: string }
  | { kind: "event"; key: string; event: ProtocolEvent };

/**
 * Folds protocol events, in seq order, into the items a transcript shows. File edits collect into
 * one group that closes with the assistant message; a withdrawn approval request is left out.
 */
export function foldTranscriptEvents(events: readonly ProtocolEvent[]): TranscriptItem[] {
  const withdrawn = withdrawnToolCallIds(events);
  const edited = createEditedFileCollector();
  const items: TranscriptItem[] = [];
  const flushEditedFiles = (at: string) => {
    const files = edited.take();
    if (files.length > 0) items.push({ kind: "editedFiles", key: `edited-files-${at}`, files });
  };
  for (const event of sortEventsBySeq(events)) {
    const key = `${event.$kind}-${event.seq}`;
    switch (event.$kind) {
      case "assistantMessageCompleted":
        flushEditedFiles(key);
        break;
      case "toolCallStarted":
        edited.callStarted(event.call);
        items.push({ kind: "toolCall", key, name: event.call.name, argumentsJson: event.call.argumentsJson });
        break;
      case "toolResultAdded":
        if (edited.resultAdded(event.result)) break;
        items.push({ kind: "toolResult", key, toolCallId: event.result.toolCallId ?? null, summary: event.result.summary });
        break;
      case "toolApprovalRequested":
        if (!withdrawn.has(event.call.id)) items.push({ kind: "event", key, event });
        break;
      case "toolApprovalResolved":
        items.push(event.reason === "cancelled" ? { kind: "approvalWithdrawn", key } : { kind: "event", key, event });
        break;
      default:
        items.push({ kind: "event", key, event });
    }
  }
  flushEditedFiles("stream-end");
  return items;
}

export interface TranscriptChipWording {
  approved: string;
  rejected: string;
  usage: string;
  usageTokens: (promptTokens: number, completionTokens: number) => string;
  route: (agentRole: string, modelId: string) => string;
  routeDetail: (tier: string, snapshotHash: string) => string;
}

export interface TranscriptChip {
  modelId: string;
  tier?: string;
  cost?: number;
  hoverDetail?: string;
}

/** The one-line chip a routing, approval or usage event shows; null for any other event. */
export function transcriptChip(event: ProtocolEvent, wording: TranscriptChipWording): TranscriptChip | null {
  switch (event.$kind) {
    case "toolApprovalResolved":
      return { modelId: event.approved ? wording.approved : wording.rejected, tier: event.toolCallId };
    case "providerRouteUpdated":
      return { modelId: `${event.provider}/${event.model}`, tier: event.state };
    case "dispatchDecided":
      return { modelId: event.strategy, tier: event.rationale };
    case "usageUpdated":
      return {
        modelId: wording.usage,
        cost: event.costUsd,
        tier: wording.usageTokens(event.promptTokens, event.completionTokens),
      };
    case "modelRouteDecision":
      return {
        modelId: wording.route(event.agentRole, event.modelId),
        cost: event.estCostUsd,
        tier: event.reason,
        hoverDetail: wording.routeDetail(event.tier, event.priceSnapshot.hash),
      };
    default:
      return null;
  }
}
