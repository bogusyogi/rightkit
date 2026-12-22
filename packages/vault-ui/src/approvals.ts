/**
 * Agent approval rules and the outcome of a receipt. The engine decides what an approval allows; these rules decide
 * what the owner may be offered and what a decision sends. Nothing here shows or asks for a secret.
 */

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
