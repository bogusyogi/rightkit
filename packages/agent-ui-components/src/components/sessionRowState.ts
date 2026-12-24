import type { SessionRow } from "@rightkit/agent-ui-core/lib/types";
import type { NeedsInputReason, SessionAttentionState } from "@rightkit/agent-ui-core/state/sessionAttentionStore";

export interface RowMarkLabels {
  approval: string;
  needsYou: string;
  question: string;
  working: string;
  unread: string;
  finished: string;
  stopped: string;
  scheduled: string;
  workingSteps: (done: number, total: number) => string;
}

export interface RelativeTimeLabels {
  now: string;
  minutes: (count: number) => string;
  hours: (count: number) => string;
  days: (count: number) => string;
}

export type RowMarkKind =
  | "approval"
  | "question"
  | "working"
  | "unread"
  | "finished"
  | "stopped"
  | "scheduled";

function markFromChatState(
  session: SessionRow,
  state: SessionAttentionState,
  opened: boolean,
): RowMarkKind | null {
  switch (session.chatState?.state) {
    case "working":
      return "working";
    case "needs_approval":
      return "approval";
    case "asked_question":
      return "question";
    case "finished_unread":
      return opened ? "finished" : "unread";
    case "finished_seen":
      return state === "unread" ? "unread" : "finished";
    case "stopped":
      return "stopped";
    case "scheduled":
      return "scheduled";
    default:
      return null;
  }
}

export function rowMarkKind(
  session: SessionRow,
  state: SessionAttentionState,
  reason: NeedsInputReason | undefined,
  opened = false,
): RowMarkKind | null {
  if (session.chatState) return markFromChatState(session, state, opened);
  if (state === "needs-input") return reason === "question" ? "question" : "approval";
  if (state === "running" || state === "background") return "working";
  if (session.turnActive === true || session.status === "running") return "working";
  if (state === "failed") return "stopped";
  if (state === "unread" || session.tags?.includes("unread")) return "unread";
  if (state === "idle" && session.hasHistory === true) return "finished";
  return null;
}

export function rowCaption(
  kind: RowMarkKind | null,
  needsReasonKnown: boolean,
  labels: RowMarkLabels,
  session?: SessionRow,
): string | null {
  const words = engineWords(kind, labels, session);
  if (words) return words;
  switch (kind) {
    case "approval":
      return needsReasonKnown ? labels.approval : labels.needsYou;
    case "question":
      return labels.question;
    case "working":
      return labels.working;
    case "unread":
      return labels.unread;
    case "finished":
      return labels.finished;
    case "stopped":
      return labels.stopped;
    case "scheduled":
      return labels.scheduled;
    default:
      return null;
  }
}

function engineWords(kind: RowMarkKind | null, labels: RowMarkLabels, session?: SessionRow): string | null {
  const chat = session?.chatState;
  if (!kind || !chat) return null;
  const detail = chat.detail?.trim();
  if (!detail) return null;
  const fromEngine: Record<string, RowMarkKind> = {
    working: "working",
    needs_approval: "approval",
    asked_question: "question",
    finished_unread: "unread",
    finished_seen: "finished",
    stopped: "stopped",
    scheduled: "scheduled",
  };
  if (fromEngine[chat.state] !== kind) return null;
  const goal = session?.goal;
  if (kind === "working" && goal && goal.stepsTotal > 0 && detail === "Working") {
    return labels.workingSteps(goal.stepsDone, goal.stepsTotal);
  }
  return detail;
}

export function relativeTime(iso: string, labels: RelativeTimeLabels, now = Date.now()): string {
  const then = Date.parse(iso);
  if (Number.isNaN(then)) return "";
  const seconds = Math.max(0, Math.floor((now - then) / 1000));
  if (seconds < 60) return labels.now;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return labels.minutes(minutes);
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return labels.hours(hours);
  return labels.days(Math.floor(hours / 24));
}

export function hasPinTag(session: SessionRow): boolean {
  const tags = session.tags ?? [];
  const title = session.title.toLowerCase();
  return tags.includes("pinned") || tags.includes("pin") || title.startsWith("📌") || title.startsWith("[pin]");
}

/** A model id without its provider prefix. */
export function shortModel(model: string): string {
  return model.includes("/") ? model.slice(model.lastIndexOf("/") + 1) : model;
}

/** Enter and Space select a focused row. */
export function selectRowOnKey(event: { key: string; preventDefault: () => void }, select: () => void): void {
  if (event.key !== "Enter" && event.key !== " ") return;
  event.preventDefault();
  select();
}

/** A session row's tags in order: its conductor, its model, its branch. */
export function sessionRowTags(
  driverKind: string | null | undefined,
  model: string,
  branchStem?: string | null,
): string[] {
  return [...(driverKind ? [driverKind] : []), model, ...(branchStem ? [branchStem] : [])];
}
