import { type KeyboardEvent, type PointerEvent, useRef, useState } from "react";
import { type PdfUserPoint, type PdfUserRect, isUsableRect, rectFromCorners } from "./pdfRedactModel.js";

// Mark an area to redact on a page. Pointer: drag. Keyboard: focus the page's "Keyboard area" box,
// arrow keys move it, Shift plus arrow keys resize it, Enter adds it, Escape discards it. Marks
// drawn here are not redactions until the person confirms them in PdfRedactBar. The viewer
// supplies `toPdfPoint`, which inverts the page viewport, so the rectangle is in PDF user space.

export interface CssBox {
  id: string;
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface PdfRedactOverlayProps {
  pageNumber: number;
  /** Marked areas on this page, already converted to CSS pixels relative to this overlay. */
  boxes: readonly CssBox[];
  /** Maps a point relative to this overlay (CSS pixels) to PDF user space. */
  toPdfPoint: (cssX: number, cssY: number) => PdfUserPoint;
  /** Called with a usable area in PDF user space when a drag ends or Enter is pressed. */
  onAdd: (rect: PdfUserRect) => void;
  disabled?: boolean;
}

interface Drag {
  startX: number;
  startY: number;
  currentX: number;
  currentY: number;
}

interface KeyBox {
  left: number;
  top: number;
  width: number;
  height: number;
}

const KEY_MOVE_PX = 4;
const KEY_RESIZE_PX = 4;
const KEY_MIN_PX = 8;
const KEY_DEFAULT_WIDTH = 160;
const KEY_DEFAULT_HEIGHT = 48;

function localPoint(event: PointerEvent<HTMLDivElement>): { x: number; y: number } {
  const bounds = event.currentTarget.getBoundingClientRect();
  return { x: event.clientX - bounds.left, y: event.clientY - bounds.top };
}

export function PdfRedactOverlay({
  pageNumber,
  boxes,
  toPdfPoint,
  onAdd,
  disabled = false,
}: PdfRedactOverlayProps) {
  const [drag, setDrag] = useState<Drag | null>(null);
  const [keyBox, setKeyBox] = useState<KeyBox | null>(null);
  const [keyFocused, setKeyFocused] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  const finish = (event: PointerEvent<HTMLDivElement>) => {
    if (!drag) return;
    const end = localPoint(event);
    setDrag(null);
    const rect = rectFromCorners(toPdfPoint(drag.startX, drag.startY), toPdfPoint(end.x, end.y));
    if (isUsableRect(rect)) onAdd(rect);
  };

  // The keyboard box starts centred on the page the first time it is used.
  const currentKeyBox = (): KeyBox => {
    if (keyBox) return keyBox;
    const width = rootRef.current?.clientWidth ?? KEY_DEFAULT_WIDTH * 2;
    const height = rootRef.current?.clientHeight ?? KEY_DEFAULT_HEIGHT * 2;
    return {
      left: Math.max(0, width / 2 - KEY_DEFAULT_WIDTH / 2),
      top: Math.max(0, height / 2 - KEY_DEFAULT_HEIGHT / 2),
      width: KEY_DEFAULT_WIDTH,
      height: KEY_DEFAULT_HEIGHT,
    };
  };

  const onKeyBoxKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (disabled) return;
    const box = currentKeyBox();
    const resize = event.shiftKey;
    let next: KeyBox | null = null;
    switch (event.key) {
      case "ArrowLeft":
        next = resize
          ? { ...box, width: Math.max(KEY_MIN_PX, box.width - KEY_RESIZE_PX) }
          : { ...box, left: Math.max(0, box.left - KEY_MOVE_PX) };
        break;
      case "ArrowRight":
        next = resize
          ? { ...box, width: box.width + KEY_RESIZE_PX }
          : { ...box, left: box.left + KEY_MOVE_PX };
        break;
      case "ArrowUp":
        next = resize
          ? { ...box, height: Math.max(KEY_MIN_PX, box.height - KEY_RESIZE_PX) }
          : { ...box, top: Math.max(0, box.top - KEY_MOVE_PX) };
        break;
      case "ArrowDown":
        next = resize
          ? { ...box, height: box.height + KEY_RESIZE_PX }
          : { ...box, top: box.top + KEY_MOVE_PX };
        break;
      case "Enter": {
        event.preventDefault();
        const rect = rectFromCorners(
          toPdfPoint(box.left, box.top),
          toPdfPoint(box.left + box.width, box.top + box.height),
        );
        if (isUsableRect(rect)) {
          onAdd(rect);
          setKeyBox(currentKeyBox());
        }
        return;
      }
      case "Escape":
        // Stop here so the side panel's Escape (close) does not also fire.
        event.stopPropagation();
        setKeyBox(null);
        return;
      default:
        return;
    }
    event.preventDefault();
    const pageWidth = rootRef.current?.clientWidth ?? next.width;
    const pageHeight = rootRef.current?.clientHeight ?? next.height;
    const width = Math.min(next.width, pageWidth);
    const height = Math.min(next.height, pageHeight);
    setKeyBox({
      left: Math.min(next.left, pageWidth - width),
      top: Math.min(next.top, pageHeight - height),
      width,
      height,
    });
  };

  const shownKeyBox = keyFocused ? (keyBox ?? null) : null;

  return (
    <div
      ref={rootRef}
      role="region"
      aria-label={`Mark areas to black out on page ${pageNumber}`}
      aria-disabled={disabled}
      onPointerDown={(event) => {
        if (disabled || event.button !== 0) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        const start = localPoint(event);
        setDrag({ startX: start.x, startY: start.y, currentX: start.x, currentY: start.y });
      }}
      onPointerMove={(event) => {
        if (!drag) return;
        const point = localPoint(event);
        setDrag({ ...drag, currentX: point.x, currentY: point.y });
      }}
      onPointerUp={finish}
      onPointerCancel={() => setDrag(null)}
      style={{
        position: "absolute",
        inset: 0,
        // A redrawn page appends its canvas after this overlay; the marks must stay above it.
        zIndex: 5,
        cursor: disabled ? "default" : "crosshair",
        touchAction: "none",
        userSelect: "none",
      }}
    >
      {boxes.map((box) => (
        <div
          key={box.id}
          aria-hidden="true"
          style={{
            position: "absolute",
            left: box.left,
            top: box.top,
            width: box.width,
            height: box.height,
            background: "#000",
            opacity: 0.35,
            outline: "1px dashed #000",
            pointerEvents: "none",
          }}
        />
      ))}
      {drag ? (
        <div
          aria-hidden="true"
          style={{
            position: "absolute",
            left: Math.min(drag.startX, drag.currentX),
            top: Math.min(drag.startY, drag.currentY),
            width: Math.abs(drag.currentX - drag.startX),
            height: Math.abs(drag.currentY - drag.startY),
            border: "1px dashed #000",
            background: "#000",
            opacity: 0.2,
            pointerEvents: "none",
          }}
        />
      ) : null}
      {disabled ? null : (
        <div
          role="group"
          onPointerDown={(event) => event.stopPropagation()}
          aria-label={`Keyboard area on page ${pageNumber}. Arrow keys move, Shift and arrow keys resize, Enter adds, Escape discards.`}
          className="absolute bottom-2 left-2 rounded px-2 py-1 text-xs focus-within:outline focus-within:outline-2"
          style={{ background: "var(--panel)", color: "var(--paper)" }}
        >
          <span className="sr-only">Keyboard area on page {pageNumber}</span>
          <button
            type="button"
            aria-label={`Keyboard black-out area on page ${pageNumber}`}
            className="rounded px-2 py-1 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2"
            onFocus={() => {
              setKeyBox(currentKeyBox());
              setKeyFocused(true);
            }}
            onBlur={() => setKeyFocused(false)}
            onKeyDown={onKeyBoxKeyDown}
          >
            Keyboard area
          </button>
        </div>
      )}
      {shownKeyBox ? (
        <div
          aria-hidden="true"
          style={{
            position: "absolute",
            left: shownKeyBox.left,
            top: shownKeyBox.top,
            width: shownKeyBox.width,
            height: shownKeyBox.height,
            border: "2px solid #000",
            background: "#000",
            opacity: 0.25,
            pointerEvents: "none",
          }}
        />
      ) : null}
    </div>
  );
}
