// The host-backed state of a dictation settings page: microphone access and level, model download progress, provider keys
// with a separate check and save, and the history's retention and key. The commands, events and wording are the host's.
// Imports only `react`.
import { useCallback, useEffect, useRef, useState } from "react";
import { errText } from "./errors.js";

/** Subscribes to a host event and resolves with what stops it. */
export type HostListen<T> = (handler: (payload: T) => void) => Promise<() => void>;

const stopAll = (stops: Promise<() => void>[]) => {
  for (const stop of stops) void stop.then((off) => off(), () => undefined);
};

export interface MicAccessClient {
  status(): Promise<string>;
  request(): Promise<string>;
  onGranted: HostListen<unknown>;
  onLevel: HostListen<{ level: number }>;
  onAppState: HostListen<{ state?: string }>;
}

/** Read on mount, on window focus and when the host reports a grant. The level drops to 0 outside recording. */
export function useMicrophoneAccess(client: MicAccessClient) {
  const latest = useRef(client);
  latest.current = client;
  const [access, setAccess] = useState<string | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [level, setLevel] = useState(0);

  const took = useCallback((status: string) => {
    setAccess(status);
    setError(null);
  }, []);
  const failed = useCallback((reason: unknown) => {
    setAccess(null);
    setError(reason);
  }, []);
  const load = useCallback(() => {
    latest.current.status().then(took, failed);
  }, [took, failed]);
  const request = () => {
    setBusy(true);
    latest.current.request().then(took, failed).finally(() => setBusy(false));
  };

  useEffect(() => {
    load();
    window.addEventListener("focus", load);
    const stops = [
      latest.current.onGranted(() => load()),
      latest.current.onLevel((payload) => setLevel(payload.level)),
      latest.current.onAppState((payload) => {
        if (payload?.state !== "recording") setLevel(0);
      }),
    ];
    return () => {
      window.removeEventListener("focus", load);
      stopAll(stops);
    };
  }, [load]);

  return { access, error, busy, level, request };
}

export interface DownloadProgress {
  phase: string;
  received: number;
  total: number;
}

const ACTIVE_PHASES = ["downloading", "extracting", "preparing"];

/** The running download's last report, null outside an active phase. `listen` must be stable. */
export function useDownloadProgress<E extends DownloadProgress>(listen: HostListen<E>): E | null {
  const [progress, setProgress] = useState<E | null>(null);
  useEffect(() => {
    const stop = listen((payload) => setProgress(ACTIVE_PHASES.includes(payload.phase) ? payload : null));
    return () => stopAll([stop]);
  }, [listen]);
  return progress;
}

export const downloadPercent = (event: { received: number; total: number } | null): number | null =>
  event && event.total > 0 ? Math.round((event.received / event.total) * 100) : null;

export type KeyNote = { tone: "ok" | "bad"; kind: "valid" | "rejected" | "unverified" } | { tone: "bad"; kind: "failed"; reason: unknown };

export interface KeyRowsClient<S> {
  set(update: Record<string, string | boolean | null>): Promise<S>;
  validate(provider: string, key: string): Promise<{ kind: "Valid" | "Rejected" | "Unverified" }>;
}

/** One key box per provider: check it, save it, or clear the saved one. The saved state comes from the host. */
export function useKeyRows<S>(client: KeyRowsClient<S>, onStatus: (status: S) => void) {
  const latest = useRef({ client, onStatus });
  latest.current = { client, onStatus };
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const [note, setNote] = useState<KeyNote | null>(null);

  const setDraft = (id: string, value: string) => setDrafts((d) => ({ ...d, [id]: value }));

  const change = (id: string, update: Record<string, string | boolean | null>, done: () => void) => {
    setBusy(id);
    latest.current.client.set(update)
      .then((status) => {
        latest.current.onStatus(status);
        setNote(null);
        done();
      })
      .catch((reason: unknown) => setNote({ tone: "bad", kind: "failed", reason }))
      .finally(() => setBusy(null));
  };

  const check = (id: string, key: string) => {
    setBusy(id);
    latest.current.client.validate(id, key)
      .then((result) => setNote(result.kind === "Valid"
        ? { tone: "ok", kind: "valid" }
        : { tone: "bad", kind: result.kind === "Rejected" ? "rejected" : "unverified" }))
      .catch((reason: unknown) => setNote({ tone: "bad", kind: "failed", reason }))
      .finally(() => setBusy(null));
  };

  return {
    drafts,
    setDraft,
    busy,
    note,
    check,
    save: (id: string, key: string) => change(id, { [`${id}_key`]: key }, () => setDraft(id, "")),
    clear: (id: string) => change(id, { [`clear_${id}`]: true }, () => undefined),
  };
}

export type HistoryKeyNote =
  | { tone: "ok"; kind: "retentionSet" | "rotated" }
  | { tone: "ok"; kind: "retentionRemoved"; count: number }
  | { tone: "bad"; kind: "failed" | "rotateFailed"; text: string };

export interface HistoryKeyClient<T> {
  retention(): Promise<T>;
  /** Resolves with how many records the shorter period removed. */
  setRetention(next: T): Promise<number>;
  rotate(): Promise<unknown>;
}

/** How long records are kept, and the confirmed rotation of the key that seals them. */
export function useHistoryKey<T>(client: HistoryKeyClient<T>) {
  const latest = useRef(client);
  latest.current = client;
  const [retention, setRetention] = useState<T | null>(null);
  const [note, setNote] = useState<HistoryKeyNote | null>(null);
  const [confirmRotate, setConfirmRotate] = useState(false);
  const [rotating, setRotating] = useState(false);

  useEffect(() => {
    latest.current.retention().then(
      (value) => setRetention(() => value),
      (reason: unknown) => setNote({ tone: "bad", kind: "failed", text: errText(reason) }),
    );
  }, []);

  const changeRetention = (next: T) => {
    const before = retention;
    setRetention(() => next);
    latest.current.setRetention(next).then(
      (removed) => setNote(removed > 0 ? { tone: "ok", kind: "retentionRemoved", count: removed } : { tone: "ok", kind: "retentionSet" }),
      (reason: unknown) => {
        setRetention(() => before);
        setNote({ tone: "bad", kind: "failed", text: errText(reason) });
      },
    );
  };

  const rotate = () => {
    setConfirmRotate(false);
    setRotating(true);
    latest.current.rotate().then(
      () => setNote({ tone: "ok", kind: "rotated" }),
      (reason: unknown) => setNote({ tone: "bad", kind: "rotateFailed", text: errText(reason) }),
    ).finally(() => setRotating(false));
  };

  return { retention, changeRetention, note, clearNote: () => setNote(null), confirmRotate, setConfirmRotate, rotate, rotating };
}
