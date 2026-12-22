// Side list of every saved note and highlight in the document: page, kind and the covered text.
// Selecting a row jumps to its page. Read-only; the list never edits the document.

import { PDF_NOTE_KIND_LABEL, type PdfNoteEntry } from "./pdfNoteList.js";
import type { PdfNotesState } from "./usePdfNotes.js";

export interface PdfNotesPanelProps {
  state: PdfNotesState;
  onJump: (page: number) => void;
}

/** The notes list body. The right-hand panel frame (title, Close, Escape) is PdfSidePanel. */
export function PdfNotesPanel({ state, onJump }: PdfNotesPanelProps) {
  return <PanelBody state={state} onJump={onJump} />;
}

function PanelBody({ state, onJump }: { state: PdfNotesState; onJump: (page: number) => void }) {
  if (state.status === "idle" || state.status === "loading") {
    return (
      <p className="px-3 text-sm" role="status">
        Reading notes…
      </p>
    );
  }
  if (state.status === "failed") {
    return (
      <p role="alert" className="px-3 text-sm">
        {state.message}
      </p>
    );
  }
  const { entries, truncated } = state.listing;
  if (entries.length === 0) {
    return (
      <p className="px-3 text-sm" style={{ color: "var(--muted)" }}>
        This document has no saved highlights, underlines, strikeouts, drawings, text notes or
        images yet.
      </p>
    );
  }
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {truncated ? (
        <p role="status" className="px-3 pb-2 text-xs" style={{ color: "var(--muted)" }}>
          Only the first {entries.length} notes are listed.
        </p>
      ) : null}
      <ul className="min-h-0 flex-1 overflow-y-auto" aria-label="Notes in page order">
        {entries.map((entry) => (
          <li key={entry.key}>
            <button
              type="button"
              onClick={() => onJump(entry.page)}
              aria-label={`${PDF_NOTE_KIND_LABEL[entry.kind]}${entry.excerpt ? `: ${entry.excerpt}` : ""}`}
              className="flex w-full flex-col items-start gap-0.5 px-3 py-2 text-left text-sm focus-visible:outline focus-visible:outline-2 focus-visible:-outline-offset-2"
            >
              <span className="font-medium">{PDF_NOTE_KIND_LABEL[entry.kind]}</span>
              {entry.excerpt !== "" ? (
                <span className="line-clamp-3 text-xs" style={{ color: "var(--muted)" }}>
                  {entry.excerpt}
                </span>
              ) : null}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
