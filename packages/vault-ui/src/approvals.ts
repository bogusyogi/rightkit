/**
 * Agent approval rules and the outcome of a receipt. The engine decides what an approval allows; these rules decide
 * what the owner may be offered and what a decision sends. Nothing here shows or asks for a secret.
 */
import type { AgentClient, ApprovalRequest } from "./agents.js";
import type { ViewGuard } from "./records.js";
import { createStore, pageHost, startVisiblePoll, useController, type PollHost } from "./requestQueue.js";

/**
 * How long an "approve once" lasts, sent with the decision. The engine keeps a settled request for this long
 * (`SETTLED_KEEP_SECS` in crates/rightkit-vault-agent/src/agent.rs) and ignores a duration on a one-time decision.
 */
export const ONCE_APPROVAL_SECONDS = 600;

/** The exact request of a one-time approval. `complete` is false when some of it was cut from what the owner is shown. */
export interface OnceRequest {
  complete: boolean;
}

/** The part of an approval request these rules read. */
export interface ApprovalShape {
  /** Present when the request is a one-time request with an exact query and body. */
  once?: OnceRequest | undefined;
  /** `connector_call` for a service call, `ssh_sign` for an SSH signature. */
  operation: string;
}

export interface ApproveDecision {
  decision: "approve";
  duration_seconds: number;
  uses: number;
}

export interface DenyDecision {
  decision: "deny";
}

/** A one-time request: an exact query and body, or an SSH signature. The owner picks no duration for it. */
export const isOneTimeApproval = (req: ApprovalShape): boolean => req.once !== undefined || req.operation === "ssh_sign";

/** A truncated exact request must not be approved: the owner would approve text the window did not show in full. */
export const isTruncatedExact = (req: ApprovalShape): boolean => req.once !== undefined && !req.once.complete;

/** The one-time approval for a request, or undefined when it must not be approved (a truncated exact request). */
export function approveOnceDecision(req: ApprovalShape): ApproveDecision | undefined {
  if (isTruncatedExact(req)) return undefined;
  return { decision: "approve", duration_seconds: ONCE_APPROVAL_SECONDS, uses: 1 };
}

/** An approval with a chosen duration and use count. Undefined until both are chosen and the count is positive. */
export function approveDecision(durationSeconds: number | undefined, uses: number | undefined): ApproveDecision | undefined {
  if (durationSeconds === undefined || uses === undefined || !(uses > 0)) return undefined;
  return { decision: "approve", duration_seconds: durationSeconds, uses };
}

export const DENY: DenyDecision = { decision: "deny" };

export type ReceiptOutcome = "denied" | "done" | "failed" | "approved" | "other";

export interface ReceiptState {
  decision: string;
  status: string;
}

/**
 * The outcome of a receipt, from its decision and status. `detail` is the engine's own status or decision text, shown
 * only for `other`. Checked in this order, so a denial is never shown as done.
 */
export function receiptOutcome(r: ReceiptState): { outcome: ReceiptOutcome; bad: boolean; detail: string } {
  if (r.decision === "deny" || r.decision === "denied" || r.decision === "denied_by_owner") return { outcome: "denied", bad: true, detail: "" };
  if (r.status === "ok" || r.status === "success" || r.status === "done") return { outcome: "done", bad: false, detail: "" };
  if (r.status === "error" || r.status === "failed") return { outcome: "failed", bad: true, detail: "" };
  if (r.decision === "approve" || r.decision === "approved" || r.decision === "approved_by_owner") return { outcome: "approved", bad: false, detail: "" };
  return { outcome: "other", bad: false, detail: r.status || r.decision };
}

/** How often the pending list is read while its view is visible. */
export const APPROVALS_POLL_MS = 3_000;

export interface ApprovalQueueOptions {
  agents: Pick<AgentClient, "approvals">;
  guard: ViewGuard;
  pollMs?: number;
  host?: PollHost;
}

export interface ApprovalQueueState {
  requests: readonly ApprovalRequest[];
  loaded: boolean;
  /** When the list was last read (ms), for the time left on each request. */
  now: number;
  /** The names behind the latest requests that were not there on the read before. Never filled by the first read. */
  fresh: readonly string[];
  notice: string;
}

export function createApprovalQueue({ agents, guard, pollMs = APPROVALS_POLL_MS, host = pageHost }: ApprovalQueueOptions) {
  const store = createStore<ApprovalQueueState>({ requests: [], loaded: false, now: Date.now(), fresh: [], notice: "" });
  let seen: ReadonlySet<string> | undefined;
  let stopPoll = () => {};
  const load = async () => {
    const next = await guard(() => agents.approvals(), (notice) => store.set({ notice }));
    if (!next) return;
    const known = seen;
    seen = new Set(next.map((r) => r.request_id));
    const fresh = known ? next.filter((r) => !known.has(r.request_id)).map((r) => r.principal.display_name) : [];
    store.set({ notice: "", requests: next, now: Date.now(), loaded: true, ...(fresh.length ? { fresh } : {}) });
  };
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => { stopPoll(); stopPoll = startVisiblePoll(() => void load(), pollMs, host); },
    stop: () => { stopPoll(); stopPoll = () => {}; },
    load,
  };
}

export type ApprovalQueue = ReturnType<typeof createApprovalQueue>;

/** The waiting approvals for one view. The options are read when the view mounts. */
export const useApprovalQueue = (options: ApprovalQueueOptions) =>
  useController<ApprovalQueueState, ApprovalQueue>(() => createApprovalQueue(options));
