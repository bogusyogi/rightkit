// The logic of a usage meter's logins page: the shapes the host reports, which usage windows stand for a Claude account,
// how old a reading is, the order providers show in, an account's rename draft and the offers to copy chats between
// accounts. The host draws the page and owns every command, the polling clock and every word.
import { useCallback, useEffect, useRef, useState } from "react";

export interface UsageLimit {
  label: string;
  usedFraction: number;
  seconds?: number;
}

export interface ClaudeWindow {
  label: string;
  usedFraction: number;
  resetsAt: number;
  seconds?: number;
}

export interface ClaudeAccount {
  id: string;
  name: string;
  email?: string;
  plan?: string;
  active: boolean;
  onDisk?: boolean;
  capturedAt: number | null;
  windows: ClaudeWindow[];
}

export interface Account {
  id: string;
  name: string;
  connected: boolean;
  usesKeychain: boolean;
  refusedAccess: boolean;
  keychainFallbackAgreed?: boolean;
  needsRenewal: boolean;
  summary?: string;
  signInTitle?: string;
  signInError?: string;
  signInExplanation: string;
  limits?: UsageLimit[];
  lastReadAt?: string;
  lastError?: string;
  notice?: string;
  claudeAccounts?: ClaudeAccount[];
  claudeCliAccount?: { active?: string; accounts: string[] };
}

/** When a signed-out account's reading was taken: what is shown for it is old. Null for the active one. */
export const cachedAt = (account: ClaudeAccount): number | null => (account.active ? null : (account.capturedAt ?? null));

/** An account can be forgotten once it is not the active one and its sign-in is gone from this computer. */
/** The short name of a provider: the first word of its account's name. */
export const providerShortName = (name: string): string => name.split(" ")[0]!;

export const canForget = (account: ClaudeAccount): boolean => !account.active && account.onDisk === false;

/** What can be done with a provider's login as it stands. `keychainFallback` is the value to send, null where it has no keychain. */
export function accountActions(account: Account) {
  return {
    signIn: (!account.summary && account.signInTitle) || null,
    allowAccess: account.usesKeychain && account.refusedAccess,
    keychainFallback: account.usesKeychain ? !account.keychainFallbackAgreed : null,
    forgetReading: Boolean(account.summary),
  };
}

export interface ClaudeScan {
  roots: {
    dir: string;
    profile: string | null;
    signed_in: string | null;
    accounts: { account: string; name: string; chats: number }[];
  }[];
  warnings: string[];
}

export interface ComputerClaudeUsage {
  name: string;
  claudeAccounts: { id: string; label: string; age_seconds: number | null; limits: { label: string; used_percent: number }[] }[];
  error?: string;
}

export interface ClaudeMovePlan {
  from: string;
  to: string;
  would_add: number;
  would_update_if_newer: number;
  plan_id: string;
  target_running: boolean;
}

/** The providers in the order the host stored; one it does not name goes last. */
export function accountsInOrder<T extends { id: string }>(accounts: readonly T[], providerOrder: readonly string[]): T[] {
  const rank = (id: string) => {
    const i = providerOrder.indexOf(id);
    return i < 0 ? 999 : i;
  };
  return [...accounts].sort((a, b) => rank(a.id) - rank(b.id));
}

/** The time left until `secs` (epoch seconds), at least one minute; null once it has passed. */
export function timeLeft(secs: number): { days: number; hours: number; minutes: number } | null {
  const left = secs - Date.now() / 1000;
  if (left <= 0) return null;
  const total = Math.max(1, Math.round(left / 60));
  return { days: Math.floor(total / 1440), hours: Math.floor((total % 1440) / 60), minutes: total % 60 };
}

/** The label a reading gives the weekly window over all models. */
export const ALL_MODELS_WINDOW = "All models";

/** A column title the logic gives itself, for the host to word; null for a window the reading named. */
export function standardWindow(title: string): "session" | "weekly" | null {
  return title === "Session" ? "session" : title === "Weekly" ? "weekly" : null;
}

/** The two units a time left is told in: days and hours, hours and minutes, or minutes alone. */
export function durationStep({ days, hours, minutes }: { days: number; hours: number; minutes: number }):
  | { unit: "days"; days: number; hours: number }
  | { unit: "hours"; hours: number; minutes: number }
  | { unit: "minutes"; minutes: number } {
  if (days > 0) return { unit: "days", days, hours };
  if (hours > 0) return { unit: "hours", hours, minutes };
  return { unit: "minutes", minutes };
}

/** The five-hour and weekly windows of a reading; the first two windows when it has neither. */
export function claudeWindows(windows: ClaudeWindow[], overallWindowLabel: string = ALL_MODELS_WINDOW): { title: string; window: ClaudeWindow }[] {
  const HOUR = 3600;
  const session = windows.find((w) => w.seconds != null && Math.abs(w.seconds - 5 * HOUR) < 60);
  const weeklies = windows.filter((w) => w.seconds != null && w.seconds >= 6 * 24 * HOUR && w.seconds <= 8 * 24 * HOUR);
  const weekly = weeklies.find((w) => w.label === overallWindowLabel) ?? weeklies[0];
  const rows: { title: string; window: ClaudeWindow }[] = [];
  if (session) rows.push({ title: "Session", window: session });
  if (weekly) rows.push({ title: "Weekly", window: weekly });
  return rows.length > 0 ? rows : windows.slice(0, 2).map((w) => ({ title: w.label, window: w }));
}

/** The columns an account shows: "Session" and "Weekly" even when one has no reading, else the windows it has. */
export function claudeColumns(windows: ClaudeWindow[], overallWindowLabel: string = ALL_MODELS_WINDOW): { title: string; window?: ClaudeWindow }[] {
  const found = claudeWindows(windows, overallWindowLabel);
  if (found.length > 0 && !found.every((r) => r.title === "Session" || r.title === "Weekly")) return found;
  return ["Session", "Weekly"].map((title) => ({ title, window: found.find((r) => r.title === title)?.window }));
}

/** A reading's time of day, with the date when it is not from today. `secs` is epoch seconds. */
export function asOf(secs: number, locale: string | undefined): string {
  const d = new Date(secs * 1000);
  const time = d.toLocaleTimeString(locale, { hour: "numeric", minute: "2-digit" });
  return d.toDateString() === new Date().toDateString()
    ? time
    : `${d.toLocaleDateString(locale, { month: "short", day: "numeric" })}, ${time}`;
}

/** How old a reading is, in its largest whole unit; null while it is ten minutes old or less, or cannot be read. */
export function readingAge(lastReadAt: string, nowMs: number): { unit: "minutes" | "hours" | "days"; value: number } | null {
  const at = Date.parse(lastReadAt);
  if (Number.isNaN(at) || nowMs - at <= 10 * 60_000) return null;
  const minutes = Math.floor((nowMs - at) / 60_000);
  if (minutes < 60) return { unit: "minutes", value: minutes };
  if (minutes < 1440) return { unit: "hours", value: Math.floor(minutes / 60) };
  return { unit: "days", value: Math.floor(minutes / 1440) };
}

/** How fresh an account's reading is: why the last one failed (`at` is epoch seconds), or its age; null when there is nothing to say. */
export function accountFreshness(account: Account, nowMs: number): { failed: string; at: number | null } | { failed: null; age: NonNullable<ReturnType<typeof readingAge>> } | null {
  if (account.needsRenewal) return null;
  if (account.lastError) {
    const at = account.lastReadAt ? Date.parse(account.lastReadAt) : NaN;
    return { failed: account.lastError, at: Number.isNaN(at) ? null : at / 1000 };
  }
  const age = account.lastReadAt ? readingAge(account.lastReadAt, nowMs) : null;
  return age && { failed: null, age };
}

/** The accounts that were ever read or are signed in now, and those never seen. */
export function splitSeen(accounts: readonly ClaudeAccount[]): { seen: ClaudeAccount[]; unseen: ClaudeAccount[] } {
  const isSeen = (account: ClaudeAccount) => account.active || account.capturedAt != null;
  return { seen: accounts.filter(isSeen), unseen: accounts.filter((account) => !isSeen(account)) };
}

/** A usage window now: `live` until it resets. */
export function windowState(window: ClaudeWindow | undefined): { state: "live" | "reset" | "none"; left: ReturnType<typeof timeLeft>; percent: number } {
  const left = window ? timeLeft(window.resetsAt) : null;
  const percent = window ? Math.round(Math.min(Math.max(window.usedFraction, 0), 1) * 100) : 0;
  return { state: left ? "live" : window ? "reset" : "none", left, percent };
}

/** Another computer's reading of an account in whole numbers; `minutes` is its age, null when unknown. */
export const elsewhereReading = (account: ComputerClaudeUsage["claudeAccounts"][number]) => ({
  limits: account.limits.map((limit) => ({ label: limit.label, percent: Math.round(limit.used_percent) })),
  minutes: account.age_seconds === null ? null : Math.floor(account.age_seconds / 60),
});

/** The name field of an account: it follows the stored name until edited, and only a changed name is saved. */
export function useAccountRename(name: string, rename: (name: string) => void) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(name);
  const cancelled = useRef(false);
  useEffect(() => { if (!editing) setDraft(name); }, [name, editing]);
  const commit = () => {
    if (cancelled.current) { cancelled.current = false; return; }
    const next = draft.trim();
    if (next !== name) rename(next);
    setEditing(false);
  };
  const cancel = () => {
    cancelled.current = true;
    setDraft(name);
    setEditing(false);
  };
  return { editing, setEditing, draft, setDraft, commit, cancel };
}

export interface ClaudeMoveClient {
  moveOffers(): Promise<ClaudeMovePlan[]>;
  moveApply(planId: string): Promise<{ files_changed?: number }>;
  /** Run `run` again and again until the returned stop is called. */
  every(run: () => void, ms: number): () => void;
}

export type ClaudeMoveResult = { moved: true; from: string; to: string; files: number } | { moved: false; error: string };

/** The chat copy offers, read again every 30 seconds except while one waits for confirmation. */
export function useClaudeMoveOffers(client: ClaudeMoveClient) {
  const [offers, setOffers] = useState<ClaudeMovePlan[]>([]);
  const [pending, setPending] = useState<ClaudeMovePlan | null>(null);
  const [result, setResult] = useState<ClaudeMoveResult | null>(null);
  const latest = useRef(client);
  latest.current = client;
  const load = useCallback(() => {
    latest.current.moveOffers().then(setOffers).catch(() => setOffers([]));
  }, []);
  const confirming = useRef(false);
  confirming.current = pending !== null;
  useEffect(() => {
    load();
    return latest.current.every(() => { if (!confirming.current) load(); }, 30000);
  }, [load]);
  const apply = (plan: ClaudeMovePlan) => {
    setPending(null);
    latest.current.moveApply(plan.plan_id)
      .then((r) => setResult({ moved: true, from: plan.from, to: plan.to, files: r.files_changed ?? 0 }))
      .catch((e) => setResult({ moved: false, error: String(e) }))
      .finally(load);
  };
  return { offers, pending, setPending, result, apply };
}
