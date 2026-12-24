// The assistant's inbox: what it found, the actions it offers, snooze and dismiss, and why it is not looking.
// The wire types, the refresh and action state machine, and the reading of the assistant's status. The host draws every card and owns every word.
import { useCallback, useEffect, useRef, useState } from "react";
import { errText } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "./visible.js";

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

/** Still waiting on the owner: it can be acted on, snoozed or dismissed. */
export const inboxLive = (item: Pick<InboxItem, "state">): boolean => item.state === "open" || item.state === "snoozed";
export const openActions = (item: Pick<InboxItem, "actions">): InboxAction[] => item.actions.filter((a) => !a.done);
export const doneActions = (item: Pick<InboxItem, "actions">): InboxAction[] => item.actions.filter((a) => a.done);
/** Whether an action still open sends or changes something only after the owner signs. */
export const needsSignedApproval = (item: Pick<InboxItem, "actions">): boolean => openActions(item).some((a) => a.approval === "signed");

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

const REFRESH_MS = 5_000;

/** A failure the engine words as `code: message`. `code` is null when the text has no such prefix. */
export interface InboxError {
  code: string | null;
  message: string;
}

export function inboxError(e: unknown): InboxError {
  const text = errText(e);
  const m = /^([a-z_]+): (.*)$/s.exec(text);
  return m ? { code: m[1], message: m[2] } : { code: null, message: text };
}

/** How long ago something was, in the unit to say it in. */
export type Elapsed =
  | { unit: "never" }
  | { unit: "justNow" }
  | { unit: "minutes"; count: number }
  | { unit: "hours"; count: number }
  | { unit: "days"; count: number };

export function elapsedSince(seconds: number, nowMs: number = Date.now()): Elapsed {
  return seconds ? elapsed(Math.max(0, Math.floor(nowMs / 1000) - seconds)) : { unit: "never" };
}

/** A gap in seconds, in the largest unit it fills. */
export function elapsed(gap: number): Exclude<Elapsed, { unit: "never" }> {
  if (gap < 60) return { unit: "justNow" };
  if (gap < 3600) return { unit: "minutes", count: Math.floor(gap / 60) };
  if (gap < 86_400) return { unit: "hours", count: Math.floor(gap / 3600) };
  return { unit: "days", count: Math.floor(gap / 86_400) };
}

/** Why the assistant is not looking, or when it last looked. */
export type LoopNote =
  | { kind: "buildNoMail" }
  | { kind: "assistantOff" }
  | { kind: "assistantNotReady" }
  | { kind: "googleSignIn" }
  | { kind: "googleNotBuilt" }
  | { kind: "agentOff" }
  | { kind: "agentNotSignedIn" }
  | { kind: "dailyCap"; limit: number }
  | { kind: "lastLooked"; ago: Elapsed }
  | { kind: "waitingFirstLook" }
  | { kind: "lastEnded"; error: string };

export function loopNote(status: AssistStatus): LoopNote {
  if (!status.built) return { kind: "buildNoMail" };
  if (!status.enabled) return { kind: "assistantOff" };
  if (!status.ready) return { kind: "assistantNotReady" };
  switch (status.lastError) {
    case "google_sign_in_again":
      return { kind: "googleSignIn" };
    case "google_not_built":
      return { kind: "googleNotBuilt" };
    case "agent_off":
      return { kind: "agentOff" };
    case "agent_not_signed_in":
      return { kind: "agentNotSignedIn" };
    case "daily_cap":
      return { kind: "dailyCap", limit: status.modelCallsMax ?? 200 };
    case null:
      return status.lastOkAt ? { kind: "lastLooked", ago: elapsedSince(status.lastOkAt) } : { kind: "waitingFirstLook" };
    default:
      return { kind: "lastEnded", error: status.lastError };
  }
}

function untilTomorrowMorning(): number {
  const at = new Date();
  at.setDate(at.getDate() + 1);
  at.setHours(8, 0, 0, 0);
  return Math.max(60, Math.floor((at.getTime() - Date.now()) / 1000));
}

/** Seconds for each snooze choice: an hour, until eight tomorrow morning, a week. */
export const snoozeSeconds = {
  hour: (): number => 3600,
  tomorrow: untilTomorrowMorning,
  week: (): number => 7 * 86_400,
};

/** The active items, read once: no poll and no status. `items` stays null until the list arrives. */
export function useActiveInbox(client: Pick<InboxClient, "list">) {
  const [items, setItems] = useState<InboxItem[] | null>(null);
  const [truncated, setTruncated] = useState(false);
  const [failed, setFailed] = useState(false);
  const host = useRef(client);
  useEffect(() => {
    let current = true;
    host.current
      .list("active")
      .then((answer) => {
        if (!current) return;
        setItems(answer.items);
        setTruncated(answer.truncated);
      })
      .catch(() => {
        if (current) setFailed(true);
      });
    return () => {
      current = false;
    };
  }, []);
  return { items, truncated, failed };
}

/** The inbox list for the chosen filter, the assistant's status, and the actions on an item. */
export function useInbox(client: InboxClient) {
  const [filter, setFilter] = useState<InboxFilter>("active");
  const [items, setItems] = useState<InboxItem[]>([]);
  const [truncated, setTruncated] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<InboxError | null>(null);
  // Kept apart from `error`: the read that follows an action must not erase why it failed.
  const [actionError, setActionError] = useState<InboxError | null>(null);
  const [status, setStatus] = useState<AssistStatus | null>(null);
  const [statusError, setStatusError] = useState<InboxError | null>(null);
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
        setError(inboxError(e));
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
        setStatusError(inboxError(e));
      });
  }, [client, filter]);

  useEffect(() => {
    setLoaded(false);
    setActionError(null);
    load();
    const timer = visibleInterval(load, REFRESH_MS);
    return () => clearVisibleInterval(timer);
  }, [load]);

  const run = (item: InboxItem, work: () => Promise<unknown>, done?: string) => {
    setBusy(item.id);
    setSnoozing(null);
    setNotice(null);
    setActionError(null);
    work()
      .then(() => {
        if (done) setNotice(done);
      })
      .catch((e: unknown) => setActionError(inboxError(e)))
      .finally(() => {
        setBusy(null);
        load();
      });
  };

  return {
    filter,
    setFilter,
    items,
    truncated,
    loaded,
    error: actionError ?? error,
    status,
    statusError,
    busy,
    notice,
    snoozing,
    setSnoozing,
    note: status ? loopNote(status) : null,
    act: (item: InboxItem, actionId: string, done: string) => run(item, () => client.act(item.id, actionId), done),
    snooze: (item: InboxItem, forSeconds: number) => run(item, () => client.snooze(item.id, forSeconds)),
    dismiss: (item: InboxItem) => run(item, () => client.dismiss(item.id)),
  };
}
