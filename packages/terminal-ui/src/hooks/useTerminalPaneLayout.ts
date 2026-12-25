import { useCallback, useEffect, useRef, useState } from "react";
import type { KeyboardEvent, PointerEvent as ReactPointerEvent } from "react";
import { reportFailure, writeStored } from "@rightkit/agent-ui-core/lib/failures";
import type { ExecutionProcessLogs, ExecutionProcessRow, SessionRow } from "@rightkit/agent-ui-core/lib/types";

export const MIN_PANE_WIDTH = 260;
const MAX_PANE_WIDTH = 560;
const MAX_PANE_WIDTH_FRACTION = 0.45;
const DEFAULT_PANE_WIDTH = 320;
const WIDTH_STEP = 16;

function safeViewportWidth() {
  return typeof window !== "undefined" ? window.innerWidth : DEFAULT_PANE_WIDTH;
}

function clampPaneWidth(width: number, viewportWidth: number) {
  const safeMax = Math.max(
    MIN_PANE_WIDTH,
    Math.min(MAX_PANE_WIDTH, viewportWidth * MAX_PANE_WIDTH_FRACTION),
  );
  return Math.min(Math.max(width, MIN_PANE_WIDTH), safeMax);
}

function readPersistedPaneWidth(storageKey: string) {
  try {
    const raw = localStorage.getItem(storageKey);
    const parsed = raw ? Number(raw) : Number.NaN;
    if (Number.isFinite(parsed)) return parsed;
  } catch {
    reportFailure("terminal_pane_width_read", "storage");
  }
  return DEFAULT_PANE_WIDTH;
}

function persistPaneWidth(storageKey: string, width: number) {
  writeStored(storageKey, String(Math.round(width)));
}

/** What a host hands the terminal pane it draws. */
export interface TerminalPaneProps {
  selectedSession: SessionRow | null;
  workspaceRoot: string;
  processes: ExecutionProcessRow[];
  selectedProcessId: string | null;
  logs: ExecutionProcessLogs | null;
  input: string;
  actionPending: string | null;
  loading: boolean;
  error: string | null;
  onSelectProcess: (id: string) => void;
  onInput: (value: string) => void;
  onCreateTerminal: () => void;
  onRefresh: () => void;
  onSendInput: () => void;
  onStopProcess: (id: string) => void;
}

/** The selected process, or the first one when the selection is unknown. */
export function selectTerminalProcess<T extends { id: string }>(
  processes: readonly T[],
  selectedProcessId: string | null,
): T | null {
  return processes.find((process) => process.id === selectedProcessId) ?? processes[0] ?? null;
}

/** What a terminal surface may do now, read from the pending-action key its host sets. */
export function terminalControls({
  processId,
  stopCandidateId,
  input,
  actionPending,
  hasSession,
}: {
  processId: string | null;
  stopCandidateId: string | null;
  input: string;
  actionPending: string | null;
  hasSession: boolean;
}) {
  const pending = (action: string, id: string | null) => id !== null && actionPending === `${action}:${id}`;
  const creating = actionPending === "create";
  const sending = pending("stdin", processId);
  const canType = processId !== null && !sending;
  return {
    creating,
    sending,
    stopping: pending("kill", processId),
    /** The stop confirmation cannot be answered or dismissed while its process is being stopped. */
    stopLocked: pending("kill", stopCandidateId),
    canOpen: hasSession && !creating,
    canType,
    canSend: canType && input.length > 0,
    /** A process is chosen and there is input for it, whether or not a send is in flight. */
    hasSubmittableInput: processId !== null && input.length > 0,
  };
}

/** What the output area shows: the log text, or the host's word for loading or for no output. */
export function terminalOutputText(
  output: string | null | undefined,
  loading: boolean,
  labels: { loading: string; empty: string },
): string {
  return output || (loading ? labels.loading : labels.empty);
}

/** Resizable process list: persisted width, selection, stop confirmation, output scroll and allowed actions. */
export function useTerminalPaneLayout({
  storageKey,
  processes,
  selectedProcessId,
  input = "",
  actionPending = null,
  hasSession = false,
  onSendInput,
  onStopProcess,
}: {
  storageKey: string;
  processes: ExecutionProcessRow[];
  selectedProcessId: string | null;
  input?: string;
  actionPending?: string | null;
  hasSession?: boolean;
  onSendInput?: () => void;
  onStopProcess?: (id: string) => void;
}) {
  const selectedProcess = selectTerminalProcess(processes, selectedProcessId);
  const outputRef = useRef<HTMLPreElement>(null);
  const [stopCandidate, setStopCandidate] = useState<ExecutionProcessRow | null>(null);

  const [paneWidth, setPaneWidth] = useState(() =>
    clampPaneWidth(readPersistedPaneWidth(storageKey), safeViewportWidth()),
  );
  const dragStateRef = useRef<{ startX: number; startWidth: number } | null>(null);

  const applyPaneWidth = useCallback((next: number) => {
    const clamped = clampPaneWidth(next, safeViewportWidth());
    setPaneWidth(clamped);
    persistPaneWidth(storageKey, clamped);
  }, [storageKey]);

  useEffect(() => {
    function handlePointerMove(e: PointerEvent) {
      if (!dragStateRef.current) return;
      applyPaneWidth(dragStateRef.current.startWidth + (e.clientX - dragStateRef.current.startX));
    }
    function handlePointerUp() {
      dragStateRef.current = null;
    }
    window.addEventListener("pointermove", handlePointerMove);
    window.addEventListener("pointerup", handlePointerUp);
    return () => {
      window.removeEventListener("pointermove", handlePointerMove);
      window.removeEventListener("pointerup", handlePointerUp);
    };
  }, [applyPaneWidth]);

  useEffect(() => {
    function handleWindowResize() {
      setPaneWidth((current) => clampPaneWidth(current, safeViewportWidth()));
    }
    window.addEventListener("resize", handleWindowResize);
    return () => window.removeEventListener("resize", handleWindowResize);
  }, []);

  const handleSeparatorPointerDown = useCallback(
    (e: ReactPointerEvent<HTMLDivElement>) => {
      dragStateRef.current = { startX: e.clientX, startWidth: paneWidth };
    },
    [paneWidth],
  );

  const handleSeparatorKeyDown = useCallback(
    (e: KeyboardEvent<HTMLDivElement>) => {
      if (e.key === "ArrowLeft") {
        e.preventDefault();
        applyPaneWidth(paneWidth - WIDTH_STEP);
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        applyPaneWidth(paneWidth + WIDTH_STEP);
      }
    },
    [applyPaneWidth, paneWidth],
  );

  const maxPaneWidth = Math.max(
    MIN_PANE_WIDTH,
    Math.min(MAX_PANE_WIDTH, safeViewportWidth() * MAX_PANE_WIDTH_FRACTION),
  );

  // The output as last drawn. The pane follows new output while the reader's last scroll left it at the
  // bottom: a pane or window that changes size scrolls nothing, so it does not end the following.
  const drawn = useRef<{ node: HTMLPreElement; processId: string | undefined; text: string | null } | null>(null);
  const atEnd = useRef(true);
  const noteScroll = useCallback((event: Event) => {
    const node = event.currentTarget as HTMLPreElement;
    atEnd.current = node.scrollTop + node.clientHeight >= node.scrollHeight - 8;
  }, []);
  useEffect(() => {
    const node = outputRef.current;
    if (!node) return;
    const processId = selectedProcess?.id;
    const before = drawn.current;
    if (before?.node !== node) node.addEventListener("scroll", noteScroll);
    const other = !before || before.node !== node || before.processId !== processId;
    if (other) atEnd.current = true;
    if (atEnd.current && (other || before.text !== node.textContent)) node.scrollTop = node.scrollHeight;
    drawn.current = { node, processId, text: node.textContent };
  });
  const handleInputKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    onSendInput?.();
  };

  const confirmStop = () => {
    if (!stopCandidate) return;
    onStopProcess?.(stopCandidate.id);
    setStopCandidate(null);
  };

  return {
    ...terminalControls({
      processId: selectedProcess?.id ?? null,
      stopCandidateId: stopCandidate?.id ?? null,
      input,
      actionPending,
      hasSession,
    }),
    selectedProcess,
    outputRef,
    stopCandidate,
    setStopCandidate,
    paneWidth,
    maxPaneWidth,
    /** The separator's position and limits in whole pixels. */
    separatorValues: {
      now: Math.round(paneWidth),
      min: MIN_PANE_WIDTH,
      max: Math.round(maxPaneWidth),
    },
    handleSeparatorPointerDown,
    handleSeparatorKeyDown,
    handleInputKeyDown,
    confirmStop,
  };
}
