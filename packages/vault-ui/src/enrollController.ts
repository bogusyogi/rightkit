/**
 * Enrolling a machine as a workload, driven: the session, the refusals that end it, the call sequence and the draft of
 * what the machine is given. The rules are in `workloads.ts`; nothing here carries a key or a secret, and no wording.
 */
import { EngineError, isLocked } from "./engine.js";
import { parseMessage, wireText } from "./pairing.js";
import type { PairingWords } from "./pairingController.js";
import type { ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";
import type { ItemSummary, VaultClient } from "./vault.js";
import {
  agentDraftReducer,
  classifyEnrollError,
  enrollNext,
  issueReady,
  newAgentDraft,
  shareableItems,
  toAgentInput,
  type AgentDraft,
  type AgentDraftAction,
  type ConnectorInfo,
  type EnrollEvent,
  type WorkloadClient,
} from "./workloads.js";

export interface EnrollOptions {
  workloads: Pick<WorkloadClient, "catalog" | "begin" | "reveal" | "issue">;
  vault: Pick<VaultClient, "list">;
  guard: ViewGuard;
  words: PairingWords;
  copyText: (text: string) => Promise<unknown>;
}

export interface EnrollState {
  step: "list" | "request" | "offer" | "reveal" | "scope" | "package";
  session: string;
  label: string;
  input: string;
  out: string;
  code: string;
  typed: string;
  days: string;
  grace: string;
  agents: AgentDraft[];
  connectors: readonly ConnectorInfo[];
  items: readonly ItemSummary[];
  busy: boolean;
  notice: string;
  copied: boolean;
}

export type EnrollField = "input" | "typed" | "days" | "grace";

const START = { step: "list", session: "", label: "", input: "", out: "", code: "", typed: "", notice: "", copied: false } as const;

export function createEnrollController({ workloads, vault, guard, words, copyText }: EnrollOptions) {
  const store = createStore<EnrollState>({ ...START, days: "30", grace: "60", agents: [], connectors: [], items: [], busy: false });
  /** Bumped by every reset, so an answer that arrives for an abandoned enrollment is dropped. */
  let epoch = 0;
  const set = store.set;
  /** True while the one call that returns the package is out: the engine records the workload, so starting over would lose it. */
  let issuing = false;
  const reset = () => {
    if (issuing) return;
    epoch += 1;
    set({ ...START, agents: [] });
  };

  /** A `locked` refusal goes to the guard; a refusal that ends the session sends the person back to the start. */
  const run = async (work: (current: () => boolean) => Promise<void>) => {
    const mine = epoch;
    const current = () => mine === epoch;
    const { step } = store.get();
    set({ busy: true, notice: "" });
    try {
      await guard(async () => {
        try {
          await work(current);
        } catch (e) {
          if (isLocked(e)) throw e;
          if (!current()) return;
          const message = e instanceof Error ? e.message : String(e);
          const { ends, reason } = classifyEnrollError(step, e instanceof EngineError ? e.code : "", message);
          if (ends) reset();
          set({ notice: words.refusal(reason, e) });
        }
      }, (notice) => set({ notice }));
    } finally {
      set({ busy: false });
    }
  };

  /** Moves by the shared step rule. An event that does not apply in this step changes nothing. */
  const advance = (event: EnrollEvent) => {
    const to = enrollNext(store.get().step, event);
    if (to) set({ input: "", copied: false, step: to });
  };

  const draftReady = () => {
    const { typed, agents, days, grace } = store.get();
    return issueReady(typed, agents, days, grace);
  };
  /** Whether the current step's required fields are filled: the pasted message, or the whole draft. */
  const ready = () => {
    const { step, input } = store.get();
    if (step === "request" || step === "reveal") return input.trim() !== "";
    return draftReady();
  };

  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: () => {},
    reset,
    ready,
    type: (field: EnrollField, value: string) => set({ [field]: value }),
    edit: (action: AgentDraftAction) => set({ agents: agentDraftReducer(store.get().agents, action, store.get().connectors) }),
    open: () => run(async (current) => {
      const [known, all] = await Promise.all([workloads.catalog(), vault.list()]);
      if (!current()) return;
      set({ connectors: known, items: shareableItems(all), agents: [newAgentDraft(known)] });
      advance("started");
    }),
    begin: async () => {
      const request = parseMessage(store.get().input);
      if (!request) { set({ notice: words.notJson }); return; }
      await run(async (current) => {
        const r = await workloads.begin(request);
        if (!current()) return;
        set({ session: r.session, label: r.label, out: wireText(r.offer) });
        advance("begun");
      });
    },
    offerShown: () => advance("offer_shown"),
    reveal: async () => {
      const message = parseMessage(store.get().input);
      if (!message) { set({ notice: words.notJson }); return; }
      await run(async (current) => {
        const r = await workloads.reveal(store.get().session, message);
        if (!current()) return;
        set({ code: r.code });
        advance("revealed");
      });
    },
    issue: async () => {
      if (!draftReady()) return;
      await run(async () => {
        const { session, typed, days, grace, agents } = store.get();
        issuing = true;
        try {
          const r = await workloads.issue({ session, code: typed.trim(), days: Number(days), grace_minutes: Number(grace), principals: agents.map(toAgentInput) });
          set({ typed: "", out: r.package });
          advance("issued");
        } finally {
          issuing = false;
        }
      });
    },
    copy: () => guard(async () => { await copyText(store.get().out); set({ copied: true }); }),
  };
}

export type EnrollController = ReturnType<typeof createEnrollController>;

/** The enrollment for one view. The options are read when the view mounts. */
export const useEnrollment = (options: EnrollOptions) => useController<EnrollState, EnrollController>(() => createEnrollController(options));
