// Every fixed sentence the workspace logic shows. The host words them and passes one object as
// `configureDocumentWorkspace({ notices })`; values are strings, or functions of plain data.
import { workspaceConfig } from "./config.js";

export interface WorkspaceNotices {
  /** `patch`: the update is a patch release. */
  updateReady: (appName: string, version: string, patch: boolean) => string;
  documentContentsCopied: string;
  copiedToClipboard: string;
  clipboardCopyFailed: string;
  renderedMarkdownCopied: string;
  markdownCopied: string;
  copyAsMarkdownFailed: (error: string) => string;
  markdownRendererLoading: string;
  exported: (fileName: string) => string;
  exportedWithWarnings: (fileName: string, warnings: number) => string;
  exportFailed: (error: string) => string;
  pastedFromClipboard: string;
  clipboardEmpty: string;
  duplicatedAsDraft: string;

  crashTitle: (name: string) => string;
  crashText: string;
  crashReload: string;
  crashReloadLabel: (name: string) => string;
  crashCloseTab: string;

  databaseQuarantined: (appName: string, keptAt: string) => string;
  databaseUnavailable: (appName: string) => string;
  recoveryCopyFailed: (fileName: string) => string;
  setupBlockEditNotPreserved: string;
  setupPreserveFailed: (error: string) => string;
  setupRestoreFailed: (error: string) => string;
  setupUnsavedPdf: (fileName: string) => string;
  setupNotPreserved: (fileName: string) => string;
  setupRecoveryDataMissing: (fileName: string) => string;
  sessionFilesMissing: (count: number) => string;

  closeAllCancelled: (fileName: string) => string;
  quitCancelled: (fileName: string) => string;

  unsupportedFileType: (appName: string, extension: string | undefined) => string;
  openUrlRejected: string;
  cannotFrameOwnOrigin: (appName: string) => string;

  saved: (fileName: string) => string;
  savedNewerEditsRemain: (fileName: string) => string;
  saveFailed: (reason: string) => string;
  /** Save As names a file that another tab shows with unsaved edits. */
  saveTargetHasEdits: (fileName: string) => string;
  imageCopyExtensions: string;
  pdfSerializeFailed: string;
  undecodableSaveRefused: string;
  noChangesToSave: string;
  pdfChangedOnDisk: string;
  fileIdentityRefreshFailed: string;
  untitledFileName: (extension: string) => string;

  reopenFailed: string;
  blockSourceChanged: string;
  reloadFailed: string;

  webPrintUnsupported: string;
  printDialogFailed: string;
  printedWithWarnings: (warnings: number) => string;
  savedAsPdf: string;
  saveAsPdfFailed: (error: string) => string;
  /** File name offered for a PDF of a document that has none of its own. */
  pdfFallbackName: string;

  distractionFreeHint: (escapeKey: string, shortcut: string) => string;
  editCannotFinish: string;
  legalReceiptMismatch: string;

  folderSearchUnavailable: string;
  folderSearchRunning: (matches: number, files: number) => string;
  folderSearchStopped: (matches: number, files: number) => string;
  folderSearchLimitReached: (matches: number, files: number) => string;
  folderSearchDone: (matches: number, files: number) => string;
  searchSkippedTooLarge: (count: number) => string;
  searchSkippedBinary: (count: number) => string;
  searchUnreadable: (count: number) => string;
  searchNotSearched: (parts: string[]) => string;
}

/** The host's sentences, read where they are used. */
export function notices(): WorkspaceNotices {
  const configured = workspaceConfig().notices;
  if (!configured) {
    throw new Error("notices(): call configureDocumentWorkspace({ notices }) before the workspace runs");
  }
  return configured;
}
