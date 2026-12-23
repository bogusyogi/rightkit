// The assistant's inbox: what it found, the actions it offers, snooze and dismiss, and why it is not looking. The host
// owns the commands, words and classes.
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { Badge, Button, Card } from "@rightkit/react-shell/react";
import { errText } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "../visible.js";
import type { InboxCardClassNames } from "./Standing.js";

export type InboxState = "open" | "snoozed" | "dismissed" | "handled" | "expired";
export type InboxFilter = "active" | "dismissed" | "handled" | "expired" | "all";

export interface InboxAction {
  id: string;
  label: string;
  approval: "none" | "signed";
  done: boolean;
}

export interface InboxItem {
  id: string;
  finding: string;
  rule: string;
  state: InboxState;
  urgent: boolean;
  confidence: "low" | "medium" | "high" | null;
  createdAt: number;
  snoozeUntil: number | null;
  expiresAt: number | null;
  evidenceCount: number;
  actions: InboxAction[];
}

export interface InboxList {
  items: InboxItem[];
  count: number;
  truncated: boolean;
}

export interface AssistStatus {
  enabled: boolean;
  ready: boolean;
  built: boolean;
  lastPollAt: number;
  lastOkAt: number;
  lastError: string | null;
  pausedUntil: number | null;
  modelCallsMax?: number;
}

export interface InboxActReceipt {
  task_id?: string;
  itemId: string;
  actionId: string;
}

export interface InboxClient {
  list(state: InboxFilter): Promise<InboxList>;
  status(): Promise<AssistStatus>;
  act(id: string, action: string): Promise<unknown>;
  snooze(id: string, forSeconds: number): Promise<unknown>;
  dismiss(id: string): Promise<unknown>;
}

export interface InboxClassNames extends InboxCardClassNames {
  page?: string;
  status?: string;
  filters?: string;
  list?: string;
}

export interface InboxLabels {
  agentActionsOff: string;
  agentNotSignedIn: string;
  agentOff: string;
  all: string;
  alreadyDone: string;
  assistant: string;
  assistantNotReady: string;
  assistantOff: string;
  backAt: (time: string) => string;
  buildNoMail: string;
  cancel: string;
  confidence: (level: string) => string;
  dailyCap: (limit: number) => string;
  daysAgo: (days: number) => string;
  dismiss: string;
  dismissed: string;
  doneList: string;
  emptyActive: string;
  emptyAll: string;
  emptyDismissed: string;
  emptyExpired: string;
  emptyHandled: string;
  engineRefused: string;
  evidence: (count: number, word: string) => string;
  expired: string;
  expiresAt: (time: string) => string;
  found: (time: string) => string;
  googleNotBuilt: string;
  googleSignIn: string;
  handled: string;
  hideFor: string;
  hoursAgo: (hours: number) => string;
  intro: string;
  justNow: string;
  lastEnded: (error: string) => string;
  lastLooked: (ago: string) => string;
  message: string;
  messages: string;
  minutesAgo: (minutes: number) => string;
  needsApproval: string;
  never: string;
  notOpen: string;
  open: string;
  reading: string;
  show: string;
  snooze: string;
  snooze1Hour: string;
  snoozeNextWeek: string;
  snoozeTomorrow: string;
  started: (label: string) => string;
  stateDismissed: string;
  stateExpired: string;
  stateHandled: string;
  stateOpen: string;
  stateSnoozed: string;
  statusUnread: (reason: string) => string;
  truncated: string;
  urgent: string;
  waitingFirstLook: string;
}

const REFRESH_MS = 5_000;

function friendlyError(e: unknown, t: InboxLabels): string {
  const text = errText(e);
  const m = /^([a-z_]+): (.*)$/s.exec(text);
  if (!m) return text;
  switch (m[1]) {
    case "agent_actions_off":
      return t.agentActionsOff;
    case "chat_locked":
    case "chat_unidentified":
      return t.engineRefused;
    case "not_open":
      return t.notOpen;
    case "already_done":
      return t.alreadyDone;
    default:
      return m[2];
  }
}

function ago(seconds: number, t: InboxLabels): string {
  if (!seconds) return t.never;
  const gap = Math.max(0, Math.floor(Date.now() / 1000) - seconds);
  if (gap < 60) return t.justNow;
  if (gap < 3600) return t.minutesAgo(Math.floor(gap / 60));
  if (gap < 86_400) return t.hoursAgo(Math.floor(gap / 3600));
  return t.daysAgo(Math.floor(gap / 86_400));
}

function untilTomorrowMorning(): number {
  const at = new Date();
  at.setDate(at.getDate() + 1);
  at.setHours(8, 0, 0, 0);
  return Math.max(60, Math.floor((at.getTime() - Date.now()) / 1000));
}

const STATE_TONE: Record<string, "ok" | "warn" | undefined> = { open: undefined, snoozed: "warn", dismissed: undefined, handled: "ok", expired: undefined };

function stateLabel(state: string, t: InboxLabels): string {
  switch (state) {
    case "open":
      return t.stateOpen;
    case "snoozed":
      return t.stateSnoozed;
    case "dismissed":
      return t.stateDismissed;
    case "handled":
      return t.stateHandled;
    case "expired":
      return t.stateExpired;
    default:
      return state;
  }
}

function loopNote(status: AssistStatus, t: InboxLabels): string | null {
  if (!status.built) return t.buildNoMail;
  if (!status.enabled) return t.assistantOff;
  if (!status.ready) return t.assistantNotReady;
  switch (status.lastError) {
    case "google_sign_in_again":
      return t.googleSignIn;
    case "google_not_built":
      return t.googleNotBuilt;
    case "agent_off":
      return t.agentOff;
    case "agent_not_signed_in":
      return t.agentNotSignedIn;
    case "daily_cap":
      return t.dailyCap(status.modelCallsMax ?? 200);
    case null:
      return status.lastOkAt ? t.lastLooked(ago(status.lastOkAt, t)) : t.waitingFirstLook;
    default:
      return t.lastEnded(status.lastError);
  }
}

export function InboxView({ client, labels: t, classNames: c = {}, locale, children }: {
  client: InboxClient;
  labels: InboxLabels;
  classNames?: InboxClassNames;
  locale: () => string | undefined;
  /** Shown after the items. */
  children?: ReactNode;
}) {
  const when = (seconds: number): string => new Date(seconds * 1000).toLocaleString(locale());
  const filters: { id: InboxFilter; label: string }[] = [
    { id: "active", label: t.open },
    { id: "dismissed", label: t.dismissed },
    { id: "handled", label: t.handled },
    { id: "expired", label: t.expired },
    { id: "all", label: t.all },
  ];
  const emptyText: Record<InboxFilter, string> = {
    active: t.emptyActive,
    dismissed: t.emptyDismissed,
    handled: t.emptyHandled,
    expired: t.emptyExpired,
    all: t.emptyAll,
  };
  const snoozes: { label: string; seconds: () => number }[] = [
    { label: t.snooze1Hour, seconds: () => 3600 },
    { label: t.snoozeTomorrow, seconds: untilTomorrowMorning },
    { label: t.snoozeNextWeek, seconds: () => 7 * 86_400 },
  ];
  const [filter, setFilter] = useState<InboxFilter>("active");
  const [items, setItems] = useState<InboxItem[]>([]);
  const [truncated, setTruncated] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<AssistStatus | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [snoozing, setSnoozing] = useState<string | null>(null);
  const latest = useRef(0);

  const load = useCallback(() => {
    const ticket = ++latest.current;
    client
      .list(filter)
      .then((answer) => {
        if (ticket !== latest.current) return;
        setItems(Array.isArray(answer.items) ? answer.items : []);
        setTruncated(answer.truncated === true);
        setError(null);
        setLoaded(true);
      })
      .catch((e: unknown) => {
        if (ticket !== latest.current) return;
        setItems([]);
        setError(friendlyError(e, t));
        setLoaded(true);
      });
    client
      .status()
      .then((answer) => {
        if (ticket !== latest.current) return;
        setStatus(answer);
        setStatusError(null);
      })
      .catch((e: unknown) => {
        if (ticket !== latest.current) return;
        setStatus(null);
        setStatusError(friendlyError(e, t));
      });
  }, [client, filter, t]);

  useEffect(() => {
    setLoaded(false);
    load();
    const timer = visibleInterval(load, REFRESH_MS);
    return () => clearVisibleInterval(timer);
  }, [load]);

  const run = (item: InboxItem, work: () => Promise<unknown>, done?: string) => {
    setBusy(item.id);
    setSnoozing(null);
    setNotice(null);
    work()
      .then(() => {
        setError(null);
        if (done) setNotice(done);
      })
      .catch((e: unknown) => setError(friendlyError(e, t)))
      .finally(() => {
        setBusy(null);
        load();
      });
  };

  const note = status ? loopNote(status, t) : null;

  return (
    <div className={c.page}>
      <p className="muted">{t.intro}</p>

      {(note || statusError !== null) && (
        <Card as="section" className={c.card} label={t.assistant}>
          {statusError !== null
            ? <p className={c.error} role="alert">{t.statusUnread(statusError)}</p>
            : <p className={c.status}>{note}</p>}
        </Card>
      )}

      <div className={c.filters} role="group" aria-label={t.show}>
        {filters.map((f) => (
          <Button key={f.id} size="sm" variant={f.id === filter ? "primary" : "secondary"} onClick={() => setFilter(f.id)}>
            {f.label}
          </Button>
        ))}
      </div>

      {error !== null && <p className={c.error} role="alert">{error}</p>}
      {notice !== null && <p className="muted" role="status">{notice}</p>}
      {!loaded && error === null && <p className="muted">{t.reading}</p>}
      {loaded && error === null && items.length === 0 && <p className="muted">{emptyText[filter]}</p>}

      <ul className={c.list}>
        {items.map((item) => {
          const live = item.state === "open" || item.state === "snoozed";
          const waiting = busy === item.id;
          return (
            <li key={item.id}>
              <Card as="article" className={c.card} label={item.finding}>
                <div className={c.head}>
                  <strong className={c.finding}>{item.finding}</strong>
                  <span className={c.badges}>
                    {item.urgent && <Badge tone="warn">{t.urgent}</Badge>}
                    <Badge tone={STATE_TONE[item.state]}>{stateLabel(item.state, t)}</Badge>
                    {item.confidence && <Badge>{t.confidence(item.confidence)}</Badge>}
                  </span>
                </div>
                <p className="muted">
                  {t.found(when(item.createdAt))}
                  {item.snoozeUntil !== null && item.state === "snoozed" ? t.backAt(when(item.snoozeUntil)) : ""}
                  {item.expiresAt !== null && live ? t.expiresAt(when(item.expiresAt)) : ""}
                  {item.evidenceCount > 0 ? t.evidence(item.evidenceCount, item.evidenceCount === 1 ? t.message : t.messages) : ""}
                </p>
                {live && (
                  <div className={c.actions}>
                    {item.actions.filter((a) => !a.done).map((a) => (
                      <Button key={a.id} size="sm" variant="primary" disabled={waiting}
                        onClick={() => run(item, () => client.act(item.id, a.id), t.started(a.label))}>
                        {a.label}
                      </Button>
                    ))}
                    {item.actions.some((a) => !a.done && a.approval === "signed") && (
                      <span className="muted">{t.needsApproval}</span>
                    )}
                  </div>
                )}
                {item.actions.some((a) => a.done) && (
                  <p className="muted">{t.doneList}{item.actions.filter((a) => a.done).map((a) => a.label).join(", ")}</p>
                )}
                {live && (
                  <div className={c.actions}>
                    {snoozing === item.id ? (
                      <>
                        <span className="muted">{t.hideFor}</span>
                        {snoozes.map((s) => (
                          <Button key={s.label} size="sm" variant="secondary" disabled={waiting}
                            onClick={() => run(item, () => client.snooze(item.id, s.seconds()))}>
                            {s.label}
                          </Button>
                        ))}
                        <Button size="sm" variant="ghost" onClick={() => setSnoozing(null)}>{t.cancel}</Button>
                      </>
                    ) : (
                      <>
                        <Button size="sm" variant="secondary" disabled={waiting} onClick={() => setSnoozing(item.id)}>{t.snooze}</Button>
                        <Button size="sm" variant="secondary" disabled={waiting} onClick={() => run(item, () => client.dismiss(item.id))}>{t.dismiss}</Button>
                      </>
                    )}
                  </div>
                )}
              </Card>
            </li>
          );
        })}
      </ul>
      {children}
      {truncated && <p className="muted">{t.truncated}</p>}
    </div>
  );
}
