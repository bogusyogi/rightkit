// The state of the card that asks the owner to confirm an action with the device check or a PIN: the PIN being typed,
// whether the host offers a typed PIN at all, and which of the four cards applies. The host draws the card, owns the
// wording, the checks and every command.
import { useEffect, useState } from "react";
import { codedError } from "./errors.js";

export type OwnerPinView = "waiting" | "unoffered" | "setPin" | "enter";

/** The card for the current state: waiting on the device check, no PIN offered, no PIN set yet, or the PIN prompt. */
export function ownerPinView({ waiting, offered, pinSet }: { waiting?: boolean; offered: boolean; pinSet?: boolean | null }): OwnerPinView {
  if (waiting) return "waiting";
  if (!offered) return "unoffered";
  if (pinSet === false) return "setPin";
  return "enter";
}

/** The typed-PIN state of the card. `pinOffered` is asked once on mount. */
export function useOwnerPinEntry(pinOffered: () => Promise<boolean>) {
  const [pin, setPin] = useState("");
  const [settingPin, setSettingPin] = useState(false);
  const [offered, setOffered] = useState(true);
  useEffect(() => {
    let live = true;
    void pinOffered().then((yes) => { if (live) setOffered(yes); });
    return () => { live = false; };
  }, []);
  /** Hands back what was typed and clears the field. */
  const take = (): string => {
    const typed = pin;
    setPin("");
    return typed;
  };
  /** Sends what was typed and clears the field; an empty field sends nothing. */
  const submit = (send: (typed: string) => void) => {
    const typed = take();
    if (typed !== "") send(typed);
  };
  /** Clears the field and leaves PIN setting before the host closes the card. */
  const cancel = (close: () => void) => {
    setPin("");
    setSettingPin(false);
    close();
  };
  return { pin, setPin, settingPin, setSettingPin, offered, take, ready: pin !== "", submit, cancel };
}

/** The codes a host puts before the message when the owner check stands in the way. */
export const OWNER_CHECK_CODES = ["unlock_needs_auth", "pin_not_set", "pin_wrong", "pin_locked", "pin_invalid"] as const;

/** The owner-check message inside a failure, or null for any other failure. */
export const ownerProblem = (error: unknown): string | null => codedError(error, OWNER_CHECK_CODES)?.message ?? null;

export interface OwnerSignature {
  challenge: string;
  sig: unknown;
}

export interface OwnerSignAnswer {
  status?: string;
  reason?: string;
  sig?: string;
  code?: string;
  message?: string;
}

/** Hands one request to the platform's own owner check (a fingerprint, a face). */
export type OwnerSign = (request: Record<string, unknown>) => Promise<OwnerSignAnswer>;

/** The parser's own error quotes its input, so a signature that cannot be read fails without it. */
function parseSignature(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    throw new SyntaxError("unreadable owner signature");
  }
}

/** Has the owner sign one challenge. `proof` is null when the check did not sign; `answer` then says why. */
export async function signOwnerChallenge(sign: OwnerSign, request: { op: string; challenge: string; client: string; [extra: string]: unknown }) {
  const answer = await sign(request);
  const proof: OwnerSignature | null =
    answer.status === "signed" && typeof answer.sig === "string" ? { challenge: request.challenge, sig: parseSignature(answer.sig) } : null;
  return { proof, answer };
}

/** `sign`, with a check that could not run answering like one that did not sign. */
export const quietSign = (sign: OwnerSign): OwnerSign => (request) => sign(request).catch((): OwnerSignAnswer => ({}));

/** Replaces a lost PIN behind the platform's owner check. Throws the matching word when it was not signed. */
export async function recoverOwnerPin(
  host: {
    challenge(): Promise<{ challenge?: string; client?: string }>;
    sign: OwnerSign;
    reset(pin: string, proof: OwnerSignature): Promise<unknown>;
  },
  pin: string,
  words: { couldNotStart: string; cancelled: string; unavailable: string },
): Promise<void> {
  const { challenge, client } = await host.challenge();
  if (!challenge || !client) throw new Error(words.couldNotStart);
  const { proof, answer } = await signOwnerChallenge(quietSign(host.sign), { op: "recover", kind: "recover", challenge, client, pin });
  if (!proof) throw new Error(answer.reason === "cancelled" ? words.cancelled : words.unavailable);
  await host.reset(pin, proof);
}

export interface DeviceProofRequest {
  op: "join" | "approve";
  pairingId: string | null;
  guest?: boolean;
  leaseMs?: number;
}

export type DeviceProofOutcome =
  | { kind: "signed"; proof: OwnerSignature }
  | { kind: "engine"; message?: string; code?: string }
  | { kind: "needsPin" | "pinOnly" | "failed" };

/**
 * Proves the owner agrees to let a device in: asks the host for a challenge, then has it signed. A failure of either is "failed".
 * Where the owner allows the PIN only (`pinOnly`), nothing is asked of the host.
 */
export async function deviceOwnerProof(
  host: { issue(request: DeviceProofRequest): Promise<{ challenge: string; client: string; admit?: unknown }>; sign: OwnerSign; pinOnly?(): boolean },
  request: DeviceProofRequest,
  pin?: string,
): Promise<DeviceProofOutcome> {
  if (host.pinOnly?.()) return { kind: "pinOnly" };
  try {
    const { challenge, client, admit } = await host.issue(request);
    const { proof, answer } = await signOwnerChallenge(host.sign, {
      op: request.pairingId ? `approve:${request.pairingId}` : request.op,
      challenge,
      client,
      ...(admit ? { admit } : {}),
      ...(pin ? { pin } : {}),
    });
    if (proof) return { kind: "signed", proof };
    if (answer.reason === "engine") return { kind: "engine", message: answer.message, code: answer.code };
    return { kind: answer.reason === "needs_pin" ? "needsPin" : "failed" };
  } catch {
    return { kind: "failed" };
  }
}

/** Ties the owner's key to this device, through the platform's check where there is one (`sign`), else through the host. */
export async function bindOwnerKey({ sign, bind }: { sign: OwnerSign | null; bind(): Promise<unknown> }): Promise<boolean> {
  try {
    if (sign) return (await sign({ op: "bind", challenge: "", client: "" })).status === "bound";
    await bind();
    return true;
  } catch {
    return false;
  }
}
