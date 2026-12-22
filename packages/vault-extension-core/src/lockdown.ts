// The lockdown state machine (W4-07). Pure: no browser API, no clock of its own (the caller passes a monotonic time in
// milliseconds), so every rule is testable without a browser.
//
// The engine answers `lockdown` with {locked, agent_sessions, epoch}. The extension may fill, reveal or capture ONLY
// while its latest confirmation says "no agent session is active" and that confirmation is fresh. Everything else is a
// refusal: an agent session, no answer, a late answer, a malformed answer, a host that does not know the method, a host
// that went away. The initial state is "unconfirmed", never "open".

// How long one confirmation lets an operation start. Each operation takes its own confirmation first, so this is a
// second guard against using an old one, not the way the extension learns the answer.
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

// The host's reply result, exactly: three known fields, a boolean and two whole numbers, and `locked` agreeing with the
// count. Anything else is not a confirmation. A reply that says "not locked" while counting a session is a malformed
// reply, not an open one.
export function parseReply(raw: unknown): ParsedReply {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return { ok: false, reason: "malformed" };
  const record = raw as Record<string, unknown>;
  const keys = Object.keys(record).sort();
  if (keys.length !== 3 || keys[0] !== "agent_sessions" || keys[1] !== "epoch" || keys[2] !== "locked") {
    return { ok: false, reason: "malformed" };
  }
  const { locked, agent_sessions: sessions, epoch } = record;
  if (typeof locked !== "boolean") return { ok: false, reason: "malformed" };
  if (typeof sessions !== "number" || !Number.isInteger(sessions) || sessions < 0 || sessions > 0xffffffff) {
    return { ok: false, reason: "malformed" };
  }
  if (typeof epoch !== "number" || !Number.isSafeInteger(epoch) || epoch < 0) return { ok: false, reason: "malformed" };
  if (locked !== sessions > 0) return { ok: false, reason: "malformed" };
  return { ok: true, locked, sessions, epoch };
}

export type LockEvent =
  // A reply to a `lockdown` request that was SENT at `at` (the send time, not the arrival time: an agent that started
  // while the request was in flight must not be missed).
  | { type: "reply"; raw: unknown; at: number }
  // The request failed: the host said an error code, timed out, or could not be started.
  | { type: "failure"; code: string }
  // The port to the host closed.
  | { type: "host_lost" };

function stampOf(state: LockState): number | null {
  return state.kind === "unconfirmed" ? null : state.at;
}

// The next state. A failure or a lost host always leaves "unconfirmed", whatever the state was. A reply sent earlier
// than the state's own stamp is a late answer to an older question and is ignored, so an old "open" can never overwrite
// a newer "locked".
export function next(state: LockState, event: LockEvent): LockState {
  switch (event.type) {
    case "failure":
      return { kind: "unconfirmed", reason: event.code };
    case "host_lost":
      return { kind: "unconfirmed", reason: "host_unavailable" };
    case "reply": {
      const stamp = stampOf(state);
      if (stamp !== null && event.at < stamp) return state;
      const parsed = parseReply(event.raw);
      if (!parsed.ok) return { kind: "unconfirmed", reason: parsed.reason };
      return parsed.locked
        ? { kind: "locked", at: event.at, sessions: parsed.sessions, epoch: parsed.epoch }
        : { kind: "open", at: event.at, epoch: parsed.epoch };
    }
  }
}

export type Verdict = { allow: true; epoch: number } | { allow: false; reason: string };

// May `operation` start now? Only from a fresh "open". Every operation is gated the same way: there is no operation
// that a lockdown lets through.
export function guard(state: LockState, _operation: Operation, now: number): Verdict {
  switch (state.kind) {
    case "locked":
      return { allow: false, reason: "locked" };
    case "unconfirmed":
      return { allow: false, reason: "unconfirmed" };
    case "open":
      if (!(now >= state.at) || now - state.at > FRESH_MS) return { allow: false, reason: "unconfirmed" };
      return { allow: true, epoch: state.epoch };
  }
}

// Between the check before an operation and the check after it, nothing may have changed: both open, same epoch.
export function unchanged(before: LockState, after: LockState): boolean {
  return before.kind === "open" && after.kind === "open" && before.epoch === after.epoch;
}

// Whether anything the extension holds for a later save (a captured login) must be dropped on entering `state`.
export function mustPurge(state: LockState): boolean {
  return state.kind !== "open";
}

export type Banner = "none" | "locked" | "unconfirmed";

// What the page and the toolbar show. A confirmed agent session shows the lock banner on pages; an unconfirmed state
// refuses just the same but shows only on the toolbar and in the popup, so a person without the app running is not
// shown a banner on every page.
export function banner(state: LockState): Banner {
  return state.kind === "open" ? "none" : state.kind;
}
