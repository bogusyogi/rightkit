/**
 * The agent access screens, driven: the owner's global stop, the paired agents with their grants, the activity list and
 * pairing a program. The engine decides everything; no call here carries a secret. The app supplies the words.
 */
import { useRef } from "react";
import type { AgentClient, AgentGrant, AgentPrincipal, AgentReceipt } from "./agents.js";
import { EngineError, isLocked } from "./engine.js";
import type { ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";

export type KillOutcome = "stopped" | "stop_not_saved" | "resumed" | "resume_failed" | "failed";

export interface KillSwitchOptions {
  agents: Pick<AgentClient, "grants" | "halt" | "resume">;
  guard: ViewGuard;
}

export interface KillSwitchState {
  /** Undefined while the engine has not said. */
  halted: boolean | undefined;
  busy: boolean;
  outcome: KillOutcome | undefined;
}

export function createKillSwitch({ agents, guard }: KillSwitchOptions) {
  const store = createStore<KillSwitchState>({ halted: undefined, busy: false, outcome: undefined });
  const load = async () => {
    const next = await guard(() => agents.grants(), () => store.set({ halted: undefined }));
    if (next) store.set({ halted: next.halted });
  };
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => void load(),
    stop: () => {},
    load,
    /** A stop can be asked at any time, and a resume at any time. The outcome is what the engine answered. */
    toggle: async (halt: boolean) => {
      store.set({ busy: true, outcome: undefined });
      const done = await guard(() => (halt ? agents.halt() : agents.resume()), () => store.set({ outcome: "failed" }));
      store.set({ busy: false });
      if (!done) return;
      const outcome: KillOutcome = halt ? (done.stored ? "stopped" : "stop_not_saved") : (done.halted ? "resume_failed" : "resumed");
      store.set({ halted: done.halted, outcome });
    },
  };
}

export type KillSwitchController = ReturnType<typeof createKillSwitch>;

export const useKillSwitch = (options: KillSwitchOptions) => useController<KillSwitchState, KillSwitchController>(() => createKillSwitch(options));

export interface PrincipalsOptions {
  agents: Pick<AgentClient, "principals" | "grants" | "revoke">;
  guard: ViewGuard;
  words: { failed: string };
}

export interface PrincipalsState {
  list: readonly AgentPrincipal[];
  grants: readonly AgentGrant[];
  loaded: boolean;
  notice: string;
}

export function createPrincipals({ agents, guard, words }: PrincipalsOptions) {
  const store = createStore<PrincipalsState>({ list: [], grants: [], loaded: false, notice: "" });
  const fail = (notice: string) => store.set({ notice });
  const load = async () => {
    const [next, all] = await Promise.all([guard(() => agents.principals(), fail), guard(() => agents.grants(), fail)]);
    if (next) store.set({ list: next, loaded: true });
    if (all) store.set({ grants: all.grants });
  };
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => void load(),
    stop: () => {},
    load,
    /** Removes an agent. Ask the person first. */
    revoke: async (principal: Pick<AgentPrincipal, "id">) => {
      store.set({ notice: "" });
      await guard(async () => { await agents.revoke(principal.id); await load(); }, () => store.set({ notice: words.failed }));
    },
  };
}

export type PrincipalsController = ReturnType<typeof createPrincipals>;

export const usePrincipals = (options: PrincipalsOptions) => useController<PrincipalsState, PrincipalsController>(() => createPrincipals(options));

export interface ActivityOptions {
  agents: Pick<AgentClient, "receipts" | "principals">;
  guard: ViewGuard;
  limit?: number;
}

export interface ActivityState {
  list: readonly AgentReceipt[];
  names: ReadonlyMap<string, string>;
  loaded: boolean;
  notice: string;
}

export function createActivity({ agents, guard, limit = 50 }: ActivityOptions) {
  const store = createStore<ActivityState>({ list: [], names: new Map(), loaded: false, notice: "" });
  const load = async () => {
    await guard(async () => {
      const [receipts, principals] = await Promise.all([agents.receipts(undefined, limit), agents.principals()]);
      store.set({ names: new Map(principals.map((p) => [p.id, p.display_name])), list: receipts, loaded: true });
    }, (notice) => store.set({ notice }));
  };
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => void load(),
    stop: () => {},
    load,
    /** The agent's name, or its id when it is no longer listed. */
    nameOf: (id: string): string => store.get().names.get(id) ?? id,
  };
}

export type ActivityController = ReturnType<typeof createActivity>;

export const useActivity = (options: ActivityOptions) => useController<ActivityState, ActivityController>(() => createActivity(options));

/** The refusals of a pairing that a person can correct. */
export type PairAgentRefusal = "user_required" | "invalid" | "limit";

export function classifyPairAgentRefusal(e: unknown): PairAgentRefusal | undefined {
  if (!(e instanceof EngineError)) return undefined;
  return e.code === "user_required" || e.code === "invalid" || e.code === "limit" ? e.code : undefined;
}

export type PairAgentField = "name" | "harness" | "executable" | "user";

export interface PairAgentOptions {
  agents: Pick<AgentClient, "pair">;
  guard: ViewGuard;
  words: { failed: string; refusal: (reason: PairAgentRefusal) => string };
  onPaired: () => void;
}

export interface PairAgentState {
  name: string;
  harness: string;
  executable: string;
  user: string;
  /** True after a submit, so a missing field is marked only then. */
  tried: boolean;
  busy: boolean;
  notice: string;
}

export function createPairAgent({ agents, guard, words, onPaired }: PairAgentOptions) {
  const store = createStore<PairAgentState>({ name: "", harness: "", executable: "", user: "", tried: false, busy: false, notice: "" });
  /** The name, the program and the OS user it runs as are required. */
  const missing = (field: Exclude<PairAgentField, "harness">): boolean => !store.get()[field].trim();
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: () => {},
    missing,
    type: (field: PairAgentField, value: string) => store.set({ [field]: value }),
    submit: async () => {
      store.set({ tried: true, notice: "" });
      if (missing("name") || missing("executable") || missing("user")) return;
      store.set({ busy: true });
      const { name, harness, executable, user } = store.get();
      const answer = await guard(async () => {
        try {
          await agents.pair({ display_name: name.trim(), harness: harness.trim(), executable: executable.trim(), user: user.trim() });
          return { refused: undefined };
        } catch (e) {
          const refused = isLocked(e) ? undefined : classifyPairAgentRefusal(e);
          if (refused) return { refused };
          throw e;
        }
      }, () => store.set({ notice: words.failed }));
      store.set({ busy: false });
      if (!answer) return;
      if (answer.refused) store.set({ notice: words.refusal(answer.refused) });
      else onPaired();
    },
  };
}

export type PairAgentController = ReturnType<typeof createPairAgent>;

/** The pairing form for one view. The options are read when the view mounts; `onPaired` is always the latest. */
export function usePairAgent(options: PairAgentOptions) {
  const paired = useRef(options.onPaired);
  paired.current = options.onPaired;
  return useController<PairAgentState, PairAgentController>(() => createPairAgent({ ...options, onPaired: () => paired.current() }));
}
