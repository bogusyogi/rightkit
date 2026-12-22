// Loads the notes list for an open document while the list is enabled. Reloads when `refreshKey`
// changes (the caller bumps it after a save). A load that is superseded or unmounted is dropped.

import { useEffect, useState } from "react";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { loadPdfNotes, type PdfNoteListing } from "./pdfNoteLoader.js";

export type PdfNotesState =
  | { status: "idle" }
  | { status: "loading" }
  | { status: "ready"; listing: PdfNoteListing }
  | { status: "failed"; message: string };

export function usePdfNotes(
  pdf: PDFDocumentProxy | null,
  enabled: boolean,
  refreshKey: number,
): PdfNotesState {
  const [state, setState] = useState<PdfNotesState>({ status: "idle" });

  useEffect(() => {
    if (!enabled || pdf === null) {
      setState({ status: "idle" });
      return;
    }
    let current = true;
    setState({ status: "loading" });
    loadPdfNotes(pdf, () => current)
      .then((listing) => {
        if (!current || listing === null) return;
        setState({ status: "ready", listing });
      })
      .catch(() => {
        if (!current) return;
        setState({
          status: "failed",
          message: "The notes in this document could not be read. Try again after saving.",
        });
      });
    return () => {
      current = false;
    };
  }, [pdf, enabled, refreshKey]);

  return state;
}
