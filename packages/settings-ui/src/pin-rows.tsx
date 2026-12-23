// The owner PIN as a settings row (set, change, and reset when the stored PIN was lost) and the card that takes the PIN
// for one protected setting. The host owns the commands, the error codes, the device check's name and every word.
import { useEffect, useRef, useState } from "react";
import { Button, Input } from "@rightkit/react-shell/react";
import { SettingRow, SettingsGroup } from "./primitives.js";

export interface PinRowsClassNames {
  group?: string;
  rows?: string;
  row?: string;
  stack?: string;
  control?: string;
  input?: string;
  sub?: string;
}

export interface PinSettingClient {
  /** The host's answer: `{ set: boolean, lost?: boolean }`. */
  status(): Promise<unknown>;
  set(pin: string, current?: string): Promise<unknown>;
  /** Replace a lost PIN, behind the host's own proof of the owner. */
  recover(pin: string): Promise<unknown>;
}

export interface PinSettingLabels {
  pinMismatch: string;
  pinLength: string;
  pinLost: string;
  stateUnknown: string;
  stateSet: string;
  stateNotSet: string;
  pinTitle: string;
  pinDesc: (state: string) => string;
  cancel: string;
  changePin: string;
  setPin: string;
  pinLostDesc: (via: string) => string;
  resetWith: (via: string) => string;
  newPin: string;
  confirmNewPin: string;
  currentPin: string;
  pinSaved: string;
}

export function PinSettingRow({ client, via, errorText, isLost, labels: s, classNames: c = {} }: {
  client: PinSettingClient;
  /** The name of the device check that proves the owner for a reset. */
  via: string;
  errorText: (error: unknown) => string;
  isLost: (error: unknown) => boolean;
  labels: PinSettingLabels;
  classNames?: PinRowsClassNames;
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
    if (next !== confirm) { setProblem(s.pinMismatch); return; }
    if (next.length < 4 || next.length > 64) { setProblem(s.pinLength); return; }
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
    if (next !== confirm) { setProblem(s.pinMismatch); return; }
    if (next.length < 4 || next.length > 64) { setProblem(s.pinLength); return; }
    const pin = next;
    clear();
    setBusy(true);
    setProblem(null);
    client.recover(pin)
      .then(() => { setSaved(true); setLost(false); setResetting(false); setIsSet(true); })
      .catch((e: unknown) => { setSaved(false); setProblem(errorText(e)); })
      .finally(() => setBusy(false));
  };
  const field = (label: string, value: string, set: (v: string) => void) => (
    <Input type="password" className={c.input} aria-label={label} placeholder={label} value={value}
      autoComplete="off" autoCorrect="off" autoCapitalize="off" spellCheck={false} maxLength={64}
      onChange={(e) => set(e.target.value)}
      onKeyDown={(e) => { if (e.key === "Enter" && !busy) (lost && resetting ? reset : submit)(); }} />
  );
  const state = lost ? s.pinLost : isSet === null ? s.stateUnknown : isSet ? s.stateSet : s.stateNotSet;
  return (
    <>
      <SettingRow className={c.row} label={s.pinTitle} description={s.pinDesc(state)}>
        <Button size="sm" variant="secondary" disabled={busy} onClick={() => { setOpen(!open); setSaved(false); setProblem(null); clear(); }}>
          {open ? s.cancel : isSet ? s.changePin : s.setPin}
        </Button>
      </SettingRow>
      {lost && (
        <SettingRow className={c.row} label={s.pinLost} description={s.pinLostDesc(via)}>
          <Button size="sm" variant="primary" disabled={busy} onClick={() => { setResetting(!resetting); setProblem(null); clear(); }}>
            {resetting ? s.cancel : s.resetWith(via)}
          </Button>
        </SettingRow>
      )}
      {lost && resetting && (
        <div className={c.stack}>
          <div className={c.control}>
            {field(s.newPin, next, setNext)}
            {field(s.confirmNewPin, confirm, setConfirm)}
            <Button size="sm" variant="primary" disabled={busy || next === ""} onClick={reset}>{s.resetWith(via)}</Button>
          </div>
        </div>
      )}
      {open && (
        <div className={c.stack}>
          <div className={c.control}>
            {isSet && field(s.currentPin, current, setCurrent)}
            {field(s.newPin, next, setNext)}
            {field(s.confirmNewPin, confirm, setConfirm)}
            <Button size="sm" variant="primary" disabled={busy || next === ""} onClick={submit}>{isSet ? s.changePin : s.setPin}</Button>
          </div>
        </div>
      )}
      {problem && <span className={c.sub} role="alert">{problem}</span>}
      {saved && <span className={c.sub} role="status">{s.pinSaved}</span>}
    </>
  );
}

export interface ProtectedAsk {
  key: string;
  value: unknown;
  problem: string | null;
}

/** Shown while the host asks for the PIN to change a protected setting. `subscribe` returns its own stop. */
export function ProtectedPinCard<A extends ProtectedAsk>({ subscribe, submit: send, errorText, gateNote, labels: s, classNames: c = {} }: {
  subscribe: (show: (ask: A | null) => void) => () => void;
  submit: (ask: A, pin: string) => Promise<unknown>;
  errorText: (error: unknown) => string;
  gateNote: () => string;
  labels: { confirmPinTitle: string; pinTitle: string; confirm: string; cancel: string };
  classNames?: PinRowsClassNames;
}) {
  const [ask, setAsk] = useState<A | null>(null);
  const [pin, setPin] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => subscribe((next) => { setAsk(next); setPin(""); }), []);
  const open = ask !== null;
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    box.current?.scrollIntoView({ block: "center" });
    box.current?.querySelector("input")?.focus();
  }, [open]);
  if (!ask) return null;
  const submit = () => {
    const typed = pin;
    setPin("");
    if (typed === "") return;
    setBusy(true);
    send(ask, typed)
      .catch((e: unknown) => setAsk({ ...ask, problem: errorText(e) }))
      .finally(() => setBusy(false));
  };
  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={s.confirmPinTitle}>
      <SettingRow className={c.row} label={s.pinTitle} description={ask.problem ?? gateNote()}>
        <div ref={box} className={c.stack}>
          <Input type="password" className={c.input} aria-label={s.pinTitle} autoComplete="off" value={pin} maxLength={64}
            onChange={(e) => setPin(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter") submit(); }} />
          <Button size="sm" variant="primary" disabled={busy || pin === ""} onClick={submit}>{s.confirm}</Button>
          <Button size="sm" variant="ghost" onClick={() => { setAsk(null); setPin(""); }}>{s.cancel}</Button>
        </div>
      </SettingRow>
    </SettingsGroup>
  );
}
