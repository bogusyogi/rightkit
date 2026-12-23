// Agent tasks: each record with what was asked, its status, result and effects, and one agent's transcript with its
// tasks. The host owns the commands, the words and the stylesheet for the `needs-*` classes.
import { useCallback, useEffect, useRef, useState } from "react";
import { Badge, Button, useTheme } from "@rightkit/react-shell/react";
import { errText } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "../visible.js";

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

export interface TaskLabels {
  reading: string;
  statusAccepted: string;
  statusCheckingResult: string;
  statusFinishing: string;
  statusStarting: string;
  statusWaitingForDevice: string;
  statusWaitingForEngine: string;
  taskAsked: string;
  taskCancel: string;
  taskCancelled: string;
  taskDone: string;
  taskEffects: string;
  taskFailed: string;
  taskNoEffects: string;
  taskNoThread: string;
  taskOn: (device: string) => string;
  taskResult: string;
  taskRunning: string;
  taskStatus: string;
  taskWaiting: string;
  tasksEmpty: string;
  tasksIntro: string;
  tasksLoadFailed: string;
}

export interface AgentLabels {
  agentNoMessages: string;
  agentReading: string;
  agentTranscript: string;
  agentYou: string;
  tasksHeading: string;
}

const REFRESH_MS = 5_000;
const PAGE_SIZE = 200;
const ENDED_STATUSES = new Set(["succeeded", "answered", "completed", "failed", "error", "cancelled"]);

function statusOf(row: TaskRow): string {
  return row.task?.status ?? row.task?.state ?? "";
}

export function statusLabel(status: string, t: TaskLabels): string {
  switch (status) {
    case "succeeded":
    case "answered":
    case "completed":
      return t.taskDone;
    case "failed":
    case "error":
      return t.taskFailed;
    case "cancelled":
      return t.taskCancelled;
    case "waiting_for_user":
    case "waiting_user":
    case "waiting-user":
      return t.taskWaiting;
    case "accepted":
      return t.statusAccepted;
    case "leased":
      return t.statusStarting;
    case "running":
      return t.taskRunning;
    case "waiting-device":
      return t.statusWaitingForDevice;
    case "cancel-requested":
      return t.statusFinishing;
    case "uncertain":
      return t.statusCheckingResult;
    case "":
      return t.statusWaitingForEngine;
    default:
      return status.replace(/[_-]/g, " ");
  }
}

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

function resultText(row: TaskRow): string | null {
  const text = row.task?.result?.text;
  if (typeof text === "string" && text.trim()) return text;
  const error = row.task?.error;
  if (typeof error === "string") return error;
  if (error && typeof error === "object") return error.message ?? error.code ?? null;
  return null;
}

function TaskRecord({ row, asked, onCancel, busy, labels: t, locale }: { row: TaskRow; asked: ThreadMessage | undefined; onCancel: (taskId: string) => void; busy: boolean; labels: TaskLabels; locale: () => string | undefined }) {
  const status = statusOf(row);
  const effects = row.task?.effects ?? [];
  const result = resultText(row);
  const open = Boolean(row.task) && row.task?.finished !== true && !ENDED_STATUSES.has(status);
  return (
    <article className="needs-record" aria-label={row.links.task_id}>
      <section>
        <h3>{t.taskAsked}</h3>
        <p className="needs-record__text">{asked ? asked.body : t.taskNoThread}</p>
        {asked && <p className="needs-muted">{new Date(asked.created_at_ms).toLocaleString(locale())}</p>}
      </section>
      <section>
        <h3>{t.taskStatus}</h3>
        <p>
          <Badge tone={status === "failed" || status === "error" ? "warn" : undefined}>{statusLabel(status, t)}</Badge>
          {row.links.runner ? <span className="needs-muted"> {t.taskOn(row.links.runner)}</span> : null}
        </p>
        {open && <Button size="sm" variant="secondary" disabled={busy} onClick={() => onCancel(row.links.task_id)}>{t.taskCancel}</Button>}
      </section>
      {result && (
        <section>
          <h3>{t.taskResult}</h3>
          <p className="needs-record__text">{result}</p>
        </section>
      )}
      <section>
        <h3>{t.taskEffects}</h3>
        {effects.length === 0 ? (
          <p className="needs-muted">{t.taskNoEffects}</p>
        ) : (
          <ul>
            {effects.map((effect, index) => (
              <li key={effect.effect_id ?? index}>
                <span>{effect.summary ?? effect.kind ?? ""}</span>
                {effect.state && <span className="needs-muted"> {effect.state}</span>}
              </li>
            ))}
          </ul>
        )}
      </section>
    </article>
  );
}

export function TaskRecordsView({ client, labels: t, locale }: { client: TaskClient; labels: TaskLabels; locale: () => string | undefined }) {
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
        setError(errText(e) || t.tasksLoadFailed);
        setLoaded(true);
      });
  }, [client, t]);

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

  return (
    <div className="needs-page">
      <div className="needs-page__content">
        <p className="needs-page__intro">{t.tasksIntro}</p>
        {error !== null && <p className="needs-error" role="alert">{error}</p>}
        {cancelError !== null && <p className="needs-error" role="alert">{cancelError}</p>}
        {!loaded && error === null && <p className="needs-muted">{t.reading}</p>}
        {loaded && error === null && rows.length === 0 && <p className="needs-muted">{t.tasksEmpty}</p>}
        <ul className="needs-list">
          {rows.map((row) => (
            <li key={row.links.task_id}>
              <TaskRecord row={row} asked={row.links.message_id ? messages[row.links.message_id] : undefined} onCancel={cancel} busy={busy} labels={t} locale={locale} />
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}


interface Cache {
  messages: ThreadMessage[];
  after: number;
  events: Record<string, { rows: TaskEvent[]; after: number }>;
}

interface Loaded {
  messages: ThreadMessage[];
  tasks: TaskRow[];
  events: Record<string, TaskEvent[]>;
}

async function readAgent(client: TaskClient, agentId: string, allAsksAgent: string, cache: Cache): Promise<Loaded> {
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
  const events: Loaded["events"] = {};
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

export function AgentView({ agentId, allAsksAgent, client, labels: t, className, locale }: {
  agentId: string;
  /** The agent whose page also lists every task that answers a message. */
  allAsksAgent: string;
  client: TaskClient;
  labels: TaskLabels & AgentLabels;
  className?: string;
  locale: () => string | undefined;
}) {
  const { resolved } = useTheme();
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [cancelError, setCancelError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const cache = useRef<Cache>({ messages: [], after: 0, events: {} });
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
        .catch((e: unknown) => { if (current) setError(errText(e) || t.tasksLoadFailed); })
        .finally(() => { reading.current = false; });
    };
    reload.current = load;
    load();
    const timer = visibleInterval(load, REFRESH_MS);
    return () => {
      current = false;
      clearVisibleInterval(timer);
    };
  }, [agentId, allAsksAgent, client, t]);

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

  const when = (ms: number) => new Date(ms).toLocaleString(locale());

  return (
    <main className={className ? `${className} needs-page` : "needs-page"} data-theme={resolved}>
      <div className="needs-page__content">
        {error !== null && <p className="needs-error" role="alert">{error}</p>}
        {cancelError !== null && <p className="needs-error" role="alert">{cancelError}</p>}
        {loaded === null && error === null && <p className="needs-muted" role="status">{t.agentReading}</p>}
        {loaded !== null && <>
          <h2>{t.agentTranscript}</h2>
          {loaded.messages.length === 0 && <p className="needs-muted">{t.agentNoMessages}</p>}
          <ul className="needs-list" role="log">
            {loaded.messages.map((message) => (
              <li key={message.message_id} className="needs-card">
                <span className="needs-muted">{message.author.kind === "person" ? t.agentYou : agentId} · {when(message.created_at_ms)}</span>
                <p className="needs-record__text">{message.body}</p>
              </li>
            ))}
          </ul>
          <h2>{t.tasksHeading}</h2>
          {loaded.tasks.length === 0 && <p className="needs-muted">{t.tasksEmpty}</p>}
          <ul className="needs-list">
            {loaded.tasks.map((row) => (
              <li key={row.links.task_id}>
                <TaskRecord row={row} asked={loaded.messages.find((message) => message.message_id === row.links.message_id)} onCancel={cancel} busy={busy} labels={t} locale={locale} />
                <ol>
                  {loaded.events[row.links.task_id]?.map((event) => (
                    <li key={event.seq} className="needs-muted">{when(event.at_ms)} · {statusLabel(event.status, t)}</li>
                  ))}
                </ol>
              </li>
            ))}
          </ul>
        </>}
      </div>
    </main>
  );
}
