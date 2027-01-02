import { type ReactNode, useEffect, useRef, useState } from "react";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { PdfPageThumb } from "../pages/PdfPageThumb.js";
import { parsePageList } from "../pages/pageLayoutModel.js";
import {
  clickPage,
  type CropInsets,
  type CropSide,
  everyPage,
  formatPageList,
  NO_CROP,
  withSide,
} from "./pdfCropModel.js";

// The crop tool's settings: margins, the pages to crop, and the Crop button. The area itself is
// drawn on the page (PdfCropOverlay).

const MM_PER_POINT = 25.4 / 72;
const PERCENT = 100;
const SIDES: readonly { side: CropSide; label: string }[] = [
  { side: "top", label: "Top" },
  { side: "bottom", label: "Bottom" },
  { side: "left", label: "Left" },
  { side: "right", label: "Right" },
];

export interface PdfCropPanelProps {
  pdf: PDFDocumentProxy;
  pageCount: number;
  /** The page the area is on, or the current page when there is no area. */
  page: number;
  /** Quarter turns the viewer adds to every page, in degrees. */
  rotation: number;
  /** Width and height of `page` as shown, in points. `null` until it has been drawn. */
  pageSize: { width: number; height: number } | null;
  area: CropInsets | null;
  onArea: (area: CropInsets | null) => void;
  /** The pages to crop, sorted. */
  selected: readonly number[];
  onSelect: (pages: number[]) => void;
  busy: boolean;
  error: string | null;
  /** What the last crop did. */
  status: string | null;
  onCrop: () => void;
  onRemoveCrop: () => void;
}

const button =
  "vr-press vr-focus rounded-md border px-3 py-1.5 text-sm font-semibold disabled:opacity-40";

/** A page's picture, drawn once it has come into view: a long document draws only what is looked at. */
function LazyThumb({ pdf, page, rotation }: { pdf: PDFDocumentProxy; page: number; rotation: number }) {
  const ref = useRef<HTMLSpanElement>(null);
  const [seen, setSeen] = useState(false);
  useEffect(() => {
    const element = ref.current;
    if (!element || seen) return;
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) setSeen(true);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [seen]);
  return (
    <span ref={ref} className="block" style={{ minHeight: seen ? undefined : 150 }}>
      {seen && <PdfPageThumb pdf={pdf} pageNumber={page} turnDegrees={rotation} />}
    </span>
  );
}

export function PdfCropPanel({
  pdf,
  pageCount,
  page,
  rotation,
  pageSize,
  area,
  onArea,
  selected,
  onSelect,
  busy,
  error,
  status,
  onCrop,
  onRemoveCrop,
}: PdfCropPanelProps) {
  const insets = area ?? NO_CROP;
  const anchor = useRef<number | null>(null);
  // What is being typed, until it reads as a page list; then the selection is the only truth.
  const [typed, setTyped] = useState<string | null>(null);
  const typedProblem = typed === null ? null : parsePageList(typed, pageCount);
  const chosen = new Set(selected);
  const select = (pages: number[]) => {
    setTyped(null);
    onSelect(pages);
  };
  const preset = (label: ReactNode, pages: number[]) => (
    <button
      type="button"
      className="vr-press vr-focus rounded-md border px-2 py-1 text-xs"
      style={{ borderColor: "var(--line)" }}
      onClick={() => select(pages)}
    >
      {label}
    </button>
  );
  const ready = !busy && selected.length > 0 && (typedProblem === null || typedProblem.ok);
  const count = selected.length === 1 ? "1 page" : `${selected.length} pages`;
  return (
    <form
      aria-label="Crop pages"
      // The browser would refuse dragged margins, which are not whole millimetres, without a word.
      noValidate
      className="flex flex-col gap-4 pt-2 text-sm"
      onSubmit={(event) => {
        event.preventDefault();
        if (area && ready) onCrop();
      }}
    >
      <p className="text-muted">
        Drag on the page over the part to keep. Drag its edges to adjust, then double-click it or
        choose Crop.
      </p>

      <fieldset disabled={busy || pageSize === null} className="flex flex-col gap-2">
        <legend className="pb-1 font-semibold">Margins to cut, in mm</legend>
        <div className="grid grid-cols-2 gap-2">
          {SIDES.map(({ side, label }) => {
            const length = pageSize
              ? (side === "left" || side === "right" ? pageSize.width : pageSize.height) * MM_PER_POINT
              : 0;
            return (
              <label key={side} className="flex items-center justify-between gap-2 text-muted">
                {label}
                <input
                  type="number"
                  min={0}
                  step="any"
                  value={Number((insets[side] * length).toFixed(1))}
                  onChange={(event) =>
                    onArea(withSide(insets, side, length > 0 ? Number(event.target.value) / length : 0))
                  }
                  className="w-20 rounded border bg-transparent px-1.5 py-1 text-paper"
                  style={{ borderColor: "var(--line)" }}
                />
              </label>
            );
          })}
        </div>
      </fieldset>

      {pageCount > 1 && (
        <fieldset disabled={busy} className="flex flex-col gap-2">
          <legend className="pb-1 font-semibold">Pages to crop</legend>
          <div className="flex flex-wrap gap-1.5">
            {preset("This page", [page])}
            {preset("All", everyPage(pageCount))}
            {preset("Odd", everyPage(pageCount, 1, 2))}
            {preset("Even", everyPage(pageCount, 2, 2))}
          </div>
          <input
            type="text"
            aria-label="Pages to crop, such as 1-3, 5"
            aria-invalid={typedProblem !== null && !typedProblem.ok}
            placeholder="1-3, 5"
            value={typed ?? formatPageList(selected)}
            onChange={(event) => {
              setTyped(event.target.value);
              const parsed = parsePageList(event.target.value, pageCount);
              if (parsed.ok) onSelect([...parsed.pages].sort((a, b) => a - b));
            }}
            onBlur={() => {
              if (typedProblem?.ok) setTyped(null);
            }}
            className="rounded border bg-transparent px-1.5 py-1 text-paper"
            style={{ borderColor: "var(--line)" }}
          />
          {typedProblem && !typedProblem.ok && (
            <p role="alert" className="text-xs text-paper">
              {typedProblem.message}
            </p>
          )}
          <p className="text-xs text-muted">
            Click pages to select them. Shift-click selects every page in between.
          </p>
          <ul
            aria-label="Pages"
            className="grid max-h-80 grid-cols-2 gap-2 overflow-y-auto rounded-md border p-2"
            style={{ borderColor: "var(--line)" }}
          >
            {everyPage(pageCount).map((number) => {
              const on = chosen.has(number);
              return (
                <li key={number}>
                  <button
                    type="button"
                    aria-pressed={on}
                    aria-label={`Page ${number}`}
                    onClick={(event) => {
                      select(clickPage(selected, number, anchor.current, event.shiftKey));
                      anchor.current = number;
                    }}
                    className="vr-focus flex w-full flex-col items-center gap-1 rounded-md p-1.5 text-xs"
                    style={{
                      outline: on ? "2px solid #1a73e8" : "1px solid transparent",
                      color: on ? "var(--paper)" : "var(--muted)",
                    }}
                  >
                    <span className="relative block overflow-hidden [&_canvas]:!h-auto [&_canvas]:!w-full">
                      <LazyThumb pdf={pdf} page={number} rotation={rotation} />
                      {on && area && (
                        <span
                          aria-hidden="true"
                          data-pdf-crop-preview={number}
                          className="absolute"
                          style={{
                            left: `${area.left * PERCENT}%`,
                            top: `${area.top * PERCENT}%`,
                            right: `${area.right * PERCENT}%`,
                            bottom: `${area.bottom * PERCENT}%`,
                            boxShadow: "0 0 0 1px #1a73e8, 0 0 0 999px rgb(0 0 0 / 0.45)",
                          }}
                        />
                      )}
                    </span>
                    {number}
                  </button>
                </li>
              );
            })}
          </ul>
        </fieldset>
      )}

      {/* Stays in view, however long the list of pages is. */}
      <div
        className="sticky -bottom-3 -mx-3 flex flex-col gap-2 border-t px-3 py-3"
        style={{ background: "var(--surface)", borderColor: "var(--line)" }}
      >
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="submit"
            className={button}
            style={{ background: "var(--paper)", color: "var(--ink)", borderColor: "var(--paper)" }}
            disabled={!ready || area === null}
          >
            {busy ? "Cropping…" : `Crop ${count}`}
          </button>
          <button
            type="button"
            className={button}
            style={{ borderColor: "var(--line)" }}
            disabled={!ready}
            onClick={onRemoveCrop}
            title="Shows the selected pages in full again"
          >
            Remove crop
          </button>
        </div>
        {error && (
          <p role="alert" className="text-paper">
            {error}
          </p>
        )}
        {status && !error && (
          <p role="status" className="text-muted">
            {status}
          </p>
        )}
        <p className="text-xs text-muted">
          Crop saves the file. The part cut off is hidden, not deleted: Remove crop brings it back.
          To take something out of the file for good, use Black out.
        </p>
      </div>
    </form>
  );
}
