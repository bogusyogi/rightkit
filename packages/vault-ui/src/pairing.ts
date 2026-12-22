/**
 * Pairing sequencing, both sides: the new device (join) and the approving device (pair). The engine holds every key and
 * does every check; this module decides which step follows which, what a refusal means for the session, and how a
 * pasted message is read. A pairing message is public data the person carries between two devices.
 */

/** A pairing message, kept as the JSON it is: the engine reads it, the host only carries it. */
export type PairingMessage = Record<string, unknown>;

/** What the approver sends the new device at the end: the signed device list and the keys sealed to it. */
export interface JoinBundle {
  roster: unknown[];
  sealed: string;
}

/** The text of a message, to carry to the other device as it is. */
export const wireText = (message: object): string => JSON.stringify(message);

/** A pasted message: a JSON object, or undefined when the text is not one. */
export function parseMessage(raw: string): PairingMessage | undefined {
  try {
    const value: unknown = JSON.parse(raw.trim());
    return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as PairingMessage) : undefined;
  } catch {
    return undefined;
  }
}

/** A pasted bundle: a JSON object with a `roster` array and a `sealed` string. */
export function parseBundle(raw: string): JoinBundle | undefined {
  const message = parseMessage(raw);
  if (!message || !Array.isArray(message["roster"]) || typeof message["sealed"] !== "string") return undefined;
  return { roster: message["roster"] as unknown[], sealed: message["sealed"] };
}

/**
 * Refusals after which a join cannot go on: the engine drops the session (`FATAL` in
 * crates/rightkit-vault-sync/src/driver/join.rs). The approving side drops its session on `pairing_burned`,
 * `pairing_expired` and `pairing_unknown`, which `classifyPairingError` also covers.
 */
export const JOIN_FATAL_CODES: readonly string[] = ["pairing_burned", "pairing_order", "pairing_expired", "roster_invalid", "bundle_invalid"];

/** What a refusal means, for the person. The view maps each reason to its own words. */
export type PairingReason = "burned" | "unknown" | "expired" | "vault_exists" | "mismatch" | "wrong_password" | "no_host" | "other";

export interface PairingFailure {
  /** True when the session is gone: the person starts again. */
  ends: boolean;
  reason: PairingReason;
}

/**
 * Classifies an engine refusal for a pairing or join. Every code in `JOIN_FATAL_CODES` ends the session, so a join never
 * keeps a session the engine has already dropped. `pairing` with "too many" is the workload enrollment's burned code.
 */
export function classifyPairingError(code: string, message = ""): PairingFailure {
  if (code === "pairing_burned" || (code === "pairing" && /too many/i.test(message))) return { ends: true, reason: "burned" };
  if (code === "pairing_unknown") return { ends: true, reason: "unknown" };
  if (code === "pairing_expired") return { ends: true, reason: "expired" };
  if (code === "vault_exists") return { ends: true, reason: "vault_exists" };
  if (JOIN_FATAL_CODES.includes(code)) return { ends: true, reason: "other" };
  if (code === "pair_mismatch") return { ends: false, reason: "mismatch" };
  if (code === "unlock_failed") return { ends: false, reason: "wrong_password" };
  if (code === "not_configured") return { ends: false, reason: "no_host" };
  return { ends: false, reason: "other" };
}

/* Joining, as the new device. */

export type JoinStep = "start" | "request" | "offer" | "code" | "draft" | "signature" | "bundle" | "password";

export type JoinEvent = "begun" | "offer" | "confirmed" | "drafted" | "signed" | "bundled";

/**
 * The step after an event. `relayed` is true when the sync server carries the messages: then a draft goes straight to
 * the bundle step (the approver's countersignature is polled), and by hand it goes to the signature step first.
 * Undefined means the event does not apply in this step.
 */
export function joinNext(step: JoinStep, relayed: boolean, event: JoinEvent): JoinStep | undefined {
  if (event === "begun" && step === "start") return relayed ? "offer" : "request";
  if (event === "offer" && (step === "request" || step === "offer")) return "code";
  if (event === "confirmed" && step === "code") return "draft";
  if (event === "drafted" && step === "draft") return relayed ? "bundle" : "signature";
  if (event === "signed" && step === "signature") return "bundle";
  if (event === "bundled" && step === "bundle") return "password";
  return undefined;
}

/** The message a relayed join waits for in this step, or undefined when nothing is polled. */
export function joinPolls(step: JoinStep, relayed: boolean): "offer" | "draft" | "bundle" | undefined {
  if (!relayed) return undefined;
  if (step === "offer") return "offer";
  if (step === "draft") return "draft";
  if (step === "bundle") return "bundle";
  return undefined;
}

/* Pairing, as the approving device. */

export type PairStep = "request" | "invite" | "waiting" | "offer" | "reveal" | "code" | "draft" | "bundle" | "done";

export type PairEvent =
  | { type: "invited" }
  | { type: "begun" }
  | { type: "offer_shown" }
  | { type: "revealed" }
  | { type: "checked" }
  | { type: "finished"; hasBundle: boolean }
  | { type: "bundle_done" }
  | { type: "polled"; to: "code" | "done" };

/**
 * The step after an event. Through the sync server (`relayed`) the person pastes nothing: an invitation is shown, the
 * engine is polled while waiting, and the code is shown when the new device has sent its reveal. Undefined means the
 * event does not apply in this step.
 */
export function pairNext(step: PairStep, relayed: boolean, event: PairEvent): PairStep | undefined {
  switch (event.type) {
    case "invited": return step === "request" ? "invite" : undefined;
    case "begun": return step === "request" ? "offer" : undefined;
    case "offer_shown": return step === "offer" ? "reveal" : undefined;
    case "revealed": return step === "reveal" ? "code" : undefined;
    case "checked": return step === "code" ? (relayed ? "waiting" : "draft") : undefined;
    case "finished": return step === "draft" ? (event.hasBundle ? "bundle" : "done") : undefined;
    case "bundle_done": return step === "bundle" ? "done" : undefined;
    case "polled": {
      if (!relayed || (step !== "invite" && step !== "waiting")) return undefined;
      return event.to === "code" ? "code" : "done";
    }
  }
}

/** True while the engine should be polled: a relayed pairing waiting for the new device's next message. */
export const pairPolls = (step: PairStep, relayed: boolean): boolean => relayed && (step === "invite" || step === "waiting");
