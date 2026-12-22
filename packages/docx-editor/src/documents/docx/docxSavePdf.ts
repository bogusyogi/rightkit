import { savePrintHostAsPdf } from "@rightkit/document-core/app/printPipelineShared";
import { docxPrintMarkup } from "./docxPrint.js";

/** The rendered pages that Print and Save as PDF both copy. Selectors are ordered most to least
 *  specific; the pane itself is the last resort. Null only when the pane is not mounted. */
export function docxPageSource(pane: HTMLElement | null): Element | null {
  if (!pane) return null;
  return (
    pane.querySelector(".paged-editor__pages") ??
    pane.querySelector("[class*='paged-editor']") ??
    pane.querySelector(".layout-page")?.parentElement ??
    pane
  );
}

/** Write the document's pages to a PDF the user chooses. Resolves false when the user cancels.
 *  Uses the same print-only markup as Print, so the PDF matches what Print would send. */
export function saveDocxAsPdf(source: Element, suggestedName: string): Promise<boolean> {
  const markup = docxPrintMarkup(source);
  return savePrintHostAsPdf((host) => {
    host.innerHTML = markup;
  }, suggestedName);
}

/** "Report.docx" becomes "Report.pdf". Accepts either path separator, and falls back to a plain
 *  name when the document path has no usable file name. */
export function suggestedPdfName(documentPath: string): string {
  const file = documentPath.split(/[\\/]/).pop() ?? "";
  const stem = file.replace(/\.docx$/i, "").trim();
  return `${stem || "Document"}.pdf`;
}
