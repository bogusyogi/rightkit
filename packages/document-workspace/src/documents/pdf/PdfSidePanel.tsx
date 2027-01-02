// The right-hand tool panel. Only one is open at a time; the viewer owns which one. Escape closes
// it (unless a child handled the key first, as the black-out box does), and the close button is
// labelled for screen readers.

import type { ReactNode } from "react";

export type PdfSidePanelKind = "notes" | "pages" | "crop" | "forms" | "redact" | "searchable";

export const PDF_SIDE_PANEL_TITLE: Readonly<Record<PdfSidePanelKind, string>> = {
  notes: "Notes and highlights",
  pages: "Pages",
  crop: "Crop pages",
  forms: "Fill form",
  redact: "Black out",
  searchable: "Make searchable",
};

export function PdfSidePanel({
  kind,
  onClose,
  children,
}: {
  kind: PdfSidePanelKind;
  onClose: () => void;
  children: ReactNode;
}) {
  const titleId = `pdf-side-panel-${kind}`;
  return (
    <section
      aria-labelledby={titleId}
      className="no-print flex h-full w-80 max-w-[40vw] shrink-0 flex-col border-l"
      style={{ borderColor: "var(--line)", background: "var(--surface)", color: "var(--paper)" }}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.stopPropagation();
          onClose();
        }
      }}
    >
      <header className="flex items-center justify-between px-3 py-2">
        <h2 id={titleId} className="text-sm font-semibold">
          {PDF_SIDE_PANEL_TITLE[kind]}
        </h2>
        <button
          type="button"
          onClick={onClose}
          aria-label={`Close ${PDF_SIDE_PANEL_TITLE[kind].toLowerCase()} panel`}
          className="rounded px-2 py-1 text-xs focus-visible:outline focus-visible:outline-2"
        >
          Close
        </button>
      </header>
      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto px-3 pb-3">{children}</div>
    </section>
  );
}
