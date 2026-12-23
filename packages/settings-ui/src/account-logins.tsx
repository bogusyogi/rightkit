// The logins page of a usage meter: each provider with its sign-in state and reading, the Claude accounts seen on this
// computer with their usage windows, the chat folders found, other computers' readings, and the offers to copy chats
// between accounts (after a confirmation). The host owns the commands, the polling clock, the icons and every word.
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { Badge, Button, ConfirmDialog, IconButton, Input } from "@rightkit/react-shell/react";
import { OrderButtons, movedId, type OrderLabels } from "./order-rows.js";
import { SettingsGroup } from "./primitives.js";
import { SettingsItem } from "./search.js";
import type { PermissionPoll } from "./permissions.js";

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

export interface AccountLoginsClient {
  signIn(provider: string): void;
  allowAccess(provider: string): void;
  setKeychainFallback(agreed: boolean): void;
  signOut(provider: string): void;
  order(ids: string[]): void;
  renameClaudeAccount(id: string, name: string): void;
  forgetClaudeAccount(id: string): void;
  claudeFound(): Promise<ClaudeScan | null>;
  usageElsewhere(): Promise<{ computers: ComputerClaudeUsage[] }>;
  moveOffers(): Promise<ClaudeMovePlan[]>;
  moveApply(planId: string): Promise<{ files_changed?: number }>;
  /** Run `run` again and again until the returned stop is called. */
  every(run: () => void, ms: number): () => void;
}

export interface AccountLoginsLabels extends OrderLabels {
  groupLogins: string;
  badgeAccessRefused: string;
  badgeSignInNeeded: string;
  noteKeychainFallback: string;
  buttonAllowAccess: string;
  buttonKeychainFallbackStop: string;
  buttonKeychainFallbackAgree: string;
  titleForgetReading: (name: string) => string;
  buttonForgetReading: string;
  noneChosen: string;
  commandLine: (active: string) => string;
  commandLineSwitch: (accounts: string) => string;
  durationDaysHours: (days: number, hours: number) => string;
  durationHoursMinutes: (hours: number, minutes: number) => string;
  durationMinutes: (minutes: number) => string;
  updatedMinutes: (minutes: number) => string;
  updatedHours: (hours: number) => string;
  updatedDays: (days: number) => string;
  notUpdated: (error: string) => string;
  notUpdatedSince: (when: string, error: string) => string;
  windowSession: string;
  windowWeekly: string;
  placeholderNameAccount: string;
  ariaNameFor: (name: string) => string;
  titleRenameInput: string;
  ariaRename: (name: string) => string;
  titleRenameAccount: string;
  statusActive: string;
  claudeAsOf: (when: string) => string;
  ariaForget: (name: string) => string;
  titleForget: string;
  noReading: string;
  resetsInLabel: (left: string) => string;
  resetWord: string;
  claudeAccountsAria: string;
  accountOne: string;
  accountMany: string;
  neverSeenSignedIn: string;
  noteSharedName: string;
  labelClaudeFound: string;
  claudeFoundFailed: (error: string) => string;
  badgeCannotRead: string;
  claudeFoundNone: string;
  claudeMainProfile: string;
  claudeFolderEmpty: string;
  claudeFoundAccount: (name: string, chats: number, signedIn: boolean) => string;
  claudeReadAgo: (minutes: number) => string;
  labelClaudeElsewhere: string;
  claudeElsewhereFailed: (error: string) => string;
  movedChats: (from: string, to: string, files: number) => string;
  labelMoveChatsBetween: string;
  offerLacks: (from: string, to: string) => string;
  titleTargetRunning: string;
  buttonMoveChats: string;
  dialogMoveChatsTitle: string;
  moveChatsDescription: (from: string, to: string, add: number, update: number) => string;
  buttonMove: string;
}

export interface AccountLoginsClassNames {
  group?: string;
  rows?: string;
  order?: string;
  account?: string;
  accountName?: string;
  accountActions?: string;
  text?: string;
  control?: string;
  sub?: string;
  line?: string;
  error?: string;
  cliLine?: string;
  claudeList?: string;
  claudeAccount?: string;
  claudeName?: string;
  claudeNameText?: string;
  claudeEdit?: string;
  claudeStatus?: string;
  claudePlan?: string;
  claudeAsOf?: string;
  forget?: string;
  claudeNone?: string;
  claudeMeters?: string;
  claudeWindow?: string;
  claudeHead?: string;
  claudeValue?: string;
  claudeEta?: string;
  claudeBarOff?: string;
  claudeUnseen?: string;
  claudeShared?: string;
  claudeFound?: string;
  claudeRoot?: string;
  claudeWarning?: string;
  claudeElsewhere?: string;
  claudeOffers?: string;
}

export interface AccountLoginsIcons {
  up: ReactNode;
  down: ReactNode;
  expanded: ReactNode;
  collapsed: ReactNode;
  rename: ReactNode;
  forget: ReactNode;
}

interface Kit {
  client: AccountLoginsClient;
  usePoll: PermissionPoll;
  labels: AccountLoginsLabels;
  c: AccountLoginsClassNames;
  icons: AccountLoginsIcons;
  locale: () => string | undefined;
  renderBar: (fraction: number) => ReactNode;
  /** The label of the weekly window that stands for all of an account's use. */
  overallWindowLabel: string;
}

const join = (...parts: Array<string | undefined>) => parts.filter(Boolean).join(" ");

function resetsIn(secs: number, t: AccountLoginsLabels): string | null {
  const left = secs - Date.now() / 1000;
  if (left <= 0) return null;
  const minutes = Math.max(1, Math.round(left / 60));
  const days = Math.floor(minutes / 1440);
  const hours = Math.floor((minutes % 1440) / 60);
  if (days > 0) return t.durationDaysHours(days, hours);
  if (hours > 0) return t.durationHoursMinutes(hours, minutes % 60);
  return t.durationMinutes(minutes);
}

/** The five-hour and weekly windows of a reading; the first two windows when it has neither. */
export function claudeWindows(windows: ClaudeWindow[], overallWindowLabel: string): { title: string; window: ClaudeWindow }[] {
  const HOUR = 3600;
  const session = windows.find((w) => w.seconds != null && Math.abs(w.seconds - 5 * HOUR) < 60);
  const weeklies = windows.filter((w) => w.seconds != null && w.seconds >= 6 * 24 * HOUR && w.seconds <= 8 * 24 * HOUR);
  const weekly = weeklies.find((w) => w.label === overallWindowLabel) ?? weeklies[0];
  const rows: { title: string; window: ClaudeWindow }[] = [];
  if (session) rows.push({ title: "Session", window: session });
  if (weekly) rows.push({ title: "Weekly", window: weekly });
  return rows.length > 0 ? rows : windows.slice(0, 2).map((w) => ({ title: w.label, window: w }));
}

function asOf(secs: number, locale: string | undefined): string {
  const d = new Date(secs * 1000);
  const time = d.toLocaleTimeString(locale, { hour: "numeric", minute: "2-digit" });
  return d.toDateString() === new Date().toDateString()
    ? time
    : `${d.toLocaleDateString(locale, { month: "short", day: "numeric" })}, ${time}`;
}

function readingAge(lastReadAt: string, nowMs: number, t: AccountLoginsLabels): string | null {
  const at = Date.parse(lastReadAt);
  if (Number.isNaN(at) || nowMs - at <= 10 * 60_000) return null;
  const minutes = Math.floor((nowMs - at) / 60_000);
  if (minutes < 60) return t.updatedMinutes(minutes);
  if (minutes < 1440) return t.updatedHours(Math.floor(minutes / 60));
  return t.updatedDays(Math.floor(minutes / 1440));
}

function accountFreshness(a: Account, nowMs: number, t: AccountLoginsLabels, locale: string | undefined): string | null {
  if (a.needsRenewal) return null;
  if (a.lastError) {
    const at = a.lastReadAt ? Date.parse(a.lastReadAt) : NaN;
    return Number.isNaN(at) ? t.notUpdated(a.lastError) : t.notUpdatedSince(asOf(at / 1000, locale), a.lastError);
  }
  return a.lastReadAt ? readingAge(a.lastReadAt, nowMs, t) : null;
}

function claudeColumns(windows: ClaudeWindow[], overallWindowLabel: string): { title: string; window?: ClaudeWindow }[] {
  const found = claudeWindows(windows, overallWindowLabel);
  if (found.length > 0 && !found.every((r) => r.title === "Session" || r.title === "Weekly")) return found;
  return ["Session", "Weekly"].map((title) => ({ title, window: found.find((r) => r.title === title)?.window }));
}

const windowTitleText = (title: string, t: AccountLoginsLabels) =>
  title === "Session" ? t.windowSession : title === "Weekly" ? t.windowWeekly : title;

function ClaudeAccountRow({ kit, account, unseen = false }: { kit: Kit; account: ClaudeAccount; unseen?: boolean }) {
  const { client, labels: t, c, icons, locale, renderBar } = kit;
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(account.name);
  const cancelled = useRef(false);
  useEffect(() => { if (!editing) setDraft(account.name); }, [account.name, editing]);
  const commit = () => {
    if (cancelled.current) { cancelled.current = false; return; }
    const next = draft.trim();
    if (next !== account.name) client.renameClaudeAccount(account.id, next);
    setEditing(false);
  };
  const cached = !account.active && account.capturedAt != null;
  return (
    <div className={c.claudeAccount} data-account={account.id}>
      <div className={c.accountName}>
        {editing ? (
          <Input
            className={c.claudeEdit}
            autoFocus
            value={draft}
            placeholder={t.placeholderNameAccount}
            onChange={(e) => setDraft(e.target.value)}
            onFocus={(e) => e.target.select()}
            onBlur={commit}
            onKeyDown={(e) => {
              if (e.key === "Enter") (e.target as HTMLInputElement).blur();
              if (e.key === "Escape") { cancelled.current = true; setDraft(account.name); setEditing(false); }
            }}
            aria-label={t.ariaNameFor(account.name)}
            title={t.titleRenameInput}
          />
        ) : (
          <Button variant="ghost" className={c.claudeName} onClick={() => setEditing(true)}
            aria-label={t.ariaRename(account.name)} title={t.titleRenameAccount}>
            <span className={c.claudeNameText}>{account.name}</span>
            {icons.rename}
          </Button>
        )}
        {account.active && <span className={c.claudeStatus}>{t.statusActive}</span>}
        {account.plan && !unseen && <span className={c.claudePlan}>{account.plan}</span>}
        {cached && <span className={c.claudeAsOf}>{t.claudeAsOf(asOf(account.capturedAt as number, locale()))}</span>}
        {!account.active && account.onDisk === false && (
          <IconButton className={c.forget} label={t.ariaForget(account.name)}
            onClick={() => client.forgetClaudeAccount(account.id)}
            title={t.titleForget}>
            {icons.forget}
          </IconButton>
        )}
      </div>
      {unseen ? (
        <span className={c.claudeNone}>{t.noReading}</span>
      ) : (
        <div className={c.claudeMeters}>
          {claudeColumns(account.windows, kit.overallWindowLabel).map(({ title, window: w }) => {
            const left = w ? resetsIn(w.resetsAt, t) : null;
            const pct = w ? Math.round(Math.min(Math.max(w.usedFraction, 0), 1) * 100) : 0;
            return (
              <div className={c.claudeWindow} key={title} data-state={left ? "live" : w ? "reset" : "none"}>
                <div className={c.claudeHead}>
                  <span className={c.sub}>{windowTitleText(title, t)}</span>
                  <span className={c.claudeValue}>{left ? `${pct}%` : "—"}</span>
                  <span className={c.claudeEta}>{left ? t.resetsInLabel(left) : w ? t.resetWord : ""}</span>
                </div>
                {left ? renderBar(w!.usedFraction) : <span className={c.claudeBarOff} />}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

function ClaudeAccountList({ kit, accounts }: { kit: Kit; accounts: ClaudeAccount[] }) {
  const { labels: t, c, icons } = kit;
  const [open, setOpen] = useState(false);
  const seen = accounts.filter((a) => a.active || a.capturedAt != null);
  const unseen = accounts.filter((a) => !seen.includes(a));
  return (
    <div className={c.claudeList} aria-label={t.claudeAccountsAria}>
      {seen.map((a) => <ClaudeAccountRow key={a.id} kit={kit} account={a} />)}
      {unseen.length > 0 && (
        <Button variant="ghost" className={c.claudeUnseen} aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? icons.expanded : icons.collapsed}
          {unseen.length} {unseen.length === 1 ? t.accountOne : t.accountMany} {t.neverSeenSignedIn}
        </Button>
      )}
      {open && unseen.map((a) => <ClaudeAccountRow key={a.id} kit={kit} account={a} unseen />)}
      <div className={c.claudeShared}>{t.noteSharedName}</div>
    </div>
  );
}

function ClaudeAccountsFound({ kit }: { kit: Kit }) {
  const { client, labels: t, c } = kit;
  const [scan, setScan] = useState<ClaudeScan | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  kit.usePoll(() => client.claudeFound(), 30000, (outcome) => {
    if (outcome.ok) setScan(outcome.value);
    setFailure(outcome.ok ? null : String(outcome.error));
  });
  if (!scan && !failure) return null;
  const roots = scan?.roots ?? [];
  const warnings = scan?.warnings ?? [];
  return (
    <SettingsItem className={join(c.account, c.claudeFound)} text={`${t.labelClaudeFound} ${roots.flatMap((r) => [r.profile ?? "", r.dir, ...r.accounts.map((a) => a.name)]).join(" ")} ${warnings.join(" ")}`}>
      <div className={c.text}>
        <strong>{t.labelClaudeFound}</strong>
        {failure && <div className={c.error}>{t.claudeFoundFailed(failure)}</div>}
        {warnings.map((warning) => (
          <div key={warning} className={join(c.line, c.claudeWarning)}>
            <Badge tone="warn">{t.badgeCannotRead}</Badge>
            <span className={c.sub}>{warning}</span>
          </div>
        ))}
        {scan && roots.length === 0 && <div className={c.sub}>{t.claudeFoundNone}</div>}
        {roots.map((root) => (
          <div key={root.dir} className={c.claudeRoot} data-folder={root.dir}>
            <div>{root.profile ?? t.claudeMainProfile}</div>
            <div className={c.sub}>{root.dir}</div>
            {root.accounts.length === 0 && <div className={c.sub}>{t.claudeFolderEmpty}</div>}
            {root.accounts.map((a) => (
              <div key={a.account} className={c.sub}>
                {t.claudeFoundAccount(a.name, a.chats, a.account === root.signed_in)}
              </div>
            ))}
          </div>
        ))}
      </div>
    </SettingsItem>
  );
}

function ClaudeUsageElsewhere({ kit }: { kit: Kit }) {
  const { client, labels: t, c } = kit;
  const [computers, setComputers] = useState<ComputerClaudeUsage[]>([]);
  const [failure, setFailure] = useState<string | null>(null);
  kit.usePoll(() => client.usageElsewhere(), 60000, (outcome) => {
    if (outcome.ok) setComputers(outcome.value.computers);
    setFailure(outcome.ok ? null : String(outcome.error));
  });
  if (computers.length === 0 && !failure) return null;
  const line = (a: ComputerClaudeUsage["claudeAccounts"][number]) => {
    const read = a.limits.map((l) => `${l.label} ${Math.round(l.used_percent)}%`).join(", ");
    if (!read) return `${a.label}: ${t.noReading}`;
    const age = a.age_seconds === null ? "" : ` (${t.claudeReadAgo(Math.floor(a.age_seconds / 60))})`;
    return `${a.label}: ${read}${age}`;
  };
  return (
    <SettingsItem className={join(c.account, c.claudeElsewhere)} text={`${t.labelClaudeElsewhere} ${computers.map((computer) => computer.name).join(" ")}`}>
      <div className={c.text}>
        <strong>{t.labelClaudeElsewhere}</strong>
        {failure && <div className={c.sub}>{t.claudeElsewhereFailed(failure)}</div>}
        {computers.map((computer, i) => (
          <div key={i} className={c.claudeRoot}>
            <strong>{computer.name}</strong>
            {computer.error && <div className={c.sub}>{t.claudeElsewhereFailed(computer.error)}</div>}
            {!computer.error && computer.claudeAccounts.length === 0 && <div className={c.sub}>{t.noReading}</div>}
            {computer.claudeAccounts.map((a) => <div key={a.id} className={c.sub}>{line(a)}</div>)}
          </div>
        ))}
      </div>
    </SettingsItem>
  );
}

function ClaudeMoveOffers({ kit }: { kit: Kit }) {
  const { client, labels: t, c } = kit;
  const [offers, setOffers] = useState<ClaudeMovePlan[]>([]);
  const [pending, setPending] = useState<ClaudeMovePlan | null>(null);
  const [message, setMessage] = useState<string | null>(null);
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
  if (offers.length === 0 && !message) return null;
  const apply = (plan: ClaudeMovePlan) => {
    setPending(null);
    client.moveApply(plan.plan_id)
      .then((r) => setMessage(t.movedChats(plan.from, plan.to, r.files_changed ?? 0)))
      .catch((e) => setMessage(String(e)))
      .finally(load);
  };
  return (
    <SettingsItem className={join(c.account, c.claudeOffers)} text={t.labelMoveChatsBetween}>
      <div className={c.text}>
        {offers.map((o) => (
          <div key={o.plan_id} className={c.line}>
            <span className={c.sub}>{t.offerLacks(o.from, o.to)}</span>
            <Button size="sm" variant="secondary" disabled={o.target_running}
              title={o.target_running ? t.titleTargetRunning : undefined}
              onClick={() => setPending(o)}>{t.buttonMoveChats}</Button>
          </div>
        ))}
        {message && <div className={c.sub}>{message}</div>}
      </div>
      {pending && (
        <ConfirmDialog
          title={t.dialogMoveChatsTitle}
          description={t.moveChatsDescription(pending.from, pending.to, pending.would_add, pending.would_update_if_newer)}
          confirmLabel={t.buttonMove}
          onConfirm={() => apply(pending)}
          onCancel={() => setPending(null)}
        />
      )}
    </SettingsItem>
  );
}

export interface AccountLoginsProps {
  accounts: Account[];
  providerOrder: string[];
  client: AccountLoginsClient;
  usePoll: PermissionPoll;
  labels: AccountLoginsLabels;
  classNames?: AccountLoginsClassNames;
  icons: AccountLoginsIcons;
  locale: () => string | undefined;
  renderBar: (fraction: number) => ReactNode;
  overallWindowLabel: string;
}

export function AccountLogins({ accounts: unsorted, providerOrder, client, usePoll, labels: t, classNames: c = {}, icons, locale, renderBar, overallWindowLabel }: AccountLoginsProps) {
  const kit: Kit = { client, usePoll, labels: t, c, icons, locale, renderBar, overallWindowLabel };
  const rank = (id: string) => {
    const i = providerOrder.indexOf(id);
    return i < 0 ? 999 : i;
  };
  const accounts = [...unsorted].sort((a, b) => rank(a.id) - rank(b.id));
  const now = Date.now();
  const move = (id: string, by: number) => {
    const next = movedId(accounts.map((a) => a.id), id, by);
    if (next) client.order(next);
  };
  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.groupLogins}>
      {accounts.map((a, i) => {
        const freshness = accountFreshness(a, now, t, locale());
        return (
        <SettingsItem key={a.id} className={c.account} text={`${a.name} ${a.summary ?? a.signInExplanation} ${freshness ?? ""} ${(a.claudeAccounts ?? []).map((x) => `${x.name} ${x.email ?? ""} ${x.plan ?? ""}`).join(" ")}`}>
          <div className={c.text}>
            <div className={c.accountName}>
              <strong>{a.name}</strong>
              {a.refusedAccess && <Badge tone="warn">{t.badgeAccessRefused}</Badge>}
              {a.needsRenewal && <Badge tone="warn">{t.badgeSignInNeeded}</Badge>}
              {a.signInError && <Badge tone="warn">{a.signInError}</Badge>}
            </div>
            <div className={c.sub}>{a.summary ?? a.signInExplanation}</div>
            {a.notice && <div className={c.sub}>{a.notice}</div>}
            {a.usesKeychain && <div className={c.sub}>{t.noteKeychainFallback}</div>}
            {freshness && <div className={c.sub}>{freshness}</div>}
            <div className={join(c.line, c.accountActions)}>
              {!a.summary && a.signInTitle && (
                <Button size="sm" variant="secondary" onClick={() => client.signIn(a.id)}>{a.signInTitle}</Button>
              )}
              {a.usesKeychain && a.refusedAccess && (
                <Button size="sm" variant="secondary" onClick={() => client.allowAccess(a.id)}>{t.buttonAllowAccess}</Button>
              )}
              {a.usesKeychain && (
                <Button size="sm" variant="secondary" onClick={() => client.setKeychainFallback(!a.keychainFallbackAgreed)}>
                  {a.keychainFallbackAgreed ? t.buttonKeychainFallbackStop : t.buttonKeychainFallbackAgree}
                </Button>
              )}
              {a.summary && (
                <Button size="sm" variant="ghost" onClick={() => client.signOut(a.id)}
                  title={t.titleForgetReading(a.name.split(" ")[0])}>{t.buttonForgetReading}</Button>
              )}
            </div>
          </div>
          <div className={c.control}>
            <OrderButtons className={c.order} name={a.name} first={i === 0} last={i === accounts.length - 1} onMove={(by) => move(a.id, by)} up={icons.up} down={icons.down} labels={t} />
          </div>
          {a.claudeAccounts && a.claudeAccounts.length > 0 && (
            <ClaudeAccountList kit={kit} accounts={a.claudeAccounts} />
          )}
          {a.claudeCliAccount && (
            <p className={c.cliLine}>
              {t.commandLine(a.claudeCliAccount.active ?? t.noneChosen)}
              {a.claudeCliAccount.accounts.length > 1 ? t.commandLineSwitch(a.claudeCliAccount.accounts.join(", ")) : ""}
            </p>
          )}
        </SettingsItem>
        );
      })}
      <ClaudeAccountsFound kit={kit} />
      <ClaudeUsageElsewhere kit={kit} />
      <ClaudeMoveOffers kit={kit} />
    </SettingsGroup>
  );
}
