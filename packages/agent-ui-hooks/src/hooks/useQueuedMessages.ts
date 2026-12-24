import { useCallback, useEffect, useRef, useState } from "react";
import type { Dispatch, SetStateAction } from "react";
import { permissionModeSettled, sendMessage, steerMessage } from "@rightkit/agent-ui-core/lib/daemon";
import type { Attachment, PermissionMode } from "@rightkit/agent-ui-core/lib/daemon";
import { removeStored, reportFailure, writeStored } from "@rightkit/agent-ui-core/lib/failures";
import { DaemonApiError } from "@rightkit/agent-ui-core/lib/generated/daemon-openapi";
import type { DaemonConfig, TranscriptMessage } from "@rightkit/agent-ui-core/lib/types";
import type { ReferenceMeta } from "@rightkit/agent-ui-core/lib/types/references";

export interface QueuedMessage {
  id: string;
  nonce: string;
  text: string;
  attachments?: Attachment[];
  references?: ReferenceMeta[];
  held?: boolean;
}

type QueueStore = Record<string, QueuedMessage[]>;

const STORAGE_KEY = "cr.queuedMessages.v1";
const EMPTY: QueuedMessage[] = [];
const BUSY_STATUS = 409;
const BUSY_RETRIES = 5;
const BUSY_RETRY_BASE_MS = 1_000;

interface UseQueuedMessagesOptions {
  config: DaemonConfig | null;
  sessionId: string | null;
  readySessionId: string | null;
  isWorking: boolean;
  hasPendingApproval: boolean;
  /** No longer read: only the mode picker writes a session's permission mode. */
  permissionMode?: PermissionMode | null;
  messages: TranscriptMessage[];
  addPendingUserNonce: (nonce: string) => void;
  dropPendingUserNonce: (nonce: string) => boolean;
  formatError: (error: unknown, fallback: string) => string;
  onEditQueuedMessage: (message: QueuedMessage) => void;
  onMessagesChanged: Dispatch<SetStateAction<TranscriptMessage[]>>;
  onStatus: (status: string) => void;
  onWorking: (working: boolean) => void;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isAttachment(value: unknown): value is Attachment {
  return (
    isRecord(value) &&
    value.type === "image" &&
    typeof value.id === "string" &&
    typeof value.data === "string" &&
    typeof value.mimeType === "string"
  );
}

function isReferenceMeta(value: unknown): value is ReferenceMeta {
  return isRecord(value) && typeof value.id === "string";
}

function listOf<T>(value: unknown, guard: (item: unknown) => item is T): T[] | null {
  if (value === undefined) return [];
  if (!Array.isArray(value)) return null;
  const items: unknown[] = value;
  if (!items.every(guard)) return null;
  return items;
}

function restoreMessage(value: unknown): QueuedMessage | null {
  if (!isRecord(value)) return null;
  const { id, nonce, text } = value;
  if (typeof id !== "string" || typeof nonce !== "string" || typeof text !== "string") return null;
  const attachments = listOf(value.attachments, isAttachment);
  const references = listOf(value.references, isReferenceMeta);
  if (!attachments || !references) return null;
  return { id, nonce, text, attachments, references, held: true };
}

function restoreQueues(raw: unknown): QueueStore {
  const store: QueueStore = {};
  if (!isRecord(raw)) return store;
  for (const [sessionId, list] of Object.entries(raw)) {
    if (!sessionId || !Array.isArray(list)) continue;
    const items: unknown[] = list;
    const messages: QueuedMessage[] = [];
    for (const item of items) {
      const message = restoreMessage(item);
      if (message) messages.push(message);
    }
    if (messages.length > 0) store[sessionId] = messages;
  }
  return store;
}

function loadQueues(): QueueStore {
  let raw: string | null;
  try {
    raw = localStorage.getItem(STORAGE_KEY);
  } catch {
    reportFailure(`storage_read:${STORAGE_KEY}`, "storage");
    return {};
  }
  if (!raw) return {};
  try {
    return restoreQueues(JSON.parse(raw));
  } catch {
    return {};
  }
}

function withSession(
  store: QueueStore,
  sessionId: string,
  messages: QueuedMessage[],
): QueueStore {
  const next = { ...store };
  if (messages.length === 0) delete next[sessionId];
  else next[sessionId] = messages;
  return next;
}

function withFlights(store: QueueStore, flights: Record<string, QueuedMessage>): QueueStore {
  let next = store;
  for (const [sessionId, message] of Object.entries(flights)) {
    next = withSession(next, sessionId, [message, ...(next[sessionId] ?? [])]);
  }
  return next;
}

function createQueued(
  text: string,
  attachments: Attachment[],
  references: ReferenceMeta[],
): QueuedMessage {
  const nonce = crypto.randomUUID();
  return { id: `queued-${nonce}`, nonce, text, attachments, references };
}

export function useQueuedMessages({
  config,
  sessionId,
  readySessionId,
  isWorking,
  hasPendingApproval,
  messages,
  addPendingUserNonce,
  dropPendingUserNonce,
  formatError,
  onEditQueuedMessage,
  onMessagesChanged,
  onStatus,
  onWorking,
}: UseQueuedMessagesOptions) {
  const [queues, setQueues] = useState<QueueStore>(loadQueues);
  const [settledCount, setSettledCount] = useState(0);
  const queuesRef = useRef<QueueStore>(queues);
  queuesRef.current = queues;
  const sessionRef = useRef<string | null>(sessionId);
  sessionRef.current = sessionId;
  const workingRef = useRef(isWorking);
  workingRef.current = isWorking;
  const flightsRef = useRef<Record<string, QueuedMessage>>({});
  const blockedRef = useRef(new Set<string>());
  const retriesRef = useRef(new Map<string, number>());
  const retryTimersRef = useRef(new Map<string, number>());
  const forgottenRef = useRef(new Set<string>());
  const queuedMessages = sessionId ? (queues[sessionId] ?? EMPTY) : EMPTY;

  const queueMessage = useCallback(
    (text: string, attachments: Attachment[] = [], references: ReferenceMeta[] = []) => {
      if (!sessionId) {
        onStatus("Open a session before queueing a message");
        return;
      }
      const message = createQueued(text, attachments, references);
      setQueues((prev) => withSession(prev, sessionId, [...(prev[sessionId] ?? []), message]));
    },
    [onStatus, sessionId],
  );

  const steerQueued = useCallback(
    async (id: string) => {
      if (!config || !sessionId) return;
      const msg = (queuesRef.current[sessionId] ?? []).find((message) => message.id === id);
      if (!msg) return;
      const carriesFiles = Boolean(msg.attachments?.length || msg.references?.length);
      if (!isWorking || carriesFiles) {
        blockedRef.current.delete(sessionId);
        retriesRef.current.delete(msg.nonce);
        setQueues((prev) =>
          withSession(prev, sessionId, [
            { ...msg, held: false },
            ...(prev[sessionId] ?? []).filter((message) => message.id !== id),
          ]),
        );
        if (isWorking) {
          onStatus("Attachments and references stay queued until the current run finishes");
        }
        return;
      }
      try {
        await permissionModeSettled(sessionId);
      } catch (err) {
        // Held, as after a failed send: the queue would send it in the old mode.
        setQueues((prev) =>
          withSession(
            prev,
            sessionId,
            (prev[sessionId] ?? []).map((message) => ({ ...message, held: true })),
          ),
        );
        onStatus(formatError(err, "Steer failed"));
        return;
      }
      // The wait has no time limit: the message may be gone by now, or the run over.
      const queue = queuesRef.current[sessionId] ?? [];
      if (!queue.some((message) => message.id === id)) return;
      if (sessionRef.current !== sessionId || !workingRef.current) return;
      const rest = queue.filter((message) => message.id !== id);
      // Out of the ref at once, so a second press that waited too does not send it again.
      queuesRef.current = withSession(queuesRef.current, sessionId, rest);
      setQueues((prev) =>
        withSession(
          prev,
          sessionId,
          (prev[sessionId] ?? []).filter((message) => message.id !== id),
        ),
      );
      try {
        await steerMessage(config, sessionId, msg.text);
      } catch (err) {
        setQueues((prev) => withSession(prev, sessionId, [msg, ...(prev[sessionId] ?? [])]));
        onStatus(formatError(err, "Steer failed"));
      }
    },
    [config, formatError, isWorking, onStatus, sessionId],
  );

  const editQueued = useCallback(
    (id: string) => {
      if (!sessionId) return;
      const msg = (queuesRef.current[sessionId] ?? []).find((message) => message.id === id);
      if (!msg) return;
      blockedRef.current.delete(sessionId);
      setQueues((prev) =>
        withSession(
          prev,
          sessionId,
          (prev[sessionId] ?? []).filter((message) => message.id !== id),
        ),
      );
      onEditQueuedMessage(msg);
    },
    [onEditQueuedMessage, sessionId],
  );

  const deleteQueued = useCallback(
    (id: string) => {
      if (!sessionId) return;
      blockedRef.current.delete(sessionId);
      setQueues((prev) =>
        withSession(
          prev,
          sessionId,
          (prev[sessionId] ?? []).filter((message) => message.id !== id),
        ),
      );
    },
    [sessionId],
  );

  useEffect(() => {
    void settledCount;
    const store = withFlights(queues, flightsRef.current);
    if (Object.keys(store).length === 0) removeStored(STORAGE_KEY);
    else writeStored(STORAGE_KEY, JSON.stringify(store));
  }, [queues, settledCount]);

  useEffect(() => {
    const timers = retryTimersRef.current;
    return () => {
      for (const timer of timers.values()) window.clearTimeout(timer);
      timers.clear();
    };
  }, []);

  useEffect(() => {
    if (!sessionId || !queues[sessionId]) return;
    const delivered = new Set<string>();
    for (const row of messages) {
      if (row.$kind === "user" && row.nonce) delivered.add(row.nonce);
    }
    if (!queues[sessionId].some((message) => delivered.has(message.nonce))) return;
    setQueues((prev) =>
      withSession(
        prev,
        sessionId,
        (prev[sessionId] ?? []).filter((message) => !delivered.has(message.nonce)),
      ),
    );
  }, [messages, queues, sessionId]);

  const forgetSession = useCallback((id: string) => {
    blockedRef.current.delete(id);
    forgottenRef.current.add(id);
    setQueues((prev) => (id in prev ? withSession(prev, id, []) : prev));
  }, []);

  useEffect(() => {
    void settledCount;
    if (isWorking || hasPendingApproval || !config || !sessionId) return;
    if (readySessionId !== sessionId) return;
    if (sessionId in flightsRef.current || blockedRef.current.has(sessionId)) return;
    const next = (queues[sessionId] ?? EMPTY).find((message) => !message.held);
    if (!next) return;
    const activeConfig = config;
    const sid = sessionId;
    const localId = `q-${next.id}`;
    const attachments = next.attachments?.length ? next.attachments : undefined;
    const references = next.references?.length ? next.references : undefined;
    flightsRef.current[sid] = next;
    setQueues((prev) =>
      withSession(
        prev,
        sid,
        (prev[sid] ?? []).filter((message) => message.id !== next.id),
      ),
    );
    addPendingUserNonce(next.nonce);
    onMessagesChanged((rows) => [
      ...rows,
      {
        $kind: "user",
        id: localId,
        nonce: next.nonce,
        createdAt: new Date().toISOString(),
        content:
          next.text ||
          `[${next.attachments?.length ?? 0} image attachment${next.attachments?.length === 1 ? "" : "s"}]`,
        pinned: false,
        attachments: references,
      },
    ]);
    onWorking(true);
    onStatus("Sending queued message...");
    const fail = (err: unknown) => {
      delete flightsRef.current[sid];
      const recorded = !dropPendingUserNonce(next.nonce);
      if (recorded || forgottenRef.current.has(sid)) {
        retriesRef.current.delete(next.nonce);
        return;
      }
      const attempt = retriesRef.current.get(next.nonce) ?? 0;
      const engineBusy = err instanceof DaemonApiError && err.status === BUSY_STATUS;
      if (engineBusy && attempt < BUSY_RETRIES) {
        retriesRef.current.set(next.nonce, attempt + 1);
        blockedRef.current.add(sid);
        window.clearTimeout(retryTimersRef.current.get(sid));
        const timer = window.setTimeout(() => {
          retryTimersRef.current.delete(sid);
          blockedRef.current.delete(sid);
          setSettledCount((count) => count + 1);
        }, BUSY_RETRY_BASE_MS * 2 ** attempt);
        retryTimersRef.current.set(sid, timer);
        setQueues((prev) => withSession(prev, sid, [next, ...(prev[sid] ?? [])]));
      } else {
        retriesRef.current.delete(next.nonce);
        setQueues((prev) =>
          withSession(
            prev,
            sid,
            [next, ...(prev[sid] ?? [])].map((message) => ({ ...message, held: true })),
          ),
        );
      }
      if (sessionRef.current !== sid) return;
      onMessagesChanged((rows) => rows.filter((row) => row.id !== localId));
      onWorking(false);
      onStatus(formatError(err, "Send failed"));
    };
    const dispatch = async () => {
      try {
        await sendMessage(
          activeConfig,
          sid,
          next.text,
          next.nonce,
          attachments,
          undefined,
          references,
        );
        retriesRef.current.delete(next.nonce);
      } catch (err) {
        fail(err);
      }
    };
    void dispatch().finally(() => {
      delete flightsRef.current[sid];
      setSettledCount((count) => count + 1);
    });
  }, [
    addPendingUserNonce,
    config,
    dropPendingUserNonce,
    formatError,
    hasPendingApproval,
    isWorking,
    onMessagesChanged,
    onStatus,
    onWorking,
      queues,
    readySessionId,
    sessionId,
    settledCount,
  ]);

  return {
    queuedMessages,
    queueMessage,
    steerQueued,
    editQueued,
    deleteQueued,
    forgetSession,
  };
}

/** Deletes a session and, only once it is gone, forgets the messages queued for it. */
export async function deleteSessionAndQueue(
  id: string,
  remove: (id: string) => Promise<boolean>,
  forget: (id: string) => void,
): Promise<boolean> {
  const deleted = await remove(id);
  if (deleted) forget(id);
  return deleted;
}
