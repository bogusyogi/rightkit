/**
 * Headless model of the local-log screen of Settings: the end of one named log at a time, with
 * reload, copy, reveal, clear and a pre-filled support mail. The host draws the markup and passes
 * its logs, its support address and its wording. Only log names cross to the shell, never a path.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { createNamedLogs } from "@rightkit/logs";
import { invoke } from "../lib/ipc/invoke.js";
import { dataDirPath, openExternal, type LocalLogName } from "../lib/ipc.js";
import { useAppStore } from "../store/index.js";

/** Each log's size cap, matching the limit at which the shell's writer rotates it. */
export const LOCAL_LOG_MAX_BYTES: Record<LocalLogName, number> = {
  diagnostics: 2 * 1024 * 1024,
  telemetry: 10 * 1024 * 1024,
  startup: 512_000,
};

const PREVIEW_BYTES = 64 * 1024;
const COPY_NOTICE_MS = 1800;

export interface LocalLogsLabels {
  supportSubject(log: LocalLogName): string;
  /** Mail body when the log is on the clipboard; `previewKb` is its length, `dataDir` may be empty. */
  supportBodyCopied(log: LocalLogName, previewKb: string, dataDir: string): string;
  supportBodyNotCopied(log: LocalLogName, dataDir: string): string;
  cleared(log: LocalLogName): string;
}

const DEFAULT_LABELS: LocalLogsLabels = {
  supportSubject: (log) => `Diagnostics — ${log} log`,
  supportBodyCopied: (log, previewKb, dataDir) =>
    `Diagnostics payload (${log}.log, last ${previewKb} KB) copied to clipboard — paste below.\n\nLocal data dir: ${dataDir || "(unavailable)"}\n\n----\n`,
  supportBodyNotCopied: (log, dataDir) =>
    `Diagnostics payload (${log}.log) could not be copied to the clipboard. Paste the log from the Diagnostics section.\n\nLocal data dir: ${dataDir || "(unavailable)"}\n\n----\n`,
  cleared: (log) => `${log} log cleared`,
};

export interface UseLocalLogsConfig<L extends { id: LocalLogName }> {
  /** The logs offered, in order; the first is shown first. Pass a stable, non-empty list. */
  logs: readonly L[];
  supportAddress: string;
  labels?: Partial<LocalLogsLabels>;
}

/** The shell's commands reject with `{ code, message }`. */
function shellErrorText(e: unknown): string {
  const message = (e as { message?: unknown } | null)?.message;
  return typeof message === "string" ? message : String(e);
}

export function useLocalLogs<L extends { id: LocalLogName }>({ logs, supportAddress, labels }: UseLocalLogsConfig<L>) {
  const active = useAppStore((s) => s.settingsTab === "diagnostics");
  const setErr = useAppStore((s) => s.setErr);
  const showUndo = useAppStore((s) => s.showUndo);
  const [log, setLog] = useState<LocalLogName>(() => logs[0]?.id ?? "diagnostics");
  const [body, setBody] = useState("");
  const [dataDir, setDataDir] = useState("");
  const [loading, setLoading] = useState(false);
  const [copied, setCopied] = useState<"" | "copied" | "failed">("");
  const [cleared, setCleared] = useState(false);
  const reqId = useRef(0);
  const names = logs.map((l) => l.id).join(",");
  const namedLogs = useMemo(
    () => createNamedLogs({ invoke, logs: names.split(",").map((name) => ({ name })) }),
    [names],
  );
  const text: LocalLogsLabels = { ...DEFAULT_LABELS, ...labels };

  // Reload the shown log when the kind changes or the section opens. The reqId counter keeps an
  // older fetch from resolving over a newer one.
  useEffect(() => {
    if (!active) return;
    const myReq = ++reqId.current;
    void Promise.resolve()
      .then(() => {
        setLoading(true);
        setCleared(false);
        return namedLogs.tail(log, PREVIEW_BYTES);
      })
      .then((tail) => {
        if (myReq === reqId.current) setBody(tail);
      })
      .catch((e) => {
        if (myReq !== reqId.current) return;
        setErr(shellErrorText(e));
        setBody("");
      })
      .finally(() => {
        if (myReq === reqId.current) setLoading(false);
      });
  }, [log, active, setErr, namedLogs]);

  // The data folder, so the screen can show the file's path and offer Reveal.
  useEffect(() => {
    if (!active) return;
    void dataDirPath()
      .then(setDataDir)
      .catch(() => setDataDir(""));
  }, [active]);

  const refresh = async () => {
    const myReq = ++reqId.current;
    setLoading(true);
    try {
      const tail = await namedLogs.tail(log, PREVIEW_BYTES);
      if (myReq !== reqId.current) return;
      setBody(tail);
      setCleared(false);
    } catch (e) {
      if (myReq === reqId.current) setErr(shellErrorText(e));
    } finally {
      if (myReq === reqId.current) setLoading(false);
    }
  };

  const copy = async (): Promise<boolean> => {
    let ok = false;
    try {
      await navigator.clipboard.writeText(body);
      ok = true;
      setCopied("copied");
    } catch {
      setCopied("failed");
    }
    setTimeout(() => setCopied(""), COPY_NOTICE_MS);
    return ok;
  };

  const emailSupport = async () => {
    const copiedOk = await copy();
    const subject = encodeURIComponent(text.supportSubject(log));
    const mailBody = encodeURIComponent(
      copiedOk
        ? text.supportBodyCopied(log, (body.length / 1024).toFixed(1), dataDir)
        : text.supportBodyNotCopied(log, dataDir),
    );
    await openExternal(`mailto:${supportAddress}?subject=${subject}&body=${mailBody}`).catch((e) =>
      setErr(shellErrorText(e)),
    );
  };

  const clear = async () => {
    const myReq = ++reqId.current;
    try {
      await namedLogs.clear(log);
      if (myReq === reqId.current) {
        setBody("");
        setCleared(true);
      }
      showUndo(text.cleared(log), [], "");
    } catch (e) {
      setErr(shellErrorText(e));
    }
  };

  const reveal = async () => {
    try {
      await namedLogs.reveal(log);
    } catch (e) {
      setErr(shellErrorText(e));
    }
  };

  return {
    log,
    setLog,
    // `logs` is non-empty by contract, so the first entry always exists.
    option: logs.find((l) => l.id === log) ?? logs[0]!,
    body,
    dataDir,
    /** Empty while the data folder is unknown. */
    path: dataDir ? `${dataDir}/${log}.log` : "",
    previewBytes: PREVIEW_BYTES,
    maxBytes: LOCAL_LOG_MAX_BYTES[log],
    /** The preview and the size cap, in whole kilobytes as they are shown. */
    previewKb: PREVIEW_BYTES / 1024,
    maxKb: LOCAL_LOG_MAX_BYTES[log] / 1024,
    loading,
    /** Email, copy and clear act on the loaded text, so they need it to be loaded and non-empty. */
    canUseLog: !loading && !!body,
    /** Reveal needs the data folder to be known. */
    canReveal: !!dataDir,
    copied,
    cleared,
    refresh,
    copy,
    emailSupport,
    clear,
    reveal,
  };
}
