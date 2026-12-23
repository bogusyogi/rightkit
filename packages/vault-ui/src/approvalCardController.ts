/**
 * One waiting approval, driven: the duration and use count the owner is choosing, and sending the decision. Each send
 * takes the request as it is shown now, so a decision always carries the plan the owner was looking at. What may be
 * offered is the rule in `approvals.ts`.
 */
import { useRef } from "react";
import type { AgentClient, ApprovalRequest, DecideInput } from "./agents.js";
import { approveDecision, approveOnceDecision, DENY } from "./approvals.js";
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
  busy: boolean;
  notice: string;
}

export function createApprovalCard({ agents, guard, words, onDecided }: ApprovalCardOptions) {
  const store = createStore<ApprovalCardState>({ choosing: false, duration: undefined, uses: undefined, busy: false, notice: "" });
  const send = async (req: ApprovalRequest, input: Pick<DecideInput, "decision" | "duration_seconds" | "uses">) => {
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
    choose: (choosing: boolean) => store.set({ choosing }),
    chooseDuration: (duration: number) => store.set({ duration }),
    chooseUses: (uses: number) => store.set({ uses }),
    ready: () => store.get().duration !== undefined && store.get().uses !== undefined,
    approve: async (req: ApprovalRequest) => {
      const decision = approveDecision(store.get().duration, store.get().uses);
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
