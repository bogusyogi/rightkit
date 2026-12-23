// One conversation with the agent: the thread's tail, sending a question and trying it again, and each task's
// progress until its answer arrives. The host owns the commands, words and classes.
import { useCallback, useEffect, useId, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { clearVisibleInterval, visibleInterval } from "../visible.js";
import type { ThreadMessage, ThreadPage } from "./TaskRecords.js";

export interface AskReceipt {
  task_id: string;
}

export interface AskTaskResult {
  task_id: string;
  status: string;
  finished: boolean;
  result: { text?: string } | null;
  error: { code?: string; message?: string } | string | null;
}

interface PendingAsk {
  requestId: string;
  prompt: string;
  error: string | null;
}

interface TaskProgress {
  status: string | null;
  finished: boolean;
  answer: string | null;
  error: string | null;
}

export interface AskClient {
  read(after: number, limit: number): Promise<ThreadPage>;
  ask(prompt: string, requestId: string): Promise<AskReceipt>;
  result(taskId: string): Promise<AskTaskResult>;
  devices(): Promise<{ devices: { deviceId: string; name: string }[] }>;
}

export interface AskLabels {
  ask: string;
  askLabel: string;
  checkAgain: string;
  composerHint: string;
  conversationAriaLabel: string;
  emptyConversationTitle: string;
  fromDevice: (device: string) => string;
  fromOtherDevice: string;
  fromThisComputer: string;
  loadingConversation: string;
  noActionsFromBox: string;
  pendingStatus: (status: string) => string;
  questionPlaceholder: string;
  questionTooLong: string;
  requestCouldNotBeCompleted: string;
  sending: string;
  sendingQuestion: string;
  statusAccepted: string;
  statusAnswered: string;
  statusCancelled: string;
  statusCheckingResult: string;
  statusCouldNotAnswer: string;
  statusFinishing: string;
  statusStarting: string;
  statusWaitingForDevice: string;
  statusWaitingForEngine: string;
  statusWaitingForYou: string;
  statusWorking: string;
  taskFinishedWithoutAnswer: string;
  taskReceiptMissing: string;
  taskResultIncomplete: string;
  threadOffline: string;
  trySendingAgain: string;
  writeQuestionFirst: string;
}

export interface AskClassNames {
  root?: string;
  error?: string;
  textButton?: string;
  thread?: string;
  state?: string;
  empty?: string;
  exchange?: string;
  ownBubble?: string;
  reply?: string;
  answer?: string;
  composer?: string;
  label?: string;
  foot?: string;
  secondary?: string;
  send?: string;
  status?: string;
  ownStatus?: string;
}

const THREAD_SHOWN = 80;
const THREAD_PAGE = 200;
const MAX_QUESTION_BYTES = 4096;
const QUESTION_POLL_MS = 1800;

function newRequestId(): string {
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

function errorText(value: unknown, fallback: string): string {
  if (typeof value === "string" && value.trim()) return value;
  if (value && typeof value === "object") {
    const candidate = value as { message?: unknown; code?: unknown };
    if (typeof candidate.message === "string" && candidate.message.trim()) return candidate.message;
    if (typeof candidate.code === "string" && candidate.code.trim()) return candidate.code;
  }
  return fallback;
}

function taskStateLabel(status: string | null, t: AskLabels): string {
  if (!status) return t.statusWaitingForEngine;
  const labels: Record<string, string> = {
    accepted: t.statusAccepted,
    leased: t.statusStarting,
    running: t.statusWorking,
    "waiting-user": t.statusWaitingForYou,
    "waiting-device": t.statusWaitingForDevice,
    "cancel-requested": t.statusFinishing,
    uncertain: t.statusCheckingResult,
    succeeded: t.statusAnswered,
    failed: t.statusCouldNotAnswer,
    cancelled: t.statusCancelled,
  };
  return Object.hasOwn(labels, status) ? labels[status] : status.replace(/[_-]/g, " ");
}

async function readThreadTail(client: AskClient, lastOrder: number): Promise<ThreadPage> {
  const after = Math.max(0, lastOrder - THREAD_SHOWN);
  const page = await client.read(after, THREAD_PAGE);
  return page.last_order - THREAD_SHOWN > after ? client.read(page.last_order - THREAD_SHOWN, THREAD_PAGE) : page;
}

export function AskConversation({ client, labels: t, classNames: c = {}, locale }: {
  client: AskClient;
  labels: AskLabels;
  classNames?: AskClassNames;
  locale: () => string | undefined;
}) {
  const inputId = useId();
  const hintId = useId();
  const [draft, setDraft] = useState("");
  const [thread, setThread] = useState<ThreadMessage[] | null>(null);
  const [pending, setPending] = useState<PendingAsk[]>([]);
  const [tasks, setTasks] = useState<Record<string, TaskProgress>>({});
  const [thisDevice, setThisDevice] = useState<string | null>(null);
  const [deviceNames, setDeviceNames] = useState<Record<string, string>>({});
  const [readError, setReadError] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [isSubmitting, setIsSubmitting] = useState(false);
  const endRef = useRef<HTMLDivElement>(null);
  const submitting = useRef(false);
  const reading = useRef(false);
  const sending = useRef(new Set<string>());
  const lastOrder = useRef(0);
  const finished = useRef(new Set<string>());

  const refresh = useCallback(async () => {
    if (reading.current) return;
    reading.current = true;
    try {
      const page = await readThreadTail(client, lastOrder.current);
      lastOrder.current = page.last_order;
      const shown = page.messages.slice(-THREAD_SHOWN);
      setThread(shown);
      setThisDevice(page.device_id);
      setReadError(null);
      setPending((current) => current.filter((ask) => ask.error !== null || !shown.some((message) => message.message_id === ask.requestId)));
      const replied = new Set(shown.filter((message) => message.author.kind !== "person").map((message) => message.task_id));
      const waiting = shown.flatMap((message) => message.author.kind === "person" && message.task_id && !replied.has(message.task_id) && !finished.current.has(message.task_id) ? [message.task_id] : []);
      await Promise.all(waiting.map(async (taskId) => {
        try {
          const response = await client.result(taskId);
          if (!response || response.task_id !== taskId || typeof response.finished !== "boolean") {
            throw new Error(t.taskResultIncomplete);
          }
          const answer = response.result && typeof response.result.text === "string" ? response.result.text.trim() : "";
          const error = response.error ? errorText(response.error, t.requestCouldNotBeCompleted) : null;
          if (response.finished) finished.current.add(taskId);
          setTasks((current) => ({
            ...current,
            [taskId]: {
              status: response.status,
              finished: response.finished,
              answer: answer || null,
              error: error || (response.finished && !answer ? t.taskFinishedWithoutAnswer : null),
            },
          }));
        } catch (error) {
          setTasks((current) => ({
            ...current,
            [taskId]: { status: null, finished: false, answer: null, error: errorText(error, t.requestCouldNotBeCompleted) },
          }));
        }
      }));
    } catch (error) {
      setReadError(errorText(error, t.requestCouldNotBeCompleted));
    } finally {
      reading.current = false;
    }
  }, [client, t]);

  useEffect(() => {
    void refresh();
    const timer = visibleInterval(() => void refresh(), QUESTION_POLL_MS);
    return () => clearVisibleInterval(timer);
  }, [refresh]);

  const unnamedDevices = [...new Set((thread ?? []).map((message) => message.origin_device))].filter((id) => id !== thisDevice && !Object.hasOwn(deviceNames, id)).sort().join(" ");
  useEffect(() => {
    if (!unnamedDevices) return;
    client.devices()
      .then((result) => setDeviceNames(Object.fromEntries(result.devices.filter((device) => device.deviceId && device.name).map((device) => [device.deviceId, device.name]))))
      .catch(() => setDeviceNames({}));
  }, [client, unnamedDevices]);

  const lastId = thread?.[thread.length - 1]?.message_id;
  useEffect(() => {
    if (lastId || pending.length > 0) endRef.current?.scrollIntoView({ block: "nearest" });
  }, [lastId, pending.length]);

  const send = useCallback(async (requestId: string, prompt: string) => {
    if (sending.current.has(requestId)) return;
    sending.current.add(requestId);
    setPending((current) => [...current.filter((ask) => ask.requestId !== requestId), { requestId, prompt, error: null }]);
    try {
      const receipt = await client.ask(prompt, requestId);
      if (!receipt || typeof receipt.task_id !== "string" || receipt.task_id.length === 0) {
        throw new Error(t.taskReceiptMissing);
      }
      void refresh();
    } catch (error) {
      const message = errorText(error, t.requestCouldNotBeCompleted);
      setPending((current) => [...current.filter((ask) => ask.requestId !== requestId), { requestId, prompt, error: message }]);
    } finally {
      sending.current.delete(requestId);
    }
  }, [client, refresh, t]);

  const submit = useCallback(async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (submitting.current) return;
    const prompt = draft.trim();
    if (!prompt) {
      setFormError(t.writeQuestionFirst);
      return;
    }
    const byteLength = new TextEncoder().encode(prompt).length;
    if (byteLength > MAX_QUESTION_BYTES) {
      setFormError(t.questionTooLong);
      return;
    }
    submitting.current = true;
    setIsSubmitting(true);
    setFormError(null);
    setDraft("");
    try {
      await send(newRequestId().toLowerCase(), prompt);
    } finally {
      submitting.current = false;
      setIsSubmitting(false);
    }
  }, [draft, send, t]);

  function onComposerKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (!event.nativeEvent.isComposing && (event.metaKey || event.ctrlKey) && event.key === "Enter") {
      event.preventDefault();
      event.currentTarget.form?.requestSubmit();
    }
  }

  function deviceLabel(id: string): string {
    if (id === thisDevice) return t.fromThisComputer;
    return Object.hasOwn(deviceNames, id) ? t.fromDevice(deviceNames[id]) : t.fromOtherDevice;
  }

  const replied = new Set((thread ?? []).filter((message) => message.author.kind !== "person").map((message) => message.task_id));
  const unposted = pending.filter((ask) => !thread?.some((message) => message.message_id === ask.requestId));

  function sendState(ask: PendingAsk) {
    if (ask.error === null) return <p className={c.state} role="status">{t.sendingQuestion}</p>;
    return <div className={c.reply}>
      <p className={c.state} role="alert">{ask.error}</p>
      <button type="button" className={c.textButton} onClick={() => void send(ask.requestId, ask.prompt)}>{t.trySendingAgain}</button>
    </div>;
  }

  return <section className={c.root} aria-label={t.conversationAriaLabel}>
    {readError !== null && <div role="alert">
      <p className={c.error}>{t.threadOffline} {readError}</p>
      <button type="button" className={c.textButton} onClick={() => void refresh()}>{t.checkAgain}</button>
    </div>}
    <div className={c.thread} role="log" aria-live="polite" aria-relevant="additions text">
      {thread === null && readError === null && <p className={c.state} role="status">{t.loadingConversation}</p>}
      {thread?.length === 0 && unposted.length === 0 && <div className={c.empty}>
        <p>{t.emptyConversationTitle}</p>
        <span>{t.noActionsFromBox}</span>
      </div>}
      {thread?.map((message) => {
        const person = message.author.kind === "person";
        const failedSend = pending.find((ask) => ask.requestId === message.message_id && ask.error !== null);
        const task = person && message.task_id && !replied.has(message.task_id) ? tasks[message.task_id] : undefined;
        return <article className={c.exchange} key={message.message_id}>
          {person
            ? <div className={c.ownBubble}><p>{message.body}</p></div>
            : <div className={c.reply}><p className={c.answer}>{message.body}</p></div>}
          <p className={person ? c.ownStatus : c.status}>{deviceLabel(message.origin_device)} · {new Date(message.created_at_ms).toLocaleString(locale())}</p>
          {failedSend && sendState(failedSend)}
          {task && <div className={c.reply}>
            {task.answer ? <p className={c.answer}>{task.answer}</p> : task.error
              ? <p className={c.state} role="alert">{task.error}</p>
              : <p className={c.state} role="status">{t.pendingStatus(taskStateLabel(task.status, t))}</p>}
          </div>}
        </article>;
      })}
      {unposted.map((ask) => <article className={c.exchange} key={ask.requestId}>
        <div className={c.ownBubble}><p>{ask.prompt}</p></div>
        {sendState(ask)}
      </article>)}
      <div ref={endRef} />
    </div>
    <form className={c.composer} onSubmit={(event) => void submit(event)}>
      <label className={c.label} htmlFor={inputId}>{t.askLabel}</label>
      <textarea
        id={inputId}
        value={draft}
        onChange={(event) => { setDraft(event.target.value); setFormError(null); }}
        onKeyDown={onComposerKeyDown}
        placeholder={t.questionPlaceholder}
        rows={3}
        aria-describedby={hintId}
      />
      <div className={c.foot}>
        <span id={hintId} className={c.secondary}>{t.composerHint}</span>
        <button type="submit" className={c.send} disabled={!draft.trim() || isSubmitting}>
          {isSubmitting ? t.sending : t.ask} <span aria-hidden="true">↑</span>
        </button>
      </div>
      {formError && <p className={c.error} role="alert">{formError}</p>}
    </form>
  </section>;
}
