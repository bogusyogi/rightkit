import { useEffect, useState } from "react";
import { Button, Input } from "@rightkit/react-shell/react";
import { SettingRow, SettingsGroup } from "./primitives.js";

export interface OwnerPinLabels {
  /** The name of the device check when the host passes no `via`. */
  defaultVia: string;
  confirmWith: (via: string) => string;
  waitingOn: (via: string) => string;
  usePinInstead: string;
  didNotConfirm: (via: string) => string;
  onlyVia: (problem: string, via: string) => string;
  useVia: (via: string) => string;
  pinNotSet: (problem: string, via: string, offer: string) => string;
  orSetPinNow: string;
  newPin: string;
  setPin: string;
  setAPin: string;
  confirmWithPin: string;
  pinPrompt: string;
  pinLabel: string;
  confirm: string;
  cancel: string;
}

export interface OwnerPinClassNames {
  group?: string;
  rows?: string;
  row?: string;
  stack?: string;
  input?: string;
}

export interface OwnerPinCardProps {
  title: string;
  via?: string;
  note?: string;
  busy: boolean;
  waiting?: boolean;
  problem: string | null;
  pinSet?: boolean | null;
  onRetry?: () => void;
  onSetPin?: (pin: string) => void;
  onSubmit: (pin: string) => void;
  onCancel: () => void;
  /** Whether a typed PIN is accepted at all. The host's own rule; asked once on mount. */
  pinOffered: () => Promise<boolean>;
  labels: OwnerPinLabels;
  classNames?: OwnerPinClassNames;
}

/** The card that asks the owner to confirm an action, with the device check or a PIN. */
export function OwnerPinCard({ title, busy, problem, waiting, via: viaOption, note, pinSet, onRetry, onSetPin, onSubmit, onCancel, pinOffered, labels: s, classNames: c = {} }: OwnerPinCardProps) {
  const via = viaOption ?? s.defaultVia;
  const [pin, setPin] = useState("");
  const [settingPin, setSettingPin] = useState(false);
  const [offered, setOffered] = useState(true);
  useEffect(() => {
    let live = true;
    void pinOffered().then((yes) => { if (live) setOffered(yes); });
    return () => { live = false; };
  }, []);
  const submit = () => {
    const typed = pin;
    setPin("");
    if (typed !== "") onSubmit(typed);
  };
  if (waiting) {
    return (
      <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={s.confirmWith(via)}>
        <SettingRow className={c.row} label={title} description={s.waitingOn(via)}>
          <Button size="sm" variant="ghost" onClick={onCancel}>{s.usePinInstead}</Button>
        </SettingRow>
      </SettingsGroup>
    );
  }
  if (!offered) {
    return (
      <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={s.confirmWith(via)}>
        <SettingRow className={c.row} label={title}
          description={`${s.onlyVia(problem ?? s.didNotConfirm(via), via)}${note ? ` ${note}` : ""}`}>
          <div className={c.stack}>
            {onRetry && <Button size="sm" variant="primary" disabled={busy} onClick={() => onRetry()}>{s.useVia(via)}</Button>}
            <Button size="sm" variant="ghost" onClick={() => { setPin(""); onCancel(); }}>{s.cancel}</Button>
          </div>
        </SettingRow>
      </SettingsGroup>
    );
  }
  if (pinSet === false) {
    const choose = () => {
      const typed = pin;
      setPin("");
      if (typed !== "") onSetPin?.(typed);
    };
    return (
      <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={s.confirmWith(via)}>
        <SettingRow className={c.row} label={title}
          description={`${s.pinNotSet(problem ?? s.didNotConfirm(via), via, onSetPin ? s.orSetPinNow : "")}${note ? ` ${note}` : ""}`}>
          <div className={c.stack}>
            {settingPin && (
              <>
                <Input type="password" className={c.input} aria-label={s.newPin} autoComplete="new-password" value={pin} maxLength={64}
                  onChange={(e) => setPin(e.target.value)}
                  onKeyDown={(e) => { if (e.key === "Enter") choose(); }} />
                <Button size="sm" variant="primary" disabled={busy || pin === ""} onClick={choose}>{s.setPin}</Button>
              </>
            )}
            {!settingPin && <Button size="sm" variant="primary" disabled={busy} onClick={() => onRetry?.()}>{s.useVia(via)}</Button>}
            {!settingPin && onSetPin && <Button size="sm" variant="secondary" disabled={busy} onClick={() => setSettingPin(true)}>{s.setAPin}</Button>}
            <Button size="sm" variant="ghost" onClick={() => { setPin(""); setSettingPin(false); onCancel(); }}>{s.cancel}</Button>
          </div>
        </SettingRow>
      </SettingsGroup>
    );
  }
  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={s.confirmWithPin}>
      <SettingRow className={c.row} label={title}
        description={problem ?? `${s.pinPrompt}${note ? ` ${note}` : ""}`}>
        <div className={c.stack}>
          <Input type="password" className={c.input} aria-label={s.pinLabel} autoComplete="off" value={pin} maxLength={64}
            onChange={(e) => setPin(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter") submit(); }} />
          <Button size="sm" variant="primary" disabled={busy || pin === ""} onClick={submit}>{s.confirm}</Button>
          <Button size="sm" variant="ghost" onClick={() => { setPin(""); onCancel(); }}>{s.cancel}</Button>
        </div>
      </SettingRow>
    </SettingsGroup>
  );
}
