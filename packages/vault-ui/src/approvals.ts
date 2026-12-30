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

/** The lengths an owner may approve for, in seconds. */
export const APPROVAL_DURATION_SECONDS = [15 * 60, 60 * 60, 8 * 60 * 60] as const;

/** Tier-2 minted tokens are capped at 15 minutes (`TOKEN_LIFE_SECS` in rightkit-vault-agent). */
export const TIER2_TOKEN_MAX_SECONDS = 15 * 60;

/** The use counts an owner may approve. The engine has no unlimited grant: an omitted budget means one use. */
export const APPROVAL_USES = [1, 10] as const;

export interface SpanWords {
  spanHours: (hours: number) => string;
  spanMinutes: (minutes: number) => string;
}

export interface TimeLeftWords {
  expired: string;
  leftIn: (span: string) => string;
  spanMinutes: (minutes: number) => string;
  spanSeconds: (seconds: number) => string;
}

/** A length of time in the app's words: whole hours as hours, anything else as at least one minute. */
export const spanText = (seconds: number, words: SpanWords): string =>
  seconds % 3600 === 0 ? words.spanHours(seconds / 3600) : words.spanMinutes(Math.max(1, Math.round(seconds / 60)));

/** The time left until `expiresAt` (Unix seconds): minutes from 90 seconds up, seconds below that. */
export function timeLeftText(expiresAt: number, nowMs: number, words: TimeLeftWords): string {
  const s = Math.round(expiresAt - nowMs / 1000);
  if (s <= 0) return words.expired;
  return words.leftIn(s >= 90 ? words.spanMinutes(Math.round(s / 60)) : words.spanSeconds(s));
}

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
  /** Six-digit matching code tying the prompt to the agent's request. */
  code?: string | undefined;
  /** Checked engine facts: `tier` (1 or 2) and `use` (`call`, `proxy`, `token`, `run`, `fill`, `ssh_sign`). */
  checked?: { tier?: number | undefined; use?: string | undefined } | undefined;
}

export interface ApproveDecision {
  decision: "approve";
  duration_seconds: number;
  uses: number;
  allow_output?: boolean;
}

export interface DenyDecision {
  decision: "deny";
}

/** A one-time request: an exact query and body, or an SSH signature. The owner picks no duration for it. */
export const isOneTimeApproval = (req: ApprovalShape): boolean => req.once !== undefined || req.operation === "ssh_sign";

/** True when this request mints a Tier-2 short-lived token (capped at 15 minutes). */
export const isTier2Token = (req: ApprovalShape): boolean => req.checked?.tier === 2 || req.checked?.use === "token";

/** True when the owner may opt in to returning a pinned command's output (off by default). */
export const canAllowOutput = (req: ApprovalShape): boolean => req.checked?.use === "run";

/** The duration choices the owner may pick for this request. Tier-2 tokens never offer more than 15 minutes. */
export const approvalDurationOptions = (req?: ApprovalShape): readonly number[] =>
  req && isTier2Token(req)
    ? APPROVAL_DURATION_SECONDS.filter((s) => s <= TIER2_TOKEN_MAX_SECONDS)
    : APPROVAL_DURATION_SECONDS;

/** The six-digit matching code when the engine supplied a valid one. */
export const approvalMatchingCode = (req: Pick<ApprovalShape, "code">): string | undefined =>
  req.code !== undefined && /^\d{6}$/.test(req.code) ? req.code : undefined;

/**
 * How long an approval of this request would last. A one-time exact request lasts a fixed window; an SSH signature lasts
 * until the request expires (the engine creates no grant for either); anything else shows what the agent asked for,
 * capped at 15 minutes for Tier-2 token requests.
 */
export type ApprovalLifetime =
  | { kind: "window"; seconds: number }
  | { kind: "until_expiry"; expiresAt: number }
  | { kind: "asked"; seconds: number | undefined };

export function approvalLifetime(req: ApprovalShape & { expires_at: number; duration_seconds?: number | undefined }): ApprovalLifetime {
  if (!isOneTimeApproval(req)) {
    const asked = req.duration_seconds || undefined;
    const seconds = asked !== undefined && isTier2Token(req) ? Math.min(asked, TIER2_TOKEN_MAX_SECONDS) : asked;
    return { kind: "asked", seconds };
  }
  return req.once !== undefined ? { kind: "window", seconds: ONCE_APPROVAL_SECONDS } : { kind: "until_expiry", expiresAt: req.expires_at };
}

/** A truncated exact request must not be approved: the owner would approve text the window did not show in full. */
export const isTruncatedExact = (req: ApprovalShape): boolean => req.once !== undefined && !req.once.complete;

/** The one-time approval for a request, or undefined when it must not be approved (a truncated exact request). */
export function approveOnceDecision(req: ApprovalShape): ApproveDecision | undefined {
  if (isTruncatedExact(req)) return undefined;
  return { decision: "approve", duration_seconds: ONCE_APPROVAL_SECONDS, uses: 1 };
}

export interface ApproveDecisionOptions {
  req?: ApprovalShape;
  /** Off by default; sent only when explicitly enabled for a pinned command (`run`) request. */
  allowOutput?: boolean;
}

/**
 * An approval with a chosen duration and use count. Undefined until both are chosen, positive, and within the Tier-2
 * 15-minute token ceiling when approving a token grant. `allow_output` defaults to off and is included only when opted
 * into for a pinned command (`run`).
 */
export function approveDecision(
  durationSeconds: number | undefined,
  uses: number | undefined,
  options?: ApproveDecisionOptions,
): ApproveDecision | undefined {
  if (durationSeconds === undefined || uses === undefined || !(durationSeconds > 0) || !(uses > 0)) return undefined;
  if (options?.req && isTier2Token(options.req) && durationSeconds > TIER2_TOKEN_MAX_SECONDS) return undefined;
  const allowOutput = options?.allowOutput === true && (!options.req || canAllowOutput(options.req));
  return {
    decision: "approve",
    duration_seconds: durationSeconds,
    uses,
    ...(allowOutput ? { allow_output: true } : {}),
  };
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
