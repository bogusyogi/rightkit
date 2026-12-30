// The lockdown state machine (W4-07), decided by the core. No browser API, no clock of its own: the caller passes a
// monotonic time in milliseconds. The initial state is "unconfirmed", never "open".
import { core } from "./loader.js";

// How long one confirmation lets an operation start.
export const FRESH_MS = 2000;

export type LockState =
  | { kind: "unconfirmed"; reason: string }
  | { kind: "open"; at: number; epoch: number }
  | { kind: "locked"; at: number; sessions: number; epoch: number };

export const INITIAL: LockState = { kind: "unconfirmed", reason: "not_checked" };

export type Operation = "list" | "fill" | "reveal" | "capture" | "save";

export type ParsedReply =
  | { ok: true; locked: boolean; sessions: number; epoch: number }
  | { ok: false; reason: string };

export function parseReply(raw: unknown): ParsedReply {
  return core.lock_parse_reply(raw) as ParsedReply;
}

export type LockEvent =
  // A reply to a `lockdown` request that was SENT at `at`.
  | { type: "reply"; raw: unknown; at: number }
  | { type: "failure"; code: string }
  | { type: "host_lost" };

export function next(state: LockState, event: LockEvent): LockState {
  return core.lock_next(state, event) as LockState;
}

export type Verdict = { allow: true; epoch: number } | { allow: false; reason: string };

export function guard(state: LockState, _operation: Operation, now: number): Verdict {
  return core.lock_guard(state, now) as Verdict;
}

export function unchanged(before: LockState, after: LockState): boolean {
  return core.lock_unchanged(before, after);
}

export function mustPurge(state: LockState): boolean {
  return core.lock_must_purge(state);
}

export type Banner = "none" | "locked" | "unconfirmed";

export function banner(state: LockState): Banner {
  return core.lock_banner(state) as Banner;
}
