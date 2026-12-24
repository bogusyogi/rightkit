// One conversation with the agent: the thread's tail, sending a question and trying it again, and each task's progress
// until its answer arrives, with the devices the messages came from named. The host owns the commands and the devices
// it can name; the screen owns the words the errors fall back to, the markup and the classes.
import { useCallback, useEffect, useRef, useState, type Dispatch, type FormEvent, type KeyboardEvent, type SetStateAction } from "react";
import { clearVisibleInterval, visibleInterval } from "./visible.js";
import type { ThreadMessage, ThreadPage } from "./taskRecords.js";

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

export interface AskClient {
  read(after: number, limit: number): Promise<ThreadPage>;
  ask(prompt: string, requestId: string): Promise<AskReceipt>;
  result(taskId: string): Promise<AskTaskResult>;
  devices(): Promise<{ devices: { deviceId: string; name: string }[] }>;
}

/** The fallback words the state puts in an error it could not name itself. */
export interface AskWords {
  questionTooLong: string;
  requestCouldNotBeCompleted: string;
  taskFinishedWithoutAnswer: string;
  taskReceiptMissing: string;
  taskResultIncomplete: string;
  writeQuestionFirst: string;
}

export interface PendingAsk {
  requestId: string;
  prompt: string;
  error: string | null;
}

export interface TaskProgress {
  status: string | null;
  finished: boolean;
  answer: string | null;
  error: string | null;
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

async function readThreadTail(client: AskClient, lastOrder: number): Promise<ThreadPage> {
  const after = Math.max(0, lastOrder - THREAD_SHOWN);
  const page = await client.read(after, THREAD_PAGE);
  return page.last_order - THREAD_SHOWN > after ? client.read(page.last_order - THREAD_SHOWN, THREAD_PAGE) : page;
}

export interface AskState {
  draft: string;
  changeDraft: (value: string) => void;
  thread: ThreadMessage[] | null;
  readError: string | null;
  pending: PendingAsk[];
  /** Questions sent here that the thread does not show yet. */
  unposted: PendingAsk[];
  tasks: Record<string, TaskProgress>;
  /** The task ids that an agent has answered. */
  replied: Set<string | null | undefined>;
  thisDevice: string | null;
  deviceNames: Record<string, string>;
  formError: string | null;
  isSubmitting: boolean;
  refresh: () => Promise<void>;
  /** Sends a question again under the same request id, or sends a new one. */
  send: (requestId: string, prompt: string) => Promise<void>;
  submit: (event: FormEvent<HTMLFormElement>) => Promise<void>;
  setFormError: Dispatch<SetStateAction<string | null>>;
}

/** One conversation with the agent: its thread, the questions sent, and the progress of each task until it answers. */
export function useAskConversation({ client, words: t }: { client: AskClient; words: AskWords }): AskState {
  const [draft, setDraft] = useState("");
  const [thread, setThread] = useState<ThreadMessage[] | null>(null);
  const [pending, setPending] = useState<PendingAsk[]>([]);
  const [tasks, setTasks] = useState<Record<string, TaskProgress>>({});
  const [thisDevice, setThisDevice] = useState<string | null>(null);
  const [deviceNames, setDeviceNames] = useState<Record<string, string>>({});
  const [readError, setReadError] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [isSubmitting, setIsSubmitting] = useState(false);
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

  const replied = new Set((thread ?? []).filter((message) => message.author.kind !== "person").map((message) => message.task_id));
  const unposted = pending.filter((ask) => !thread?.some((message) => message.message_id === ask.requestId));

  return {
    draft,
    changeDraft: (value: string) => {
      setDraft(value);
      setFormError(null);
    },
    thread,
    readError,
    pending,
    unposted,
    tasks,
    replied,
    thisDevice,
    deviceNames,
    formError,
    isSubmitting,
    refresh,
    send,
    submit,
    setFormError,
  };
}

/** One question and its answer, without a thread: `failed` when it was not taken, could not be read or came back empty. */
export function useSingleAsk(client: Pick<AskClient, "ask" | "result">) {
  const latest = useRef(client);
  latest.current = client;
  const [text, setText] = useState("");
  const [taskId, setTaskId] = useState<string | null>(null);
  const [answer, setAnswer] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (!taskId) return;
    let live = true;
    const settle = (reply?: string) => {
      if (reply) setAnswer(reply);
      else setFailed(true);
      setTaskId(null);
    };
    const timer = window.setInterval(() => {
      void latest.current.result(taskId)
        .then((response) => { if (live && response.finished) settle(response.result?.text?.trim()); })
        .catch(() => { if (live) settle(); });
    }, QUESTION_POLL_MS);
    return () => {
      live = false;
      window.clearInterval(timer);
    };
  }, [taskId]);
  const ask = () => {
    const prompt = text.trim();
    if (!prompt || taskId) return;
    setAnswer(null);
    setFailed(false);
    void latest.current.ask(prompt, newRequestId()).then((receipt) => setTaskId(receipt.task_id)).catch(() => setFailed(true));
  };
  return { text, setText, asking: taskId !== null, canAsk: text.trim() !== "" && taskId === null, answer, failed, ask };
}

/** Where a message was sent from: this device, one whose name is known, or another. */
export function messageOrigin(state: Pick<AskState, "thisDevice" | "deviceNames">, id: string): { kind: "here" | "other" } | { kind: "named"; name: string } {
  if (id === state.thisDevice) return { kind: "here" };
  return Object.hasOwn(state.deviceNames, id) ? { kind: "named", name: state.deviceNames[id] } : { kind: "other" };
}

/** What still hangs on a message: its send that failed, and its task while no agent has replied to it. */
export function messageProgress(state: Pick<AskState, "pending" | "replied" | "tasks">, message: ThreadMessage): { failedSend?: PendingAsk; task?: TaskProgress } {
  return {
    failedSend: state.pending.find((ask) => ask.requestId === message.message_id && ask.error !== null),
    task: message.author.kind === "person" && message.task_id && !state.replied.has(message.task_id) ? state.tasks[message.task_id] : undefined,
  };
}

/** Ctrl+Enter or Cmd+Enter submits the form of a text area. */
export function submitOnModEnter(event: KeyboardEvent<HTMLTextAreaElement>): void {
  if (event.nativeEvent.isComposing || !(event.metaKey || event.ctrlKey) || event.key !== "Enter") return;
  event.preventDefault();
  event.currentTarget.form?.requestSubmit();
}
