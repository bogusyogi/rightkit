/**
 * The owner's side of a command-line or page request (`vault.owner.pending`, `vault.owner.decide`, window-only). The engine
 * sends the action, the fields and, for a run, the program and arguments. It sends no value. An approval gives the values
 * once to the one request that asked for them. `program` and `args` are only what the caller claims: the engine cannot
 * check them, so the window must say so.
 */
import type { EngineCall } from "./engine.js";

/** The commands of the owner client. */
export type OwnerCommand = "vault.owner.decide" | "vault.owner.pending";

export type OwnerAction = "read" | "run" | "inject" | "fill";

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
  /** Seconds left before the request lapses. */
  expires_in: number;
}

interface RawPending {
  requests: { request: string; action: string; program: string | null; args: string[]; origin: string | null; wanted: OwnerWanted[]; expires_in: number }[];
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
      }));
    },
    /** Answers one waiting request. `approve: false` refuses it. */
    decide: (request: string, approve: boolean) => call<{ approved: boolean }>("vault.owner.decide", { request, approve }),
  };
}

export type OwnerClient = ReturnType<typeof createOwnerClient>;
