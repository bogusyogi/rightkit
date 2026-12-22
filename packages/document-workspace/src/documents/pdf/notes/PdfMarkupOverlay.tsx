// Shows markup that is queued but not yet saved, drawn over one page. Once saved, pdf.js draws the
// real /Underline or /StrikeOut annotation itself, so the overlay is for pending marks only. It is
// decoration: pointer events pass through and the list of pending marks is available to screen
// readers through the notes panel.

import type { PdfAddMarkup } from "../pdfEditModel.js";
import { markupOverlayLines, type MarkupViewport } from "./textMarkup.js";

export interface PdfMarkupOverlayProps {
  /** Pending markup commands whose page is this one. */
  commands: readonly PdfAddMarkup[];
  viewport: MarkupViewport;
  width: number;
  height: number;
}

function colourOf(command: PdfAddMarkup): string {
  const { r, g, b, alpha } = command.color;
  const channel = (value: number) => Math.round(Math.min(1, Math.max(0, value)) * 255);
  return `rgba(${channel(r)}, ${channel(g)}, ${channel(b)}, ${Math.min(1, Math.max(0, alpha))})`;
}

export function PdfMarkupOverlay({ commands, viewport, width, height }: PdfMarkupOverlayProps) {
  if (commands.length === 0) return null;
  return (
    <svg
      aria-hidden="true"
      className="pointer-events-none absolute left-0 top-0 z-[5]"
      width={width}
      height={height}
      viewBox={`0 0 ${width} ${height}`}
    >
      {commands.flatMap((command) =>
        markupOverlayLines(command, viewport).map((line, index) => (
          <line
            key={`${command.id}-${index}`}
            x1={line.x1}
            y1={line.y1}
            x2={line.x2}
            y2={line.y2}
            stroke={colourOf(command)}
            strokeWidth={line.width}
            strokeLinecap="round"
          />
        )),
      )}
    </svg>
  );
}
