import { describePdfError } from "../forms/pdfStagedSave.js";
import { commitPdfSave } from "../pdfBridge.js";
import type { PdfRedactReport } from "./pdfRedactBridge.js";
import { prepareRedactionSave, verifyRedactedFile } from "./pdfRedactBridge.js";
import type { PdfCommitResult } from "../pdfEditModel.js";
import { type RedactArea, toRedactAreaInputs } from "./pdfRedactModel.js";

/** What a successful redaction returns: the host's report and the commit of the new file. */
export interface PdfRedactApplied {
  report: PdfRedactReport;
  commit: PdfCommitResult;
}

/** The name offered for the redacted copy. */
export function suggestedRedactedName(path: string): string {
  const name = (path.split(/[\\/]/).pop() ?? path).replace(/\.pdf$/i, "");
  return `${name} redacted.pdf`;
}

/** Applies the marked areas and saves the result as a new file at `targetPath`; the open document
 *  is never written. Resolves only when the new file has been read back and checked; any failure is
 *  thrown with a plain-words message. */
export async function applyRedaction(
  path: string,
  expectedSourceSha256: string,
  areas: readonly RedactArea[],
  targetPath: string,
): Promise<PdfRedactApplied> {
  const inputs = toRedactAreaInputs(areas);
  if (inputs.length === 0) {
    throw new Error("Mark at least one area before redacting.");
  }
  if (targetPath.trim().toLowerCase() === path.trim().toLowerCase()) {
    throw new Error("Choose a new file name. The original is kept, so it cannot be replaced.");
  }

  // The host checks the result before it is staged. Nothing is written until the commit below.
  const staged = await prepareRedactionSave(path, expectedSourceSha256, inputs);
  const commit = await commitPdfSave(staged.token, targetPath);

  // The file is written now. Check the bytes on disk; a failed check is reported as a failure.
  try {
    await verifyRedactedFile(commit.committedPath, inputs);
  } catch (error) {
    throw new Error(
      `The copy was saved, but checking it failed, so do not share it as redacted. ${describePdfError(error)}`,
    );
  }
  return { report: staged.report, commit };
}
