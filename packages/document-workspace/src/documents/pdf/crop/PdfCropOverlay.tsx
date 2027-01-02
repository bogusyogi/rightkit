import { type KeyboardEvent, type PointerEvent, useRef, useState } from "react";
import {
  areaFromCorners,
  dragArea,
  type CropGrip,
  type CropInsets,
} from "./pdfCropModel.js";

// The area to keep, drawn on the page. Drag on the page to mark it, drag its edges, corners or
// inside to change it, double-click inside to crop. Keyboard: with the area focused, arrow keys
// move it, Shift with arrow keys moves its right and bottom edges, Enter crops, Escape clears it.

export interface PdfCropOverlayProps {
  pageNumber: number;
  /** The area on this page, or `null` when there is none. */
  area: CropInsets | null;
  onChange: (area: CropInsets | null) => void;
  onCrop: () => void;
  disabled?: boolean;
}

interface Drag {
  grip: CropGrip | "draw";
  /** Where the pointer went down, in fractions of the page. */
  x: number;
  y: number;
  from: CropInsets | null;
}

const KEY_STEP = 0.01;
const PERCENT = 100;
const GRIPS: readonly { grip: Exclude<CropGrip, "move">; left: number; top: number; cursor: string }[] = [
  { grip: "nw", left: 0, top: 0, cursor: "nwse-resize" },
  { grip: "n", left: 50, top: 0, cursor: "ns-resize" },
  { grip: "ne", left: 100, top: 0, cursor: "nesw-resize" },
  { grip: "e", left: 100, top: 50, cursor: "ew-resize" },
  { grip: "se", left: 100, top: 100, cursor: "nwse-resize" },
  { grip: "s", left: 50, top: 100, cursor: "ns-resize" },
  { grip: "sw", left: 0, top: 100, cursor: "nesw-resize" },
  { grip: "w", left: 0, top: 50, cursor: "ew-resize" },
];

export function PdfCropOverlay({
  pageNumber,
  area,
  onChange,
  onCrop,
  disabled = false,
}: PdfCropOverlayProps) {
  const rootRef = useRef<HTMLDivElement>(null);
  const [drag, setDrag] = useState<Drag | null>(null);

  const at = (event: { clientX: number; clientY: number }): { x: number; y: number } => {
    const bounds = rootRef.current?.getBoundingClientRect();
    if (!bounds || bounds.width === 0 || bounds.height === 0) return { x: 0, y: 0 };
    return {
      x: (event.clientX - bounds.left) / bounds.width,
      y: (event.clientY - bounds.top) / bounds.height,
    };
  };

  const begin = (event: PointerEvent, grip: Drag["grip"]) => {
    if (disabled || event.button !== 0) return;
    event.stopPropagation();
    rootRef.current?.setPointerCapture(event.pointerId);
    setDrag({ grip, ...at(event), from: area });
  };

  const move = (event: PointerEvent) => {
    if (!drag) return;
    const point = at(event);
    if (drag.grip === "draw") {
      const drawn = areaFromCorners(drag.x, drag.y, point.x, point.y);
      if (drawn) onChange(drawn);
    } else if (drag.from) {
      onChange(dragArea(drag.from, drag.grip, point.x - drag.x, point.y - drag.y));
    }
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (disabled || !area) return;
    if (event.key === "Enter") {
      event.preventDefault();
      onCrop();
      return;
    }
    if (event.key === "Escape") {
      // Stop here so the side panel's Escape (close) does not also fire.
      event.preventDefault();
      event.stopPropagation();
      onChange(null);
      return;
    }
    const steps: Record<string, [number, number]> = {
      ArrowLeft: [-KEY_STEP, 0],
      ArrowRight: [KEY_STEP, 0],
      ArrowUp: [0, -KEY_STEP],
      ArrowDown: [0, KEY_STEP],
    };
    const step = steps[event.key];
    if (!step) return;
    event.preventDefault();
    onChange(dragArea(area, event.shiftKey ? "se" : "move", step[0], step[1]));
  };

  return (
    <div
      ref={rootRef}
      role="region"
      aria-label={`Crop page ${pageNumber}`}
      aria-disabled={disabled}
      data-pdf-crop-page={pageNumber}
      onPointerDown={(event) => begin(event, "draw")}
      onPointerMove={move}
      onPointerUp={() => setDrag(null)}
      onPointerCancel={() => {
        if (drag) onChange(drag.from);
        setDrag(null);
      }}
      // Here, not on the area: the overlay captures the pointer for drags, so it gets the clicks too.
      onDoubleClick={(event) => {
        if (disabled || !area) return;
        const { x, y } = at(event);
        const inside = x >= area.left && x <= 1 - area.right && y >= area.top && y <= 1 - area.bottom;
        if (inside) onCrop();
      }}
      style={{
        position: "absolute",
        inset: 0,
        // A redrawn page appends its canvas after this overlay; the area must stay above it.
        zIndex: 5,
        overflow: "hidden",
        cursor: disabled ? "default" : "crosshair",
        touchAction: "none",
        userSelect: "none",
      }}
    >
      {area && (
        <div
          role="group"
          // biome-ignore lint/a11y/noNoninteractiveTabindex: the area is moved with the arrow keys.
          tabIndex={disabled ? -1 : 0}
          aria-label={`Area to keep on page ${pageNumber}. Arrow keys move it, Shift with arrow keys resizes it, Enter crops, Escape clears it.`}
          data-pdf-crop-area=""
          onPointerDown={(event) => begin(event, "move")}
          onKeyDown={onKeyDown}
          className="focus-visible:outline focus-visible:outline-2"
          style={{
            position: "absolute",
            left: `${area.left * PERCENT}%`,
            top: `${area.top * PERCENT}%`,
            right: `${area.right * PERCENT}%`,
            bottom: `${area.bottom * PERCENT}%`,
            border: "1px solid #fff",
            outlineColor: "#1a73e8",
            // Everything outside the area is darkened, up to the edge of the page.
            boxShadow: "0 0 0 1px #1a73e8, 0 0 0 9999px rgb(0 0 0 / 0.45)",
            cursor: disabled ? "default" : "move",
          }}
        >
          {!disabled &&
            GRIPS.map(({ grip, left, top, cursor }) => (
              <span
                key={grip}
                aria-hidden="true"
                data-pdf-crop-grip={grip}
                onPointerDown={(event) => begin(event, grip)}
                style={{
                  position: "absolute",
                  // Kept inside the area, so that it can be caught at the edge of the page too.
                  left: `${left}%`,
                  top: `${top}%`,
                  transform: `translate(${-left}%, ${-top}%)`,
                  width: 14,
                  height: 14,
                  background: "#fff",
                  border: "2px solid #1a73e8",
                  borderRadius: 3,
                  cursor,
                }}
              />
            ))}
        </div>
      )}
    </div>
  );
}
