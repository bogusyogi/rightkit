/**
 * The owner's side of a command-line or page request (`vault.owner.pending`, `vault.owner.decide`, window-only). The engine
 * sends the action, the fields and, for a run, the program and arguments. It sends no value. An approval gives the values
 * once to the one request that asked for them. `program` and `args` are only what the caller claims: the engine cannot
 * check them, so the window must say so.
 */
import { EngineError, type EngineCall } from "./engine.js";
import { createStore, pageHost, startVisiblePoll, useController, type PollHost } from "./requestQueue.js";

/** The commands of the owner client. */
export type OwnerCommand = "vault.owner.decide" | "vault.owner.pending";

/** `inject-file` writes the values to `target`: a window that does not name it must not offer to allow it. */
export type OwnerAction = "read" | "run" | "inject" | "inject-file" | "fill";

export interface OwnerWanted {
  item: string;
  title: string;
  username: string | null;
  collection: string;
  field: string;
}

export interface OwnerRequest {
  /** The id to answer with `decide`. */
  request: string;
  action: OwnerAction;
  /** Set for `run` only. What the caller says it will run. */
  program: string | null;
  /** Set for `run` only. What the caller says it will pass. */
  args: string[];
  /** Set for `fill` only: the page the fill is for. */
  origin: string | null;
  wanted: OwnerWanted[];
  /** Set for `inject-file` only: the absolute path the caller says it will write. */
  target?: string;
  /** Set with `target`: whether a file already there is overwritten. */
  overwrite?: boolean;
  /** Seconds left before the request lapses. */
  expires_in: number;
}

interface RawPending {
  requests: { request: string; action: string; program: string | null; args: string[]; origin: string | null; wanted: OwnerWanted[]; target?: string | null; overwrite?: boolean | null; expires_in: number }[];
}

export function createOwnerClient(call: EngineCall<OwnerCommand>) {
  return {
    /** The requests waiting for an answer. Empty when none wait. */
    pending: async (): Promise<OwnerRequest[]> => {
      const raw = await call<RawPending>("vault.owner.pending");
      return raw.requests.map((r) => ({
        request: r.request,
        action: r.action as OwnerAction,
        program: r.program,
        args: r.args,
        origin: r.origin,
        wanted: r.wanted,
        expires_in: r.expires_in,
        ...(r.target != null ? { target: r.target, overwrite: r.overwrite === true } : {}),
      }));
    },
    /** Answers one waiting request. `approve: false` refuses it. */
    decide: (request: string, approve: boolean) => call<{ approved: boolean }>("vault.owner.decide", { request, approve }),
  };
}

export type OwnerClient = ReturnType<typeof createOwnerClient>;

/** How often the waiting requests are read while the window is visible. Requests lapse after about two minutes. */
export const OWNER_POLL_MS = 2_000;

const OWNER_ACTIONS: ReadonlySet<string> = new Set<OwnerAction>(["read", "run", "inject", "inject-file", "fill"]);

/** True for an action this client knows. An unknown one can only be refused: the person cannot be told what it does. */
export const isKnownOwnerAction = (action: string): action is OwnerAction => OWNER_ACTIONS.has(action);

/**
 * What a request discloses beyond its fields, by action: for a run the program and arguments, which the caller only
 * claims (say so), and for a fill the page. Every other action discloses neither.
 */
export function ownerDisclosure(request: Pick<OwnerRequest, "action" | "program" | "args" | "origin">): {
  run?: { program: string; args: readonly string[] };
  page?: string;
} {
  if (request.action === "run") return { run: { program: request.program ?? "", args: request.args } };
  if (request.action === "fill") return { page: request.origin ?? "" };
  return {};
}

/** Whole seconds left on a request read at `readAt` (ms), never below zero. */
export const secondsLeft = (expiresIn: number, readAt: number, now: number): number =>
  Math.max(0, Math.round(expiresIn - (now - readAt) / 1000));

export interface OwnerQueueOptions {
  owner: OwnerClient;
  pollMs?: number;
  host?: PollHost;
}

export interface OwnerQueueState {
  requests: readonly OwnerRequest[];
  /** When the list was last read (ms). */
  now: number;
  /** The id of the request being answered. */
  busy: string | undefined;
  /** Why the last answer did not land: the request was gone, or the call failed. */
  problem: "" | "gone" | "failed";
}

export function createOwnerQueue({ owner, pollMs = OWNER_POLL_MS, host = pageHost }: OwnerQueueOptions) {
  const store = createStore<OwnerQueueState>({ requests: [], now: Date.now(), busy: undefined, problem: "" });
  let stopPoll = () => {};
  // The engine answers "locked" when the vault is closed; nothing can be waiting then, so a failed read shows nothing.
  // A problem belongs to the requests on screen: once none wait, it goes too.
  const load = async () => {
    try {
      const next = await owner.pending();
      store.set({ requests: next, now: Date.now(), ...(next.length === 0 ? { problem: "" } : {}) });
    } catch {
      store.set({ requests: [], problem: "" });
    }
  };
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => { stopPoll(); stopPoll = startVisiblePoll(() => void load(), pollMs, host); },
    stop: () => { stopPoll(); stopPoll = () => {}; },
    load,
    /** Answers one request, then reads the list again. An unknown action is never allowed. */
    answer: async (request: OwnerRequest, approve: boolean) => {
      if (approve && !isKnownOwnerAction(request.action)) return;
      store.set({ busy: request.request, problem: "" });
      try {
        await owner.decide(request.request, approve);
      } catch (e) {
        store.set({ problem: e instanceof EngineError && e.code === "not_found" ? "gone" : "failed" });
      } finally {
        store.set({ busy: undefined });
      }
      await load();
    },
  };
}

export type OwnerQueue = ReturnType<typeof createOwnerQueue>;

/** The requests waiting for the owner, for one view. The options are read when the view mounts. */
export const useOwnerQueue = (options: OwnerQueueOptions) => useController<OwnerQueueState, OwnerQueue>(() => createOwnerQueue(options));
