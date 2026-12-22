import { describePdfError } from "../forms/pdfStagedSave.js";
import { commitPdfSave } from "../pdfBridge.js";
import type { PdfRedactReport } from "./pdfRedactBridge.js";
import { prepareRedactionSave, verifyRedactedFile } from "./pdfRedactBridge.js";
import type { PdfCommitResult } from "../pdfEditModel.js";
import { type RedactArea, toRedactAreaInputs } from "./pdfRedactModel.js";

/** What a successful redaction returns: the host's report and the commit, so the viewer can reload
 *  the saved revision the same way it does after any other save. */
export interface PdfRedactApplied {
  report: PdfRedactReport;
  commit: PdfCommitResult;
}

/** Applies the marked areas for good and saves the file. Resolves only when the saved file has
 *  been read back and checked; any failure is thrown with a plain-words message. */
export async function applyRedaction(
  path: string,
  expectedSourceSha256: string,
  areas: readonly RedactArea[],
): Promise<PdfRedactApplied> {
  const inputs = toRedactAreaInputs(areas);
  if (inputs.length === 0) {
    throw new Error("Mark at least one area before redacting.");
  }

  // The host checks the result before it is staged. Nothing is written until the commit below.
  const staged = await prepareRedactionSave(path, expectedSourceSha256, inputs);
  const commit = await commitPdfSave(staged.token);

  // The file is written now. Check the bytes on disk; a failed check is reported as a failure.
  try {
    await verifyRedactedFile(path, inputs);
  } catch (error) {
    throw new Error(
      `The file was saved, but the check of the saved file failed, so this is not reported as a redaction. ${describePdfError(error)}`,
    );
  }
  return { report: staged.report, commit };
}
