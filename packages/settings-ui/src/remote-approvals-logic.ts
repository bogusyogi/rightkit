// The requests remote tools are waiting on: approve with the owner PIN, or deny. An "unlock" scope goes to its own
// decision command and needs a PIN to have been set. The host owns the commands, the polling clock and every word.
import { useCallback, useEffect, useRef, useState } from "react";
import { codedError, errText } from "./errors.js";
import { OWNER_CHECK_CODES } from "./owner-pin-logic.js";

export interface RemoteApproval {
  id: string;
  kind: string;
  scope: string;
  origin: string;
  bind: string;
  summary: string;
  client?: string;
  state: string;
  created: number;
  decided: number;
  lastUsed: number;
}

export interface RemoteApprovalsClient {
  /** The host's answer: `{ items: RemoteApproval[] }`. */
  pending(): Promise<unknown>;
  decide(approval: RemoteApproval, approve: boolean, pin?: string): Promise<unknown>;
  decideUnlock(approval: RemoteApproval, approve: boolean, pin?: string): Promise<unknown>;
  /** The host's answer: `{ set: boolean }`. */
  pinStatus(): Promise<unknown>;
  /** Run `load` again and again until the returned stop is called. */
  poll(load: () => void): () => void;
}

export function pendingApprovals(answer: unknown, shapeError: string): RemoteApproval[] {
  const list = (answer as { items?: unknown } | null)?.items;
  if (!Array.isArray(list)) throw new Error(shapeError);
  return (list as RemoteApproval[]).filter((a) => a && typeof a.id === "string");
}

export function unlockErrorText(error: unknown, noPinSetError: string): string {
  const text = errText(error);
  const coded = codedError(text, [...OWNER_CHECK_CODES, "approval_changed"]);
  if (!coded) return text;
  return coded.code === "pin_not_set" ? noPinSetError : coded.message;
}

export const isUnlock = (a: RemoteApproval): boolean => a.scope === "unlock";

/** The PIN a decision command takes: what was typed on an approval, nothing on a denial. */
export const decisionPin = (approve: boolean, pin?: string): string | null => (approve ? (pin ?? "") : null);

export type ApprovalKind = "unlockChat" | "terminalSession" | "peerRunStanding" | "openAppStanding" | "formFillStanding";

/** Which request the host has words for; `null` shows the scope as it is. */
export function approvalKind(a: RemoteApproval): ApprovalKind | null {
  if (a.kind !== "session") return null;
  if (a.scope === "unlock") return "unlockChat";
  if (a.scope === "terminal") return "terminalSession";
  if (a.scope.startsWith("launch:peer-run:")) return "peerRunStanding";
  if (a.scope.startsWith("launch:")) return "openAppStanding";
  if (a.scope.startsWith("fill:")) return "formFillStanding";
  return null;
}

/** Keep `client` the same object between renders. A PIN is cleared as soon as it is sent. */
export function useRemoteApprovals(client: RemoteApprovalsClient, words: { shapeError: string; noPinSetError: string }) {
  const wordsRef = useRef(words);
  wordsRef.current = words;

  const [items, setItems] = useState<RemoteApproval[]>([]);
  // Kept apart: the list is read again after every decision, and a good read must not remove "wrong PIN".
  const [readError, setReadError] = useState<string | null>(null);
  const [decisionError, setDecisionError] = useState<{ id: string; text: string } | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const load = useCallback(() => {
    client
      .pending()
      .then((answer) => {
        const next = pendingApprovals(answer, wordsRef.current.shapeError);
        setItems(next);
        setReadError(null);
        setDecisionError((error) => (error && next.some((a) => a.id === error.id) ? error : null));
      })
      .catch((e: unknown) => {
        setItems([]);
        setReadError(errText(e));
      });
  }, [client]);

  useEffect(() => {
    load();
    return client.poll(load);
  }, [client, load]);

  const [pins, setPins] = useState<Record<string, string>>({});
  const [pinSet, setPinSet] = useState<boolean | null>(null);

  useEffect(() => {
    if (!items.some(isUnlock)) return;
    client.pinStatus()
      .then((r) => setPinSet(Boolean((r as { set?: unknown } | null)?.set)))
      .catch(() => setPinSet(null));
  }, [client, items]);

  const setPin = (id: string, pin: string) => setPins((p) => ({ ...p, [id]: pin }));

  const decide = (a: RemoteApproval, approve: boolean, pin?: string) => {
    setBusy(a.id);
    setDecisionError(null);
    setPin(a.id, "");
    (isUnlock(a) ? client.decideUnlock(a, approve, pin) : client.decide(a, approve, pin))
      .catch((e: unknown) => { setDecisionError({ id: a.id, text: unlockErrorText(e, wordsRef.current.noPinSetError) }); })
      .finally(() => {
        setBusy(null);
        load();
      });
  };

  /** A decision can be sent: no other one is on its way. */
  const canDecide = busy === null;
  const canApprove = (a: RemoteApproval): boolean => canDecide && (pins[a.id] ?? "") !== "";
  /** Approves with the typed PIN; does nothing until there is one. */
  const approve = (a: RemoteApproval) => {
    if (canApprove(a)) decide(a, true, pins[a.id]);
  };
  /** An unlock cannot be approved where no PIN was ever set. */
  const lacksPin = (a: RemoteApproval): boolean => isUnlock(a) && pinSet === false;

  return { items, error: readError ?? decisionError?.text ?? null, busy, pins, setPin, pinSet, load, decide, canDecide, canApprove, approve, lacksPin };
}
