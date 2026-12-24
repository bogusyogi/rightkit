// The state of the owner PIN as a settings row (set, change, and reset when the stored PIN was lost), and of the card that
// takes the PIN for one protected setting. The host owns the commands, the error codes, the device check's name and every
// word; the page that draws these lives in the host.
import { useEffect, useState } from "react";
import { codedErrorText } from "./errors.js";
import { OWNER_CHECK_CODES } from "./owner-pin-logic.js";

const PIN_CODES = [
  ...OWNER_CHECK_CODES, "pin_lost", "approval_changed", "recovery_needs_proof", "recovery_unavailable", "recovery_challenge_unknown",
];

/** What a PIN or PIN-recovery failure says, without its code. */
export const pinErrorText = (error: unknown, fallback: string): string => codedErrorText(error, fallback, PIN_CODES);

export interface PinSettingClient {
  /** The host's answer: `{ set: boolean, lost?: boolean }`. */
  status(): Promise<unknown>;
  set(pin: string, current?: string): Promise<unknown>;
  /** Replace a lost PIN, behind the host's own proof of the owner. */
  recover(pin: string): Promise<unknown>;
}

export interface PinSettingWords {
  pinMismatch: string;
  pinLength: string;
}

export interface ProtectedAsk {
  key: string;
  value: unknown;
  problem: string | null;
}

/** The owner PIN row's state: whether a PIN is set, the fields typed, and the change or reset in progress. */
export function usePinSetting({ client, isLost, errorText, words }: {
  client: PinSettingClient;
  isLost: (error: unknown) => boolean;
  errorText: (error: unknown) => string;
  words: PinSettingWords;
}) {
  const [isSet, setIsSet] = useState<boolean | null>(null);
  const [open, setOpen] = useState(false);
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [confirm, setConfirm] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState(false);
  const [lost, setLost] = useState(false);
  const [resetting, setResetting] = useState(false);

  const load = () => {
    client.status()
      .then((r) => {
        const status = r as { set?: unknown; lost?: unknown } | null;
        setIsSet(Boolean(status?.set));
        setLost(status?.lost === true);
      })
      .catch((e: unknown) => { setIsSet(null); setLost(isLost(e)); setProblem(errorText(e)); });
  };
  useEffect(load, []);

  const clear = () => { setCurrent(""); setNext(""); setConfirm(""); };
  const submit = () => {
    if (next !== confirm) { setProblem(words.pinMismatch); return; }
    if (next.length < 4 || next.length > 64) { setProblem(words.pinLength); return; }
    const pin = next;
    const cur = current;
    clear();
    setBusy(true);
    setProblem(null);
    client.set(pin, isSet ? cur : undefined)
      .then(() => { setSaved(true); setOpen(false); setIsSet(true); })
      .catch((e: unknown) => { setSaved(false); setLost(isLost(e)); setProblem(errorText(e)); })
      .finally(() => setBusy(false));
  };
  const reset = () => {
    if (next !== confirm) { setProblem(words.pinMismatch); return; }
    if (next.length < 4 || next.length > 64) { setProblem(words.pinLength); return; }
    const pin = next;
    clear();
    setBusy(true);
    setProblem(null);
    client.recover(pin)
      .then(() => { setSaved(true); setLost(false); setResetting(false); setIsSet(true); })
      .catch((e: unknown) => { setSaved(false); setProblem(errorText(e)); })
      .finally(() => setBusy(false));
  };
  const toggleOpen = () => { setOpen(!open); setSaved(false); setProblem(null); clear(); };
  const toggleResetting = () => { setResetting(!resetting); setProblem(null); clear(); };
  /** The Enter key in a PIN field: send the form that is showing. */
  const enter = () => { if (!busy) (lost && resetting ? reset : submit)(); };

  return {
    isSet, open, current, setCurrent, next, setNext, confirm, setConfirm,
    problem, saved, busy, lost, resetting, submit, reset, toggleOpen, toggleResetting, enter,
  };
}

/** The card that takes the PIN for one protected setting: shown while the host asks, and the typed PIN goes back through `submit`. */
export function useProtectedPinAsk<A extends ProtectedAsk>({ subscribe, submit: send, errorText }: {
  /** Subscribes to the host's asks; returns the stop. */
  subscribe: (show: (ask: A | null) => void) => () => void;
  submit: (ask: A, pin: string) => Promise<unknown>;
  errorText: (error: unknown) => string;
}) {
  const [ask, setAsk] = useState<A | null>(null);
  const [pin, setPin] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => subscribe((next) => { setAsk(next); setPin(""); }), []);
  const submit = () => {
    const typed = pin;
    setPin("");
    if (typed === "" || ask === null) return;
    setBusy(true);
    send(ask, typed)
      .catch((e: unknown) => setAsk({ ...ask, problem: errorText(e) }))
      .finally(() => setBusy(false));
  };
  const close = () => { setAsk(null); setPin(""); };
  return { ask, pin, setPin, busy, submit, close };
}
