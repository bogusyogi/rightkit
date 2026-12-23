import type { CSSProperties } from "react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  createHistoryProvider,
  suggest,
  type ProjectContext,
} from "@rightkit/agent-ui-core/lib/terminal/suggest/suggestionEngine";
import {
  clearGhostOverlay,
  renderGhostText,
  type GhostTextEntry,
} from "@rightkit/agent-ui-core/lib/terminal/suggest/ghostText";
import { useTerminalSlot } from "../components/terminalSlot.js";

interface Rect {
  hidden: boolean;
  top: number;
  left: number;
  width: number;
  height: number;
}

function isHiddenInLayout(element: HTMLElement): boolean {
  for (let node: HTMLElement | null = element; node; node = node.parentElement) {
    if (
      node.hidden ||
      node.getAttribute("aria-hidden") === "true" ||
      node.hasAttribute("data-terminal-hidden") ||
      node.classList.contains("hidden")
    ) {
      return true;
    }
  }
  return false;
}

function sameRect(a: Rect | null, b: Rect): boolean {
  return Boolean(
    a &&
      a.hidden === b.hidden &&
      a.top === b.top &&
      a.left === b.left &&
      a.width === b.width &&
      a.height === b.height,
  );
}

function useSlotRect(slot: HTMLElement | null): Rect | null {
  const [rect, setRect] = useState<Rect | null>(null);

  useLayoutEffect(() => {
    if (!slot) {
      setRect(null);
      return;
    }
    const currentSlot = slot;

    let previous: Rect | null = null;
    let frame = 0;
    let stopped = false;
    let paused = document.visibilityState === "hidden";

    function measure(): void {
      if (stopped || paused) return;
      const measured = currentSlot.getBoundingClientRect();
      const top = Math.floor(measured.top);
      const left = Math.floor(measured.left);
      const next: Rect = {
        hidden: isHiddenInLayout(currentSlot),
        top,
        left,
        width: Math.max(0, Math.ceil(measured.right) - left),
        height: Math.max(0, Math.ceil(measured.bottom) - top),
      };
      if (!sameRect(previous, next)) {
        previous = next;
        setRect(next);
        if (next.width > 0 && next.height > 0) schedule("settle");
      }
    }

    function schedule(_reason: string): void {
      if (stopped || paused || frame !== 0) return;
      frame = window.requestAnimationFrame(() => {
        frame = 0;
        measure();
      });
    }

    const onVisibility = () => {
      paused = document.visibilityState === "hidden";
      if (paused) {
        if (frame) window.cancelAnimationFrame(frame);
        frame = 0;
      } else {
        schedule("visibility");
      }
    };
    const onFocus = () => {
      paused = false;
      schedule("focus");
    };
    const onBlur = () => {
      paused = true;
      if (frame) window.cancelAnimationFrame(frame);
      frame = 0;
    };
    const onScroll = () => schedule("scroll");
    const resizeObserver = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => schedule("resize"));
    const mutationObserver = typeof MutationObserver === "undefined" ? null : new MutationObserver(() => schedule("layout"));

    measure();
    resizeObserver?.observe(currentSlot);
    for (let node: HTMLElement | null = currentSlot; node; node = node.parentElement) {
      mutationObserver?.observe(node, {
        attributes: true,
        attributeFilter: ["class", "style", "hidden", "aria-hidden", "data-terminal-hidden"],
        childList: true,
        subtree: false,
      });
      node.addEventListener("scroll", onScroll);
    }
    window.addEventListener("resize", onScroll);
    window.addEventListener("scroll", onScroll);
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", onBlur);

    return () => {
      stopped = true;
      if (frame) window.cancelAnimationFrame(frame);
      resizeObserver?.disconnect();
      mutationObserver?.disconnect();
      for (let node: HTMLElement | null = currentSlot; node; node = node.parentElement) {
        node.removeEventListener("scroll", onScroll);
      }
      window.removeEventListener("resize", onScroll);
      window.removeEventListener("scroll", onScroll);
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
    };
  }, [slot]);

  return rect;
}

export interface UseTerminalOverlayOptions {
  /** The persistent terminal state the host already holds. */
  terminal: { input: string; history: string[] };
  /** True once there is a daemon connection and a session to show. */
  ready: boolean;
  projectContext?: ProjectContext | null;
  history: string[];
  onAddSelectionToChat?: (text: string, label?: string) => void;
  /** Label attached to a selection sent to the chat. */
  selectionLabel?: string;
}

/** Keep-alive overlay: follows the terminal slot and supplies suggestions and ghost text. */
export function useTerminalOverlay({
  terminal,
  ready,
  projectContext = null,
  history,
  onAddSelectionToChat,
  selectionLabel = "Terminal",
}: UseTerminalOverlayOptions) {
  const slot = useTerminalSlot();
  const rect = useSlotRect(slot);
  const [mounted, setMounted] = useState(false);
  const ghostHostRef = useRef<HTMLDivElement | null>(null);
  const ghostEntryRef = useRef<GhostTextEntry | null>(null);

  const historyProvider = useMemo(
    () => createHistoryProvider([...history, ...terminal.history]),
    [history, terminal.history],
  );
  const suggestions = useMemo(
    () => suggest(terminal.input, projectContext, historyProvider),
    [historyProvider, projectContext, terminal.input],
  );
  const ghostSuggestion =
    suggestions.find((suggestion) => suggestion.text.startsWith(terminal.input) && suggestion.text !== terminal.input)
      ?.text.slice(terminal.input.length) ?? "";

  useEffect(() => {
    if (rect && rect.width > 0 && rect.height > 0 && ready) setMounted(true);
  }, [ready, rect]);

  useEffect(() => {
    const host = ghostHostRef.current;
    if (!host) return;
    if (ghostEntryRef.current) clearGhostOverlay(ghostEntryRef.current);
    const entry: GhostTextEntry = {
      container: host,
      ghostText: null,
      ghostOverlay: null,
      attached: true,
      opened: true,
      getCursorPosition: () => ({ x: terminal.input.length * 7.2, y: 8 }),
    };
    ghostEntryRef.current = entry;
    if (ghostSuggestion) renderGhostText(entry, ghostSuggestion);
    return () => {
      clearGhostOverlay(entry);
      if (ghostEntryRef.current === entry) ghostEntryRef.current = null;
    };
  }, [ghostSuggestion, terminal.input.length]);

  const visible = Boolean(rect && !rect.hidden && rect.width > 0 && rect.height > 0);
  const style: CSSProperties = {
    position: "fixed",
    top: rect?.top ?? 0,
    left: rect?.left ?? 0,
    width: rect?.width ?? 0,
    height: rect?.height ?? 0,
    display: "flex",
    flexDirection: "column",
    visibility: visible ? "visible" : "hidden",
    opacity: visible ? 1 : 0,
    pointerEvents: visible ? "auto" : "none",
    zIndex: 4,
    backgroundColor: "var(--color-bg, var(--bg))",
    contain: "layout size paint",
  };

  const addSelection = () => {
    const selected = window.getSelection()?.toString().trim();
    if (selected && onAddSelectionToChat) onAddSelectionToChat(selected, selectionLabel);
  };

  return { mounted, visible, style, suggestions, ghostSuggestion, ghostHostRef, addSelection };
}
