import { useId } from "react";
import type { PdfSearchableReport } from "./pdfSearchableBridge.js";

// The save action for a searchable copy of scanned pages. It is enabled only once text has been
// recognised. The result line says how many lines went into the layer and names any that did not.

export interface PdfSearchableSaveButtonProps {
  /** Pages that have recognised text. */
  pagesWithText: number;
  busy: boolean;
  disabled: boolean;
  /** Set when the last save failed; shown in plain words. */
  error: string | null;
  /** The report of the last successful save, if any. */
  report: PdfSearchableReport | null;
  onSave: () => void;
}

export function describeSearchableReport(report: PdfSearchableReport): string {
  const pages = report.pages.length === 1 ? "1 page" : `${report.pages.length} pages`;
  const lines = report.linesWritten === 1 ? "1 line" : `${report.linesWritten} lines`;
  const base = `Saved a searchable copy: ${lines} of text on ${pages}.`;
  if (report.linesSkipped.length === 0) return base;
  const skipped =
    report.linesSkipped.length === 1
      ? "1 line was not written"
      : `${report.linesSkipped.length} lines were not written`;
  return `${base} ${skipped}: it holds characters this text layer cannot encode.`;
}

export function PdfSearchableSaveButton({
  pagesWithText,
  busy,
  disabled,
  error,
  report,
  onSave,
}: PdfSearchableSaveButtonProps) {
  const noteId = useId();
  const enabled = !busy && !disabled && pagesWithText > 0;
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      <button
        type="button"
        onClick={onSave}
        disabled={!enabled}
        aria-describedby={noteId}
        className="vr-press vr-focus"
        style={{
          padding: "6px 12px",
          fontSize: 13,
          fontWeight: 600,
          color: "var(--ink)",
          background: "var(--paper)",
          border: 0,
          borderRadius: 6,
          cursor: enabled ? "pointer" : "default",
          opacity: enabled ? 1 : 0.5,
        }}
      >
        {busy ? "Saving searchable copy" : "Save as searchable PDF"}
      </button>
      <p id={noteId} style={{ margin: 0, fontSize: 12, color: "var(--muted)" }}>
        {pagesWithText > 0
          ? `Adds an invisible text layer to ${pagesWithText} recognised ${pagesWithText === 1 ? "page" : "pages"}. The page images are not changed.`
          : "Recognise the text of the scanned pages first."}
      </p>
      {error ? (
        <p role="alert" style={{ margin: 0, fontSize: 12, color: "var(--paper)" }}>
          {error}
        </p>
      ) : null}
      {report ? (
        <p role="status" style={{ margin: 0, fontSize: 12, color: "var(--paper)" }}>
          {describeSearchableReport(report)}
        </p>
      ) : null}
    </div>
  );
}
