// The state of the box of saved logins and payment cards: what is loaded, the form being filled, what is being saved,
// the caps as typed and saved, and the spending figures of each card. Saving takes the owner PIN and goes to the host,
// which shows its own dialogs for the secret values; nothing secret is held here. The host owns the commands, the
// setting keys, the error codes and every word; the page that draws the box lives in the host.
import { useCallback, useEffect, useState } from "react";
import { listInShapeOf, type SetSetting, type SettingValues } from "./rows-logic.js";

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

/** What a save answers: the stored item, or that the owner closed the host's dialog. */
export type SecureSaved = SecureItem | { cancelled: true };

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

export type SecureMode = null | "login" | "card" | "totp";

export type Caps = {
  capAutoCents?: number; capMonthCents?: number;
  unknownCents?: Record<string, number>;
};
export type CardExtra = { spentCents?: number; held?: number };

/** The cents of a typed amount, or null when it is not an amount. */
export const toCents = (text: string): number | null => {
  const amount = text.trim().replace(/^\$/, "");
  if (!/^\d{1,7}(\.\d{1,2})?$/.test(amount)) return null;
  return Math.round(Number(amount) * 100);
};

export const dollars = (t: Pick<SecureBoxLabels, "noAmount">, cents: number | undefined): string =>
  cents === undefined ? t.noAmount : `$${Math.floor(cents / 100)}.${String(cents % 100).padStart(2, "0")}`;

/** A list the host publishes as an array, or as the JSON text of one, or as one entry per line. */
export const asLines = (v: unknown): string[] => {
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

/** Whether a card is held: money held on it, or on an unknown merchant under its id. */
export const held = (item: SecureItem, caps: Caps | undefined): boolean =>
  ((item as SecureItem & CardExtra).held ?? 0) > 0 || (caps?.unknownCents?.[item.id] ?? 0) > 0;

/** The line under a saved login or card: its site, or its limits and what is used this month. */
export function itemLine(t: SecureBoxLabels, item: SecureItem, spent: number | undefined, caps: Caps | undefined): string {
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

/** The global caps as the card hint states them. */
export const capsLine = (t: SecureBoxLabels, caps: Caps | null): string =>
  caps?.capAutoCents !== undefined && caps?.capMonthCents !== undefined
    ? t.globalCaps(dollars(t, caps.capAutoCents), dollars(t, caps.capMonthCents))
    : t.globalCapsAbove;

/** The notes for a card's amounts that the global caps hold back. */
export const heldNotes = (t: SecureBoxLabels, caps: Caps | null, auto: number | null, monthCents: number | null): string =>
  [
    caps?.capAutoCents !== undefined && auto !== null && auto > caps.capAutoCents ? t.autoHeld(dollars(t, caps.capAutoCents)) : null,
    caps?.capMonthCents !== undefined && monthCents !== null && monthCents > caps.capMonthCents ? t.monthHeld(dollars(t, caps.capMonthCents)) : null,
  ].filter((n): n is string => n !== null).join(" ");

/** The draft of one spending cap: the text typed, the problem with it, and the save that writes whole cents. */
export function useCapDraft(s: SettingValues, set: SetSetting, k: string, t: Pick<SecureBoxLabels, "capInvalid" | "noAmount">) {
  const [draft, setDraft] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const save = () => {
    const cents = toCents(draft ?? "");
    if (cents === null || cents <= 0) { setProblem(t.capInvalid); return; }
    setProblem(null);
    setDraft(null);
    set(k, cents);
  };
  const current = typeof s[k] === "number" ? (s[k] as number) : undefined;
  const shownText = current !== undefined ? dollars(t, current) : "";
  /** Something is typed that differs from what is saved. */
  const canSave = draft !== null && draft !== shownText;
  return { shown: k in s, current, shownText, draft, setDraft, problem, save, canSave };
}

/** The draft of the login managers: one per line, written back in the shape the host published it in. */
export function useManagersDraft(s: SettingValues, set: SetSetting, k: string) {
  const [draft, setDraft] = useState<string | null>(null);
  const published = s[k];
  const list = asLines(published);
  const commit = () => {
    const next = (draft ?? "").split("\n").map((l) => l.trim()).filter((l) => l !== "");
    setDraft(null);
    if (draft === null || next.join("\n") === list.join("\n")) return;
    set(k, listInShapeOf(published, next));
  };
  return { shown: k in s, list, draft, setDraft, commit };
}

export interface SecureBoxGroupState {
  /** Whether the host publishes any of the box's keys on this platform. */
  published: boolean;
  toolsOn: boolean;
  /** The other password managers need saved logins as well as the tools switch. */
  managersBlocked: boolean;
  items: SecureItem[];
  caps: (SecureList & Caps) | null;
  data: SecureList | null;
  mode: SecureMode;
  busy: boolean;
  problem: string | null;
  status: string | null;
  label: string; setLabel: (v: string) => void;
  host: string; setHost: (v: string) => void;
  zip: string; setZip: (v: string) => void;
  maxD: string; setMaxD: (v: string) => void;
  autoD: string; setAutoD: (v: string) => void;
  monthD: string; setMonthD: (v: string) => void;
  virtual: boolean; setVirtual: (v: boolean) => void;
  withTotp: boolean; setWithTotp: (v: boolean) => void;
  target: SecureItem | null;
  pin: string; setPin: (v: string) => void;
  /** The cents of the typed auto and month caps, for the held notes. */
  auto: number | null;
  monthCents: number | null;
  reset: () => void;
  open: (next: SecureMode, item?: SecureItem | null) => void;
  saveLogin: () => void;
  saveTotp: () => void;
  saveCard: () => void;
  remove: (item: SecureItem) => void;
}

/** The whole box: the list as the host holds it, the form being filled, and the four commands. */
export function useSecureBox({ s, keys, client, errorText: message, labels: t }: {
  s: SettingValues;
  keys: SecureBoxKeys;
  client: SecureBoxClient;
  /** The text of a rejected command, without the host's error code. */
  errorText: (fallback: string, error: unknown) => string;
  labels: SecureBoxLabels;
}): SecureBoxGroupState {
  const published = [keys.logins, keys.payments, keys.managers, keys.autoCap, keys.monthCap, keys.spot].some((k) => k in s);
  const [data, setData] = useState<SecureList | null>(null);
  const [mode, setMode] = useState<SecureMode>(null);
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

  const toolsOn = Boolean(s[keys.tools]);

  const reset = () => {
    setMode(null); setLabel(""); setHost(""); setZip(""); setMaxD(""); setAutoD("0"); setMonthD(""); setVirtual(false); setWithTotp(false); setTarget(null); setPin("");
  };
  const open = (next: SecureMode, item: SecureItem | null = null) => { reset(); setMode(next); setTarget(item); setProblem(null); setStatus(null); };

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
  const auto = toCents(autoD), monthCents = toCents(monthD);

  return {
    published, toolsOn, managersBlocked: !toolsOn || !Boolean(s[keys.logins]), items, caps, data, mode, busy, problem, status,
    label, setLabel, host, setHost, zip, setZip, maxD, setMaxD, autoD, setAutoD, monthD, setMonthD,
    virtual, setVirtual, withTotp, setWithTotp, target, pin, setPin, auto, monthCents,
    reset, open, saveLogin, saveTotp, saveCard, remove,
  };
}

/** The longest text each secure-box field takes. */
export const SECURE_BOX_LIMITS = { pin: 64, label: 64, zip: 10 } as const;
