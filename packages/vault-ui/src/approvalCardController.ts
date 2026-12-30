/**
 * One waiting approval, driven: the duration and use count the owner is choosing, and sending the decision. Each send
 * takes the request as it is shown now, so a decision always carries the plan the owner was looking at. What may be
 * offered is the rule in `approvals.ts`.
 */
import { useRef } from "react";
import type { AgentClient, ApprovalRequest, DecideInput } from "./agents.js";
import { approveDecision, approveOnceDecision, DENY, isTier2Token, TIER2_TOKEN_MAX_SECONDS } from "./approvals.js";
import type { ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";

export interface ApprovalCardOptions {
  agents: Pick<AgentClient, "decide">;
  guard: ViewGuard;
  words: { failed: string };
  onDecided: () => void;
}

export interface ApprovalCardState {
  choosing: boolean;
  /** Seconds. */
  duration: number | undefined;
  uses: number | undefined;
  /** Whether a pinned command (`run`) may return its output to the agent. Always defaults to false. */
  allowOutput: boolean;
  busy: boolean;
  notice: string;
}

export function createApprovalCard({ agents, guard, words, onDecided }: ApprovalCardOptions) {
  const store = createStore<ApprovalCardState>({ choosing: false, duration: undefined, uses: undefined, allowOutput: false, busy: false, notice: "" });
  const send = async (req: ApprovalRequest, input: Pick<DecideInput, "decision" | "duration_seconds" | "uses" | "allow_output">) => {
    store.set({ busy: true, notice: "" });
    const done = await guard(() => agents.decide({ request_id: req.request_id, plan_hash: req.plan_hash, ...input }), () => store.set({ notice: words.failed }));
    store.set({ busy: false });
    if (done) onDecided();
  };
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: () => {},
    choose: (choosing: boolean) => store.set(choosing ? { choosing } : { choosing, allowOutput: false }),
    chooseDuration: (duration: number) => store.set({ duration }),
    chooseUses: (uses: number) => store.set({ uses }),
    setAllowOutput: (allowOutput: boolean) => store.set({ allowOutput }),
    ready: (req?: ApprovalRequest) => {
      const { duration, uses } = store.get();
      if (duration === undefined || uses === undefined || !(duration > 0) || !(uses > 0)) return false;
      if (req && isTier2Token(req) && duration > TIER2_TOKEN_MAX_SECONDS) return false;
      return true;
    },
    approve: async (req: ApprovalRequest) => {
      const { duration, uses, allowOutput } = store.get();
      const decision = approveDecision(duration, uses, { req, allowOutput });
      if (decision) await send(req, decision);
    },
    approveOnce: async (req: ApprovalRequest) => {
      const decision = approveOnceDecision(req);
      if (decision) await send(req, decision);
    },
    deny: (req: ApprovalRequest) => send(req, DENY),
  };
}

export type ApprovalCardController = ReturnType<typeof createApprovalCard>;

/** The state of one card. The options are read when it mounts; `onDecided` is always the latest. */
export function useApprovalCard(options: ApprovalCardOptions) {
  const decided = useRef(options.onDecided);
  decided.current = options.onDecided;
  return useController<ApprovalCardState, ApprovalCardController>(() => createApprovalCard({ ...options, onDecided: () => decided.current() }));
}
