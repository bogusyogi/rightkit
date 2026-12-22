import type { OcrLine } from "../pdfOcr.js";
import type { PdfSearchableReport } from "./pdfSearchableBridge.js";
import { prepareSearchableSave, saveStagedSearchablePdf } from "./pdfSearchableBridge.js";
import { searchablePagesInput } from "./pdfSearchableModel.js";
import type { PdfCommitResult } from "../pdfEditModel.js";

/** What a successful save returns: the report of written and skipped lines, and the commit. */
export interface PdfSearchableApplied {
  report: PdfSearchableReport;
  commit: PdfCommitResult;
}

/** Saves the recognised text of the scanned pages as an invisible layer and resolves with what was
 *  written. Lines that could not be written are listed in the report, never dropped silently. */
export async function saveSearchablePdf(
  path: string,
  expectedSourceSha256: string,
  linesByPage: ReadonlyMap<number, readonly OcrLine[]>,
): Promise<PdfSearchableApplied> {
  const pages = searchablePagesInput(linesByPage);
  if (pages.length === 0) {
    throw new Error("No recognised text to save. Recognise the text first.");
  }
  const staged = await prepareSearchableSave(path, expectedSourceSha256, pages);
  const commit = await saveStagedSearchablePdf(staged.token);
  return { report: staged.report, commit };
}
