// A small page picture for the page organiser. It uses the same sizing and pixel-ratio helpers as
// the thumbnail rail (PdfThumbnails.tsx): fit to THUMB_W, rotate with the page's own /Rotate, and
// bound the backing store. Each page is drawn once per document; the picture is decorative, so the
// row's text label carries the page number.

import { useEffect, useRef } from "react";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { boundedCanvasDpr, THUMB_W } from "../pdfShared.js";

export function PdfPageThumb({
  pdf,
  pageNumber,
  turnDegrees,
}: {
  pdf: PDFDocumentProxy;
  pageNumber: number;
  /** Extra quarter turns the row has applied, in degrees, shown on the picture. */
  turnDegrees: number;
}) {
  const canvasRef = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    let cancelled = false;
    let task: { cancel: () => void } | null = null;
    void (async () => {
      try {
        const page = await pdf.getPage(pageNumber);
        if (cancelled) return;
        const rotation = (page.rotate + turnDegrees) % 360;
        const unit = page.getViewport({ scale: 1, rotation });
        const scale = THUMB_W / unit.width;
        const viewport = page.getViewport({ scale, rotation });
        const dpr = boundedCanvasDpr(viewport, window.devicePixelRatio || 1);
        canvas.width = Math.floor(viewport.width * dpr);
        canvas.height = Math.floor(viewport.height * dpr);
        canvas.style.width = `${viewport.width}px`;
        canvas.style.height = `${viewport.height}px`;
        const context = canvas.getContext("2d");
        if (!context) return;
        // "print" intent gives this render its own pdf.js render slot, so it cannot collide with the
        // main pane's "display" render of the same cached page proxy (see PdfThumbnails.tsx).
        const render = page.render({
          canvas,
          canvasContext: context,
          viewport,
          transform: dpr === 1 ? undefined : [dpr, 0, 0, dpr, 0, 0],
          intent: "print",
        });
        task = render;
        await render.promise;
      } catch {
        // A thumbnail that cannot be drawn leaves an empty picture; the row still names the page.
        if (!cancelled) canvas.style.display = "none";
      }
    })();
    return () => {
      cancelled = true;
      task?.cancel();
    };
  }, [pdf, pageNumber, turnDegrees]);

  return <canvas ref={canvasRef} aria-hidden="true" className="shrink-0 rounded border" style={{ borderColor: "var(--muted-2)" }} />;
}
