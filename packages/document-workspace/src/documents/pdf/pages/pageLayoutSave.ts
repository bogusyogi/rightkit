/**
 * Save plan for a page-organiser change. It follows the same two steps as a text or annotation
 * save: the native side prepares and stages a candidate (`pageLayoutBridge.ts`), an isolated pdf.js
 * render checks it (`verifyPdfCandidate` in `../pdfSave.ts`), and only then does the existing
 * `commit_pdf_save` write it. The commit re-reads the source for same-file saves and refuses if the
 * digest changed, so the stale-file check is the one every save uses.
 *
 * The plan is single-use: a second `commit` is refused, because the native token is consumed by the
 * first one.
 */
import { verifyPdfCandidate, type VerifyPdfCandidateArgs } from "../pdfSave.js";
import { commitPdfSave } from "../pdfBridge.js";
import type { PdfCommitResult, PdfSavePlan, PreparedPdfSave } from "../pdfEditModel.js";

export interface PageEditSaveDeps {
  /** Isolated render check; defaults to the real pdf.js verifier. Injectable for tests. */
  verify?: (args: VerifyPdfCandidateArgs) => Promise<void>;
  /** Consumes a token and writes it; defaults to the existing `commit_pdf_save` bridge. */
  commit?: (token: string, targetPath?: string) => Promise<PdfCommitResult>;
}

/**
 * Renders the prepared candidate in isolation and returns the plan to commit it. Throws when the
 * render check fails; in that case nothing has been written and the caller shows that.
 */
export async function verifyPreparedPageEdit(
  prepared: PreparedPdfSave,
  deps: PageEditSaveDeps = {},
): Promise<PdfSavePlan> {
  const verify = deps.verify ?? verifyPdfCandidate;
  const commit = deps.commit ?? commitPdfSave;
  await verify({
    bytes: prepared.candidateBytes,
    pages: prepared.affectedPages,
    expectedText: prepared.expectedText,
  });
  let committed = false;
  return {
    async commit(targetPath?: string): Promise<PdfCommitResult> {
      if (committed) {
        throw new Error("This page change was already saved. Make the change again to save it.");
      }
      committed = true;
      return commit(prepared.token, targetPath);
    },
    async didCommit(): Promise<void> {
      /* No extra bookkeeping: the organiser's caller reloads the document from disk. */
    },
  };
}
