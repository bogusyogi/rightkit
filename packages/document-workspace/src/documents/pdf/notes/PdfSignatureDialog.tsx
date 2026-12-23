// Draw a signature with a mouse, trackpad or pen, then place it on the current page as an image.
// This is a drawn image of ink. It is not a certificate or digital signature and does not verify
// who signed. The placed mark is an ordinary image stamp: the user can move and resize it on the
// page, and it is saved with the document through the existing image-stamp path.

import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import {
  appendSignaturePoint,
  hasSignatureInk,
  MAX_SIGNATURE_STROKES,
  type SignaturePoint,
  type SignatureStroke,
} from "./signatureInk.js";
import { renderSignaturePng, SignatureExportError } from "./signatureRaster.js";

const PAD_WIDTH = 560;
const PAD_HEIGHT = 220;
const PAD_LINE_WIDTH = 2.5;
const MAX_DEVICE_PIXEL_RATIO = 2;
const DISCLOSURE =
  "This places a drawn image of your signature on the page. It is not a digital signature and does not verify who signed.";

export interface PdfSignatureDialogProps {
  /** Places the PNG on the current page as an image stamp. Resolves false if nothing was placed. */
  onPlace: (file: File) => Promise<boolean>;
  onClose: () => void;
}

function padPoint(canvas: HTMLCanvasElement, event: ReactPointerEvent<HTMLCanvasElement>): SignaturePoint {
  const rect = canvas.getBoundingClientRect();
  const scaleX = rect.width > 0 ? PAD_WIDTH / rect.width : 1;
  const scaleY = rect.height > 0 ? PAD_HEIGHT / rect.height : 1;
  return {
    x: (event.clientX - rect.left) * scaleX,
    y: (event.clientY - rect.top) * scaleY,
  };
}

export function PdfSignatureDialog({ onPlace, onClose }: PdfSignatureDialogProps) {
  const [strokes, setStrokes] = useState<SignatureStroke[]>([]);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const padRef = useRef<HTMLCanvasElement>(null);
  const drawingRef = useRef(false);
  const titleId = "pdf-signature-title";
  const padFull = strokes.length >= MAX_SIGNATURE_STROKES;

  // Redraw the pad from the stroke list; the list is the only source of truth.
  useEffect(() => {
    const canvas = padRef.current;
    if (!canvas) return;
    const dpr = Math.min(window.devicePixelRatio || 1, MAX_DEVICE_PIXEL_RATIO);
    canvas.width = Math.floor(PAD_WIDTH * dpr);
    canvas.height = Math.floor(PAD_HEIGHT * dpr);
    const context = canvas.getContext("2d");
    if (!context) {
      setProblem("This screen cannot show the signature pad.");
      return;
    }
    context.setTransform(dpr, 0, 0, dpr, 0, 0);
    context.clearRect(0, 0, PAD_WIDTH, PAD_HEIGHT);
    // Black ink on a white pad in both themes, because that is how it lands on the page.
    context.strokeStyle = "#111";
    context.fillStyle = "#111";
    context.lineWidth = PAD_LINE_WIDTH;
    context.lineCap = "round";
    context.lineJoin = "round";
    for (const stroke of strokes) {
      const [first, ...rest] = stroke;
      if (first === undefined) continue;
      if (rest.length === 0) {
        context.beginPath();
        context.arc(first.x, first.y, PAD_LINE_WIDTH / 2, 0, Math.PI * 2);
        context.fill();
        continue;
      }
      context.beginPath();
      context.moveTo(first.x, first.y);
      for (const point of rest) context.lineTo(point.x, point.y);
      context.stroke();
    }
  }, [strokes]);

  const onPointerDown = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    if (busy) return;
    const canvas = event.currentTarget;
    canvas.setPointerCapture(event.pointerId);
    drawingRef.current = true;
    const point = padPoint(canvas, event);
    setStrokes((current) => appendSignaturePoint(current, point, true));
  };

  const onPointerMove = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    if (!drawingRef.current) return;
    const point = padPoint(event.currentTarget, event);
    setStrokes((current) => appendSignaturePoint(current, point, false));
  };

  const endStroke = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    if (!drawingRef.current) return;
    drawingRef.current = false;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
  };

  const clear = () => {
    setStrokes([]);
    setProblem(null);
  };

  const place = async () => {
    setBusy(true);
    setProblem(null);
    try {
      const file = await renderSignaturePng(strokes);
      const placed = await onPlace(file);
      if (placed) {
        onClose();
        return;
      }
      setProblem("The signature could not be placed on this page. Open a page and try again.");
    } catch (error: unknown) {
      setProblem(
        error instanceof SignatureExportError
          ? error.message
          : "The signature could not be placed. Try again.",
      );
    } finally {
      setBusy(false);
    }
  };

  const buttonClass =
    "rounded-lg border px-3 py-1.5 text-sm focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 disabled:opacity-40";

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby={titleId}
      className="fixed inset-0 z-50 flex items-center justify-center"
      style={{ background: "rgb(0 0 0 / 0.4)" }}
      onKeyDown={(event) => {
        if (event.key === "Escape" && !busy) onClose();
      }}
    >
      <div
        className="flex max-w-[92vw] flex-col gap-3 rounded-xl p-5 shadow-xl"
        style={{ background: "var(--panel)", color: "var(--paper)", width: PAD_WIDTH + 40 }}
      >
        <h2 id={titleId} className="text-base font-semibold">
          Place a drawn signature
        </h2>
        <p className="text-sm" style={{ color: "var(--muted)" }}>
          {DISCLOSURE}
        </p>
        <canvas
          ref={padRef}
          role="img"
          aria-label="Signature pad. Draw with a mouse, trackpad or pen."
          className="rounded-lg border"
          style={{
            width: "100%",
            aspectRatio: `${PAD_WIDTH} / ${PAD_HEIGHT}`,
            background: "#fff",
            touchAction: "none",
            borderColor: "var(--muted)",
            cursor: busy ? "default" : "crosshair",
          }}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={endStroke}
          onPointerCancel={endStroke}
        />
        {padFull ? (
          <p className="text-sm" role="status">
            The pad is full. Clear it to start again.
          </p>
        ) : null}
        {problem !== null ? (
          <p role="alert" className="text-sm">
            {problem}
          </p>
        ) : null}
        <div className="flex items-center justify-end gap-2">
          <button
            type="button"
            className={buttonClass}
            style={{ borderColor: "var(--muted)" }}
            onClick={clear}
            disabled={busy || !hasSignatureInk(strokes)}
          >
            Clear drawing
          </button>
          <button
            type="button"
            className={buttonClass}
            style={{ borderColor: "var(--muted)" }}
            onClick={onClose}
            disabled={busy}
          >
            Cancel
          </button>
          <button
            type="button"
            className={buttonClass}
            style={{ background: "var(--paper)", color: "var(--ink)", borderColor: "var(--paper)" }}
            onClick={() => void place()}
            disabled={busy || !hasSignatureInk(strokes)}
          >
            {busy ? "Placing signature" : "Place signature on page"}
          </button>
        </div>
      </div>
    </div>
  );
}
