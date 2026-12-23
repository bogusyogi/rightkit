// The box of saved logins and payment cards: its switches, spending caps, the saved entries, and the forms that add one.
// Saving takes the owner PIN and goes to the host, which shows its own dialogs for the secret values; nothing secret is
// typed here. The host owns the commands, the setting keys, the error codes and every word.
import { useCallback, useEffect, useState, type ReactNode } from "react";
import { Button, Input, Textarea, Toggle } from "@rightkit/react-shell/react";
import { SettingRow, SettingsGroup } from "./primitives.js";
import { SettingsItem } from "./search.js";
import { SwitchRow, listInShapeOf, type SetSetting, type SettingValues } from "./rows.js";

export interface SecureItem {
  id: string;
  kind: "login" | "card";
  label: string;
  host?: string;
  totp?: boolean;
  hosts?: string[];
  last4?: string;
  maxCents?: number;
  autoCents?: number;
  monthCents?: number;
}

export interface SecureList {
  items: SecureItem[];
  month?: string;
  spentCents?: Record<string, number>;
}

export interface SecureBoxClient {
  list(): Promise<SecureList>;
  remove(id: string): Promise<unknown>;
  saveLogin(label: string, host: string, pin: string, withTotp: boolean): Promise<unknown>;
  setTotp(id: string, host: string, pin: string): Promise<unknown>;
  saveCard(card: { label: string; hosts: string[]; zip: string; maxCents: number; autoCents: number; monthCents: number }, pin: string): Promise<unknown>;
}

export interface SecureBoxKeys {
  /** The switch that everything here depends on. */
  tools: string;
  logins: string;
  payments: string;
  managers: string;
  autoCap: string;
  monthCap: string;
  spot: string;
}

export interface SecureBoxLabels {
  addCardTitle: string;
  addLogin: string;
  addLoginTitle: string;
  addOneTimeAria: (label: string) => string;
  addOneTimeCode: string;
  addOneTimeTitle: (label: string) => string;
  addToBox: string;
  addToBoxNote: string;
  addVirtualCard: string;
  alsoOneTime: string;
  autoAboveMax: string;
  autoCapLabel: string;
  autoCapNote: string;
  autoHeld: (amount: string) => string;
  cancel: string;
  capInvalid: string;
  cardEnding: (last4: string) => string;
  cardHint: (caps: string) => string;
  cardLabelPlaceholder: string;
  cardNeedsLabel: string;
  cardSaved: string;
  continueCard: string;
  continueLogin: string;
  continueOneTime: string;
  didNotWork: string;
  fieldAuto: string;
  fieldLabel: string;
  fieldMax: string;
  fieldMonth: string;
  fieldShops: string;
  fieldSite: string;
  fieldZip: string;
  globalCaps: (auto: string, month: string) => string;
  globalCapsAbove: string;
  groupTitle: string;
  heldToCap: string;
  heldWarning: string;
  kindCard: string;
  kindLogin: string;
  limitsInvalid: string;
  loginFor: (host: string) => string;
  loginHint: string;
  loginLabelPlaceholder: string;
  loginNeedsLabel: string;
  loginSaved: string;
  loginsSwitch: string;
  loginsSwitchNote: string;
  managersLabel: string;
  managersNote: string;
  monthCapLabel: string;
  monthCapNote: string;
  monthHeld: (amount: string) => string;
  noAmount: string;
  noQuestion: (amount: string) => string;
  nothingSaved: string;
  oneTimeCodeSaved: string;
  oneTimeCodeTag: string;
  oneTimeHint: string;
  onlyVirtual: string;
  paymentsSwitch: string;
  paymentsSwitchNote: string;
  perMonth: (amount: string) => string;
  pinTitle: string;
  refuseCard: string;
  remove: string;
  removeAria: (kind: string, label: string) => string;
  removed: (label: string) => string;
  replaceOneTimeAria: (label: string) => string;
  replaceOneTimeCode: string;
  replaceOneTimeTitle: (label: string) => string;
  save: string;
  savedLogins: string;
  savedLoginsNote: string;
  shops: (hosts: string) => string;
  shopsPlaceholder: string;
  sitePlaceholder: string;
  spotSwitch: string;
  spotSwitchNote: string;
  typePin: string;
  unknownSite: string;
  upTo: (amount: string) => string;
  usedThisMonth: (used: string, left: string) => string;
  virtualToggle: string;
  zipInvalid: string;
}

export interface SecureBoxClassNames {
  group?: string;
  rows?: string;
  row?: string;
  stack?: string;
  control?: string;
  text?: string;
  sub?: string;
  input?: string;
}

const dollars = (t: SecureBoxLabels, cents: number | undefined): string =>
  cents === undefined ? t.noAmount : `$${Math.floor(cents / 100)}.${String(cents % 100).padStart(2, "0")}`;

const toCents = (text: string): number | null => {
  const amount = text.trim().replace(/^\$/, "");
  if (!/^\d{1,7}(\.\d{1,2})?$/.test(amount)) return null;
  return Math.round(Number(amount) * 100);
};

type Caps = {
  capAutoCents?: number; capMonthCents?: number;
  unknownCents?: Record<string, number>;
};
type CardExtra = { spentCents?: number; held?: number };

const asLines = (v: unknown): string[] => {
  if (Array.isArray(v)) return v.map(String);
  if (typeof v === "string" && v.trim() !== "") {
    try {
      const parsed: unknown = JSON.parse(v);
      if (Array.isArray(parsed)) return parsed.map(String);
    } catch {
      return v.split("\n").map((l) => l.trim()).filter((l) => l !== "");
    }
  }
  return [];
};

function CapRow({ s, set, k, label, note, disabled, labels: t, c }: {
  s: SettingValues; set: SetSetting; k: string; label: string; note: string; disabled: boolean; labels: SecureBoxLabels; c: SecureBoxClassNames;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  if (!(k in s)) return null;
  const current = typeof s[k] === "number" ? dollars(t, s[k] as number) : "";
  const save = () => {
    const cents = toCents(draft ?? "");
    if (cents === null || cents <= 0) { setProblem(t.capInvalid); return; }
    setProblem(null);
    setDraft(null);
    set(k, cents);
  };
  return (
    <SettingRow className={c.row} label={label} description={note}>
      <div className={c.control}>
        <Input className={c.input} aria-label={label} value={draft ?? current} disabled={disabled}
          autoComplete="off" spellCheck={false} onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter") save(); }} />
        <Button size="sm" variant="secondary" disabled={disabled || draft === null || draft === current} onClick={save}>{t.save}</Button>
        {problem && <span className={c.sub} role="alert">{problem}</span>}
      </div>
    </SettingRow>
  );
}

function ManagersRow({ s, set, k, disabled, labels: t, c }: { s: SettingValues; set: SetSetting; k: string; disabled: boolean; labels: SecureBoxLabels; c: SecureBoxClassNames }) {
  const [draft, setDraft] = useState<string | null>(null);
  if (!(k in s)) return null;
  const published = s[k];
  const list = asLines(published);
  const commit = () => {
    const next = (draft ?? "").split("\n").map((l) => l.trim()).filter((l) => l !== "");
    setDraft(null);
    if (draft === null || next.join("\n") === list.join("\n")) return;
    set(k, listInShapeOf(published, next));
  };
  return (
    <SettingRow className={c.row} label={t.managersLabel}
      description={t.managersNote}>
      <Textarea unstyled className={c.input} aria-label={t.managersLabel} rows={Math.min(6, Math.max(2, list.length + 1))}
        spellCheck={false} disabled={disabled}
        value={draft ?? list.join("\n")}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={commit} />
    </SettingRow>
  );
}

function Field({ label, value, onChange, placeholder, type = "text", max, className }: {
  label: string; value: string; onChange: (v: string) => void; placeholder?: string; type?: string; max?: number; className?: string;
}) {
  return (
    <Input type={type} className={className} aria-label={label} placeholder={placeholder ?? label} value={value}
      autoComplete="off" autoCorrect="off" autoCapitalize="off" spellCheck={false} maxLength={max}
      onChange={(e) => onChange(e.target.value)} />
  );
}

type Mode = null | "login" | "card" | "totp";

const held = (item: SecureItem, caps: Caps | undefined): boolean =>
  ((item as SecureItem & CardExtra).held ?? 0) > 0 || (caps?.unknownCents?.[item.id] ?? 0) > 0;

function itemLine(t: SecureBoxLabels, item: SecureItem, spent: number | undefined, caps: Caps | undefined): string {
  if (item.kind === "login") return `${t.loginFor(item.host ?? t.unknownSite)}${item.totp ? ` · ${t.oneTimeCodeTag}` : ""}`;
  const auto = item.autoCents === undefined ? undefined : Math.min(item.autoCents, caps?.capAutoCents ?? item.autoCents);
  const month = item.monthCents === undefined ? undefined : Math.min(item.monthCents, caps?.capMonthCents ?? item.monthCents);
  const parts = [t.cardEnding(item.last4 ?? "????"), t.shops((item.hosts ?? []).join(", ")),
    t.upTo(dollars(t, item.maxCents)),
    `${t.noQuestion(dollars(t, auto))}${auto !== item.autoCents ? ` (${t.heldToCap})` : ""}`,
    `${t.perMonth(dollars(t, month))}${month !== item.monthCents ? ` (${t.heldToCap})` : ""}`];
  const used = (item as SecureItem & CardExtra).spentCents ?? spent;
  if (used !== undefined) parts.push(t.usedThisMonth(dollars(t, used), dollars(t, Math.max(0, (month ?? 0) - used))));
  return parts.join(" · ");
}

export function SecureBoxGroup({ s, set, keys, client, errorText: message, labels: t, classNames: c = {} }: {
  s: SettingValues;
  set: SetSetting;
  keys: SecureBoxKeys;
  client: SecureBoxClient;
  /** The text of a rejected command, without the host's error code. */
  errorText: (fallback: string, error: unknown) => string;
  labels: SecureBoxLabels;
  classNames?: SecureBoxClassNames;
}) {
  const published = [keys.logins, keys.payments, keys.managers, keys.autoCap, keys.monthCap, keys.spot].some((k) => k in s);
  const [data, setData] = useState<SecureList | null>(null);
  const [mode, setMode] = useState<Mode>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [label, setLabel] = useState("");
  const [host, setHost] = useState("");
  const [zip, setZip] = useState("");
  const [maxD, setMaxD] = useState("");
  const [autoD, setAutoD] = useState("0");
  const [monthD, setMonthD] = useState("");
  const [virtual, setVirtual] = useState(false);
  const [withTotp, setWithTotp] = useState(false);
  const [target, setTarget] = useState<SecureItem | null>(null);
  const [pin, setPin] = useState("");

  const load = useCallback(() => {
    client.list().then((r) => { setData(r); setProblem(null); }).catch((e: unknown) => setProblem(message(t.didNotWork, e)));
  }, [t]);
  useEffect(() => { if (published) load(); }, [published, load]);

  if (!published) return null;
  const toolsOn = Boolean(s[keys.tools]);

  const reset = () => {
    setMode(null); setLabel(""); setHost(""); setZip(""); setMaxD(""); setAutoD("0"); setMonthD(""); setVirtual(false); setWithTotp(false); setTarget(null); setPin("");
  };
  const open = (next: Mode, item: SecureItem | null = null) => { reset(); setMode(next); setTarget(item); setProblem(null); setStatus(null); };

  const finish = (saved: { cancelled?: true } | unknown) => {
    if ((saved as { cancelled?: boolean } | null)?.cancelled) { setStatus(t.nothingSaved); return; }
    setStatus(mode === "login" ? t.loginSaved : mode === "totp" ? t.oneTimeCodeSaved : t.cardSaved);
    reset();
    load();
  };
  const fail = (e: unknown) => setProblem(message(t.didNotWork, e));

  const saveLogin = () => {
    if (label.trim() === "" || host.trim() === "") { setProblem(t.loginNeedsLabel); return; }
    if (pin === "") { setProblem(t.typePin); return; }
    const typed = pin;
    setPin("");
    setBusy(true); setProblem(null); setStatus(null);
    client.saveLogin(label.trim(), host.trim(), typed, withTotp).then(finish).catch(fail).finally(() => setBusy(false));
  };
  const saveTotp = () => {
    if (!target) return;
    if (pin === "") { setProblem(t.typePin); return; }
    const typed = pin;
    setPin("");
    setBusy(true); setProblem(null); setStatus(null);
    client.setTotp(target.id, target.host ?? "", typed).then(finish).catch(fail).finally(() => setBusy(false));
  };
  const saveCard = () => {
    const max = toCents(maxD), auto = toCents(autoD), month = toCents(monthD);
    const hosts = host.split(/[\s,]+/).map((h) => h.trim()).filter((h) => h !== "");
    if (label.trim() === "" || hosts.length === 0) { setProblem(t.cardNeedsLabel); return; }
    if (!virtual) { setProblem(t.onlyVirtual); return; }
    if (max === null || max <= 0 || auto === null || month === null || month <= 0) { setProblem(t.limitsInvalid); return; }
    if (auto > max) { setProblem(t.autoAboveMax); return; }
    if (!/^\d{5}(-?\d{4})?$/.test(zip.trim())) { setProblem(t.zipInvalid); return; }
    if (pin === "") { setProblem(t.typePin); return; }
    const typed = pin;
    setPin("");
    setBusy(true); setProblem(null); setStatus(null);
    client.saveCard({ label: label.trim(), hosts, zip: zip.trim(), maxCents: max, autoCents: auto, monthCents: month }, typed)
      .then(finish).catch(fail).finally(() => setBusy(false));
  };
  const remove = (item: SecureItem) => {
    setBusy(true); setProblem(null); setStatus(null);
    client.remove(item.id)
      .then(() => { setStatus(t.removed(item.label)); load(); })
      .catch(fail)
      .finally(() => setBusy(false));
  };

  const items = data?.items ?? [];
  const caps = data as (SecureList & Caps) | null;
  const capsLine = caps?.capAutoCents !== undefined && caps?.capMonthCents !== undefined
    ? t.globalCaps(dollars(t, caps.capAutoCents), dollars(t, caps.capMonthCents))
    : t.globalCapsAbove;
  const auto = toCents(autoD), monthCents = toCents(monthD);
  const heldNotes = [
    caps?.capAutoCents !== undefined && auto !== null && auto > caps.capAutoCents ? t.autoHeld(dollars(t, caps.capAutoCents)) : null,
    caps?.capMonthCents !== undefined && monthCents !== null && monthCents > caps.capMonthCents ? t.monthHeld(dollars(t, caps.capMonthCents)) : null,
  ].filter((n): n is string => n !== null).join(" ");
  const form = (title: string, fields: ReactNode, submit: () => void, cta: string, hint: string) => (
    <div className={c.stack} role="group" aria-label={title}>
      <span className={c.sub}>{hint}</span>
      <div className={c.control}>{fields}</div>
      <div className={c.control}>
        <Field className={c.input} label={t.pinTitle} type="password" value={pin} onChange={setPin} max={64} />
        <Button size="sm" variant="primary" disabled={busy} onClick={submit}>{cta}</Button>
        <Button size="sm" variant="ghost" disabled={busy} onClick={reset}>{t.cancel}</Button>
      </div>
    </div>
  );

  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.groupTitle}>
      <SwitchRow classNames={c} s={s} set={set} k={keys.logins} label={t.loginsSwitch} disabled={!toolsOn}
        note={t.loginsSwitchNote} />
      <ManagersRow labels={t} c={c} s={s} set={set} k={keys.managers} disabled={!toolsOn || !Boolean(s[keys.logins])} />
      <SwitchRow classNames={c} s={s} set={set} k={keys.payments} label={t.paymentsSwitch} disabled={!toolsOn}
        note={t.paymentsSwitchNote} />
      <CapRow labels={t} c={c} s={s} set={set} k={keys.autoCap} disabled={!toolsOn} label={t.autoCapLabel}
        note={t.autoCapNote} />
      <CapRow labels={t} c={c} s={s} set={set} k={keys.monthCap} disabled={!toolsOn} label={t.monthCapLabel}
        note={t.monthCapNote} />
      <SwitchRow classNames={c} s={s} set={set} k={keys.spot} label={t.spotSwitch} disabled={!toolsOn}
        note={t.spotSwitchNote} />
      {items.length === 0 && (
        <SettingRow className={c.row} label={t.savedLogins}
          description={t.savedLoginsNote} />
      )}
      {items.map((item) => (
        <SettingsItem key={item.id} text={`${item.label} ${itemLine(t, item, undefined, caps ?? undefined)}`} className={c.row}>
          <div className={c.text}>
            <span>{item.label}</span>
            <span className={c.sub}>{itemLine(t, item, item.kind === "card" ? data?.spentCents?.[item.id] : undefined, caps ?? undefined)}</span>
            {item.kind === "card" && held(item, caps ?? undefined) && (
              <span className={c.sub} role="status">{t.heldWarning}</span>
            )}
          </div>
          <div className={c.control}>
            {item.kind === "login" && (
              <Button size="sm" variant="ghost" disabled={busy}
                aria-label={item.totp ? t.replaceOneTimeAria(item.label) : t.addOneTimeAria(item.label)}
                onClick={() => open("totp", item)}>{item.totp ? t.replaceOneTimeCode : t.addOneTimeCode}</Button>
            )}
            <Button size="sm" variant="ghost" disabled={busy}
              aria-label={t.removeAria(item.kind === "login" ? t.kindLogin : t.kindCard, item.label)}
              onClick={() => remove(item)}>{t.remove}</Button>
          </div>
        </SettingsItem>
      ))}
      <SettingRow className={c.row} label={t.addToBox}
        description={t.addToBoxNote}>
        <div className={c.control}>
          <Button size="sm" variant="secondary" disabled={busy} onClick={() => open("login")}>{t.addLogin}</Button>
          <Button size="sm" variant="secondary" disabled={busy} onClick={() => open("card")}>{t.addVirtualCard}</Button>
        </div>
      </SettingRow>
      {mode === "login" && form(t.addLoginTitle,
        <>
          <Field className={c.input} label={t.fieldLabel} placeholder={t.loginLabelPlaceholder} value={label} onChange={setLabel} max={64} />
          <Field className={c.input} label={t.fieldSite} placeholder={t.sitePlaceholder} value={host} onChange={setHost} />
          <Toggle checked={withTotp} onChange={setWithTotp} label={t.alsoOneTime} />
        </>,
        saveLogin, t.continueLogin,
        t.loginHint)}
      {mode === "totp" && target && form(target.totp ? t.replaceOneTimeTitle(target.label) : t.addOneTimeTitle(target.label),
        <></>,
        saveTotp, t.continueOneTime,
        t.oneTimeHint)}
      {mode === "card" && form(t.addCardTitle,
        <>
          <Field className={c.input} label={t.fieldLabel} placeholder={t.cardLabelPlaceholder} value={label} onChange={setLabel} max={64} />
          <Field className={c.input} label={t.fieldShops} placeholder={t.shopsPlaceholder} value={host} onChange={setHost} />
          <Field className={c.input} label={t.fieldZip} value={zip} onChange={setZip} max={10} />
          <Field className={c.input} label={t.fieldMax} value={maxD} onChange={setMaxD} />
          <Field className={c.input} label={t.fieldAuto} value={autoD} onChange={setAutoD} />
          <Field className={c.input} label={t.fieldMonth} value={monthD} onChange={setMonthD} />
          <Toggle checked={virtual} onChange={setVirtual} label={t.virtualToggle} />
        </>,
        saveCard, t.continueCard,
        `${t.cardHint(capsLine)}${heldNotes ? ` ${heldNotes}` : ""}`)}
      {mode === "card" && !virtual && (
        <span className={c.sub} role="alert">{t.refuseCard}</span>
      )}
      {problem && <span className={c.sub} role="alert">{problem}</span>}
      {status && <span className={c.sub} role="status">{status}</span>}
    </SettingsGroup>
  );
}
