import type { ProtocolEvent, TranscriptMessage } from "../types.js";
import { isInternalTranscriptMessage, normalizeTranscriptMessage } from "../transcriptMessages.js";

export function appendTranscriptMessage(
  rows: TranscriptMessage[],
  message: TranscriptMessage,
): TranscriptMessage[] {
  if (isInternalTranscriptMessage(message)) return rows;
  const row = normalizeTranscriptMessage(message);
  return rows.some((existing) => existing.id === row.id)
    ? rows
    : [...rows.filter((existing) => existing.id !== row.id), row];
}

// Kinds the daemon never stores. Each carries the number of the newest stored event, so it is
// neither a repeat of that event nor a new resume position.
const LIVE_ONLY_KINDS: ReadonlySet<string> = new Set([
  "assistantDelta",
  "toolOutputDelta",
  "toolArgumentsPartial",
  "persistenceFailed",
]);

export function isLiveOnlyEvent(event: { $kind: string }): boolean {
  return LIVE_ONLY_KINDS.has(event.$kind);
}

export function appendProtocolEvent(rows: ProtocolEvent[], event: ProtocolEvent): ProtocolEvent[] {
  // A live event kept here would hide the stored event of the same number.
  if (isLiveOnlyEvent(event)) return rows;
  return rows.some((row) => row.seq === event.seq) ? rows : [...rows, event];
}

export function computeHighWaterSeqFromTranscript(rows: TranscriptMessage[]): number {
  let high = 0;
  for (const row of rows) {
    const id = row.id ?? "";
    const lastColon = id.lastIndexOf(":");
    const candidate = lastColon >= 0 ? id.slice(lastColon + 1) : id;
    const match = candidate.match(/(\d+)$/);
    if (!match) continue;
    const parsed = Number.parseInt(match[1], 10);
    if (Number.isFinite(parsed) && parsed > high) high = parsed;
  }
  return high;
}

export function isTerminalStreamEvent(event: ProtocolEvent): boolean {
  switch (event.$kind) {
    case "sessionTurnFinished":
    case "runInterrupted":
    case "runFailed":
    case "budgetExceeded":
      return true;
    default:
      return false;
  }
}

export function shouldFlushBeforeEvent(event: ProtocolEvent): boolean {
  return (
    isTerminalStreamEvent(event) ||
    event.$kind === "assistantMessageCompleted" ||
    event.$kind === "toolCallStarted" ||
    event.$kind === "toolResultAdded"
  );
}

export interface StreamScope {
  sessionId: string;
  generation: number;
}

export interface StreamReconcilerSnapshot extends StreamScope {
  lastSeq: number;
}

export class StreamReconciler {
  private activeSessionId: string | null = null;
  private generation = 0;
  private lastSeq = 0;

  openSession(sessionId: string, afterSeq = 0): StreamScope {
    this.activeSessionId = sessionId;
    this.lastSeq = Math.max(0, afterSeq);
    this.generation += 1;
    return this.scope();
  }

  closeSession(): void {
    this.activeSessionId = null;
    this.lastSeq = 0;
    this.generation += 1;
  }

  seedFromTranscript(sessionId: string, rows: TranscriptMessage[]): StreamScope {
    return this.openSession(sessionId, computeHighWaterSeqFromTranscript(rows));
  }

  scope(): StreamScope {
    if (this.activeSessionId === null) {
      throw new Error("Cannot create a stream scope before opening a session");
    }
    return { sessionId: this.activeSessionId, generation: this.generation };
  }

  snapshot(): StreamReconcilerSnapshot {
    return { ...this.scope(), lastSeq: this.lastSeq };
  }

  accept(event: ProtocolEvent, scope: StreamScope = this.scope()): boolean {
    if (
      this.activeSessionId === null ||
      scope.generation !== this.generation ||
      scope.sessionId !== this.activeSessionId ||
      event.sessionId !== this.activeSessionId
    ) {
      return false;
    }
    if (isLiveOnlyEvent(event)) return true;
    if (event.seq <= this.lastSeq) return false;
    this.lastSeq = event.seq;
    return true;
  }

  acceptHistory(
    events: ProtocolEvent[],
    onEvent?: (event: ProtocolEvent) => void,
    scope: StreamScope = this.scope(),
  ): ProtocolEvent[] {
    const accepted: ProtocolEvent[] = [];
    for (const event of [...events].sort((a, b) => a.seq - b.seq)) {
      if (!this.accept(event, scope)) continue;
      accepted.push(event);
      onEvent?.(event);
    }
    return accepted;
  }
}

export function createStreamReconciler(): StreamReconciler {
  return new StreamReconciler();
}
