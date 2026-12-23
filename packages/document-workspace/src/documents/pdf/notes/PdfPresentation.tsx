// Full-screen presentation of an open PDF. Shows one page at a time, fitted to the screen.
// Arrow keys (and Page Up/Down, Space, Home, End) move between pages; Escape leaves. Leaving the
// browser's full-screen mode by any other route (the system's own exit control) also ends the
// presentation. Read-only: it draws pages and never changes the document.

import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { PDFDocumentProxy, PageViewport, RenderTask } from "pdfjs-dist";
import { nextPresentationPage, presentationActionForKey } from "./presentationKeys.js";

/** Largest backing-store edge in device pixels; keeps a huge page from exhausting memory. */
const MAX_CANVAS_EDGE_PX = 4096;
const MAX_DEVICE_PIXEL_RATIO = 2;
const FIT_MARGIN = 0.96;
// Paper is white by convention. This is document content, not UI chrome, so it is not a theme token.
const PAPER_BACKGROUND = "#ffffff";

export interface PdfPresentationProps {
  pdf: PDFDocumentProxy;
  /** 1-based page to open on; clamped to the document. */
  startPage: number;
  /** Called once when the presentation ends. `problem` is a plain-English message, or null. */
  onExit: (problem: string | null) => void;
}

function renderCancelled(error: unknown): boolean {
  return error instanceof Error && error.name === "RenderingCancelledException";
}

function fittedScale(base: PageViewport, width: number, height: number): number {
  const scale = Math.min(width / base.width, height / base.height) * FIT_MARGIN;
  if (!Number.isFinite(scale) || scale <= 0) return 1;
  const longest = Math.max(base.width, base.height) * scale * MAX_DEVICE_PIXEL_RATIO;
  return longest > MAX_CANVAS_EDGE_PX ? (scale * MAX_CANVAS_EDGE_PX) / longest : scale;
}

export function PdfPresentation({ pdf, startPage, onExit }: PdfPresentationProps) {
  const pageCount = pdf.numPages;
  const [page, setPage] = useState(() => nextPresentationPage(startPage, pageCount, "exit"));
  const [problem, setProblem] = useState<string | null>(null);
  const [viewportSize, setViewportSize] = useState(() => ({
    width: window.innerWidth,
    height: window.innerHeight,
  }));
  const rootRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const onExitRef = useRef(onExit);
  const leftRef = useRef(false);
  const enteredFullScreenRef = useRef(false);

  useEffect(() => {
    onExitRef.current = onExit;
  }, [onExit]);

  const leave = useCallback((message: string | null) => {
    if (leftRef.current) return;
    leftRef.current = true;
    onExitRef.current(message);
  }, []);

  // Enter full screen once on mount. Refusal (no user gesture, or the system declines) is shown in
  // words; the presentation still runs in the window.
  useEffect(() => {
    const root = rootRef.current;
    root?.focus();
    if (!root || typeof root.requestFullscreen !== "function") {
      setProblem("Full screen is not available here, so the presentation runs in this window.");
      return;
    }
    let active = true;
    root.requestFullscreen().then(
      () => {
        if (active) enteredFullScreenRef.current = true;
      },
      () => {
        if (active) {
          setProblem("Full screen was refused, so the presentation runs in this window.");
        }
      },
    );
    return () => {
      active = false;
      if (document.fullscreenElement === root) {
        void document.exitFullscreen().catch(() => undefined);
      }
    };
  }, []);

  // The browser consumes Escape to leave full screen, so the system's exit is the real end too.
  useEffect(() => {
    const onFullScreenChange = () => {
      if (document.fullscreenElement === null && enteredFullScreenRef.current) {
        leave(null);
      }
    };
    document.addEventListener("fullscreenchange", onFullScreenChange);
    return () => document.removeEventListener("fullscreenchange", onFullScreenChange);
  }, [leave]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const action = presentationActionForKey(event.key);
      if (action === null) return;
      event.preventDefault();
      if (action === "exit") {
        leave(null);
        return;
      }
      setPage((current) => nextPresentationPage(current, pageCount, action));
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [leave, pageCount]);

  useEffect(() => {
    const onResize = () => setViewportSize({ width: window.innerWidth, height: window.innerHeight });
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  // Draw the current page. A new page or size cancels the previous draw.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    let cancelled = false;
    let task: RenderTask | null = null;
    void (async () => {
      try {
        const pdfPage = await pdf.getPage(page);
        if (cancelled) return;
        const base = pdfPage.getViewport({ scale: 1 });
        const scale = fittedScale(base, viewportSize.width, viewportSize.height);
        const viewport = pdfPage.getViewport({ scale });
        const dpr = Math.min(window.devicePixelRatio || 1, MAX_DEVICE_PIXEL_RATIO);
        canvas.width = Math.max(1, Math.floor(viewport.width * dpr));
        canvas.height = Math.max(1, Math.floor(viewport.height * dpr));
        canvas.style.width = `${Math.floor(viewport.width)}px`;
        canvas.style.height = `${Math.floor(viewport.height)}px`;
        const context = canvas.getContext("2d");
        if (!context) {
          setProblem(`Page ${page} could not be drawn on this screen.`);
          return;
        }
        task = pdfPage.render({
          canvas,
          canvasContext: context,
          viewport,
          transform: [dpr, 0, 0, dpr, 0, 0],
        });
        await task.promise;
        if (!cancelled) setProblem(null);
      } catch (error: unknown) {
        if (cancelled || renderCancelled(error)) return;
        setProblem(`Page ${page} could not be drawn.`);
      }
    })();
    return () => {
      cancelled = true;
      task?.cancel();
    };
  }, [pdf, page, viewportSize]);

  const goTo = (action: "next" | "previous") =>
    setPage((current) => nextPresentationPage(current, pageCount, action));

  const buttonClass =
    "rounded px-3 py-1 text-sm focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 disabled:opacity-40";

  // Outside the document pane, so the tool bar and title bar cannot sit on top of it.
  return createPortal(
    <div
      ref={rootRef}
      role="dialog"
      aria-modal="true"
      aria-label="Presentation"
      tabIndex={-1}
      className="fixed inset-0 z-[1000] flex flex-col items-center justify-center outline-none"
      style={{ background: "#000", color: "#fff" }}
    >
      <canvas
        ref={canvasRef}
        aria-label={`Page ${page} of ${pageCount}`}
        role="img"
        className="shadow-lg"
        style={{ background: PAPER_BACKGROUND }}
      />
      <div
        className="absolute bottom-3 flex items-center gap-2 rounded-full px-2 py-1"
        style={{ background: "#1f1f23", border: "1px solid #3a3a40" }}
      >
        <button
          type="button"
          className={buttonClass}
          onClick={() => goTo("previous")}
          disabled={page <= 1}
        >
          Previous page
        </button>
        <span className="px-2 text-sm" aria-live="polite">
          Page {page} of {pageCount}
        </span>
        <button
          type="button"
          className={buttonClass}
          onClick={() => goTo("next")}
          disabled={page >= pageCount}
        >
          Next page
        </button>
        <button type="button" className={buttonClass} onClick={() => leave(null)}>
          Exit presentation
        </button>
      </div>
      {problem !== null ? (
        <p role="alert" className="absolute top-3 px-3 text-sm">
          {problem}
        </p>
      ) : null}
    </div>,
    document.body,
  );
}
