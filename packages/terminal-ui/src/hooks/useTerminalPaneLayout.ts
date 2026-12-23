import { useCallback, useEffect, useRef, useState } from "react";
import type { KeyboardEvent, PointerEvent as ReactPointerEvent } from "react";
import { reportFailure, writeStored } from "@rightkit/agent-ui-core/lib/failures";
import type { ExecutionProcessRow } from "@rightkit/agent-ui-core/lib/types";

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

/** The selected process, or the first one when the selection is unknown. */
export function selectTerminalProcess<T extends { id: string }>(
  processes: readonly T[],
  selectedProcessId: string | null,
): T | null {
  return processes.find((process) => process.id === selectedProcessId) ?? processes[0] ?? null;
}

/** Resizable process list: persisted width, selection, stop confirmation and output scroll. */
export function useTerminalPaneLayout({
  storageKey,
  processes,
  selectedProcessId,
}: {
  storageKey: string;
  processes: ExecutionProcessRow[];
  selectedProcessId: string | null;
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

  useEffect(() => {
    const node = outputRef.current;
    if (!node) return;
    node.scrollTop = node.scrollHeight;
  }, []);

  return {
    selectedProcess,
    outputRef,
    stopCandidate,
    setStopCandidate,
    paneWidth,
    maxPaneWidth,
    handleSeparatorPointerDown,
    handleSeparatorKeyDown,
  };
}
