// Agent tasks and the conversation they answer: the thread and task records the host reads, each task's status, result
// and whether it is still open, the tasks listed in full, and one agent's transcript with its tasks and their events.
// The host owns the commands; the screen owns the words, the markup and the stylesheet.
import { useCallback, useEffect, useRef, useState } from "react";
import { errText } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "./visible.js";

export interface ThreadMessage {
  message_id: string;
  order: number;
  author: { kind: "person" | "agent" | "system"; author_id: string };
  origin_device: string;
  body: string;
  task_id?: string | null;
  created_at_ms: number;
}

export interface ThreadPage {
  thread_id: string | null;
  device_id: string | null;
  last_order: number;
  messages: ThreadMessage[];
}

export interface TaskRow {
  links: { task_id: string; thread_id?: string | null; message_id?: string | null; origin_device?: string; runner?: string | null };
  task: TaskStatus | null;
}

export interface TaskStatus {
  task_id?: string;
  status?: string;
  state?: string;
  finished?: boolean;
  result?: { text?: string } | null;
  error?: { code?: string; message?: string } | string | null;
  effects?: TaskEffect[];
}

export interface TaskEffect {
  effect_id?: string;
  kind?: string;
  summary?: string;
  state?: string;
  at_ms?: number;
}

export interface TaskPage {
  tasks: TaskRow[];
  next: number;
}

export interface TaskEvent {
  seq: number;
  at_ms: number;
  status: string;
}

export interface TaskClient {
  list(after: number, limit: number): Promise<TaskPage>;
  events(taskId: string, after: number): Promise<{ events: TaskEvent[]; next: number }>;
  cancel(taskId: string): Promise<unknown>;
  read(after: number, limit: number): Promise<ThreadPage>;
}

const REFRESH_MS = 5_000;
const PAGE_SIZE = 200;

/** What a task is doing, whichever spelling the host used. */
export type TaskState =
  | "waitingForEngine" | "accepted" | "starting" | "running" | "waitingForUser" | "waitingForDevice" | "finishing" | "uncertain" | "done" | "failed" | "cancelled";

const TASK_STATES: Record<string, TaskState> = {
  "": "waitingForEngine",
  accepted: "accepted",
  leased: "starting",
  running: "running",
  waiting_for_user: "waitingForUser",
  waiting_user: "waitingForUser",
  "waiting-user": "waitingForUser",
  "waiting-device": "waitingForDevice",
  "cancel-requested": "finishing",
  uncertain: "uncertain",
  succeeded: "done",
  answered: "done",
  completed: "done",
  failed: "failed",
  error: "failed",
  cancelled: "cancelled",
};

/** The state a status stands for; null for one the page does not know. */
export const taskStateOf = (status: string): TaskState | null => (Object.hasOwn(TASK_STATES, status) ? TASK_STATES[status] : null);

/** The host's word for a status; an unknown one is shown as it was sent, with spaces. */
export function taskStateText(status: string, words: Record<TaskState, string>): string {
  const state = taskStateOf(status);
  return state ? words[state] : status.replace(/[_-]/g, " ");
}

/** The status a task row is in: the engine's status, else its state, else nothing. */
export function taskStatusOf(row: TaskRow): string {
  return row.task?.status ?? row.task?.state ?? "";
}

/** The text a task row shows as its result: the answer, else its error, else nothing. */
export function taskResultText(row: TaskRow): string | null {
  const text = row.task?.result?.text;
  if (typeof text === "string" && text.trim()) return text;
  const error = row.task?.error;
  if (typeof error === "string") return error;
  if (error && typeof error === "object") return error.message ?? error.code ?? null;
  return null;
}

/** Whether a task can still be cancelled: the engine knows it, it has not finished and its status has not ended. */
export function taskIsOpen(row: TaskRow): boolean {
  const state = taskStateOf(taskStatusOf(row));
  return Boolean(row.task) && row.task?.finished !== true && state !== "done" && state !== "failed" && state !== "cancelled";
}

/** Every task, read page by page; a task listed again replaces its earlier row. */
export async function allTasks(client: Pick<TaskClient, "list">): Promise<TaskRow[]> {
  const rows = new Map<string, TaskRow>();
  for (let after = 0; ;) {
    const page = await client.list(after, PAGE_SIZE);
    for (const row of page.tasks ?? []) {
      rows.delete(row.links.task_id);
      rows.set(row.links.task_id, row);
    }
    if (!(page.next > after)) return [...rows.values()];
    after = page.next;
  }
}

async function allMessages(client: Pick<TaskClient, "read">): Promise<Record<string, ThreadMessage>> {
  const byMessage: Record<string, ThreadMessage> = {};
  for (let after = 0; ;) {
    const page = await client.read(after, PAGE_SIZE);
    const messages = page.messages ?? [];
    for (const message of messages) byMessage[message.message_id] = message;
    const last = messages.reduce((order, message) => Math.max(order, message.order), after);
    if (!(last > after) || last >= page.last_order) return byMessage;
    after = last;
  }
}

export interface TasksState {
  rows: TaskRow[];
  messages: Record<string, ThreadMessage>;
  loaded: boolean;
  error: string | null;
  cancelError: string | null;
  busy: boolean;
  cancel: (taskId: string) => void;
}

/** The task records screen's state: every task with the message it answers, read on an interval, and cancelling one. */
export function useTaskRecords({ client, tasksLoadFailed }: { client: TaskClient; tasksLoadFailed: string }): TasksState {
  const [rows, setRows] = useState<TaskRow[]>([]);
  const [messages, setMessages] = useState<Record<string, ThreadMessage>>({});
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [cancelError, setCancelError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const latest = useRef(0);

  const load = useCallback(() => {
    const ticket = ++latest.current;
    Promise.all([allTasks(client), allMessages(client).catch((): Record<string, ThreadMessage> => ({}))])
      .then(([tasks, byMessage]) => {
        if (ticket !== latest.current) return;
        setMessages(byMessage);
        setRows(tasks.reverse());
        setError(null);
        setLoaded(true);
      })
      .catch((e: unknown) => {
        if (ticket !== latest.current) return;
        setRows([]);
        setError(errText(e) || tasksLoadFailed);
        setLoaded(true);
      });
  }, [client, tasksLoadFailed]);

  useEffect(() => {
    load();
    const timer = visibleInterval(load, REFRESH_MS);
    return () => clearVisibleInterval(timer);
  }, [load]);

  const cancel = (taskId: string) => {
    setBusy(true);
    setCancelError(null);
    client.cancel(taskId)
      .catch((e: unknown) => setCancelError(errText(e)))
      .finally(() => {
        setBusy(false);
        load();
      });
  };

  return { rows, messages, loaded, error, cancelError, busy, cancel };
}

interface AgentCache {
  messages: ThreadMessage[];
  after: number;
  events: Record<string, { rows: TaskEvent[]; after: number }>;
}

export interface AgentLoaded {
  messages: ThreadMessage[];
  tasks: TaskRow[];
  events: Record<string, TaskEvent[]>;
}

async function readAgent(client: TaskClient, agentId: string, allAsksAgent: string, cache: AgentCache): Promise<AgentLoaded> {
  for (;;) {
    const page = await client.read(cache.after, PAGE_SIZE);
    const fresh = page.messages.filter((message) => message.order > cache.after);
    if (fresh.length === 0) break;
    cache.messages.push(...fresh);
    cache.after = fresh[fresh.length - 1].order;
    if (cache.after >= page.last_order) break;
  }
  const own = cache.messages.filter((message) => message.author.kind === "agent" && message.author.author_id === agentId);
  const answered = new Set(own.map((message) => message.task_id));
  const tasks = (await allTasks(client)).filter((row) => answered.has(row.links.task_id) || (agentId === allAsksAgent && !!row.links.message_id));
  const taskIds = new Set(tasks.map((row) => row.links.task_id));
  const askIds = new Set(tasks.map((row) => row.links.message_id));
  const events: AgentLoaded["events"] = {};
  for (const row of tasks) {
    if (!row.task) continue;
    const id = row.links.task_id;
    const held = (cache.events[id] ??= { rows: [], after: 0 });
    for (;;) {
      const page = await client.events(id, held.after);
      if (page.events.length === 0 || page.next <= held.after) break;
      held.rows.push(...page.events);
      held.after = page.next;
    }
    events[id] = [...held.rows];
  }
  const messages = cache.messages.filter((message) => message.author.kind === "agent"
    ? message.author.author_id === agentId
    : message.author.kind === "person" && (askIds.has(message.message_id) || (!!message.task_id && (taskIds.has(message.task_id) || answered.has(message.task_id)))));
  return { messages, tasks: tasks.reverse(), events };
}

export interface AgentState {
  loaded: AgentLoaded | null;
  error: string | null;
  cancelError: string | null;
  busy: boolean;
  cancel: (taskId: string) => void;
}

/**
 * One agent's page: its transcript and the tasks that answer its messages, with each task's events. The agent named
 * `allAsksAgent` also lists every task that answers a message.
 */
export function useAgentRecords({ agentId, allAsksAgent, client, tasksLoadFailed }: {
  agentId: string;
  allAsksAgent: string;
  client: TaskClient;
  tasksLoadFailed: string;
}): AgentState {
  const [loaded, setLoaded] = useState<AgentLoaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [cancelError, setCancelError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const cache = useRef<AgentCache>({ messages: [], after: 0, events: {} });
  const reading = useRef(false);
  const reload = useRef(() => {});

  useEffect(() => {
    let current = true;
    const load = () => {
      if (reading.current) return;
      reading.current = true;
      readAgent(client, agentId, allAsksAgent, cache.current)
        .then((next) => {
          if (!current) return;
          setLoaded(next);
          setError(null);
        })
        .catch((e: unknown) => { if (current) setError(errText(e) || tasksLoadFailed); })
        .finally(() => { reading.current = false; });
    };
    reload.current = load;
    load();
    const timer = visibleInterval(load, REFRESH_MS);
    return () => {
      current = false;
      clearVisibleInterval(timer);
    };
  }, [agentId, allAsksAgent, client, tasksLoadFailed]);

  const cancel = (taskId: string) => {
    setBusy(true);
    setCancelError(null);
    client.cancel(taskId)
      .catch((e: unknown) => setCancelError(errText(e)))
      .finally(() => {
        setBusy(false);
        reload.current();
      });
  };

  return { loaded, error, cancelError, busy, cancel };
}
