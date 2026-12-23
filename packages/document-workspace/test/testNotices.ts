// Plain test words for the workspace notices: each one names its key and carries its data.
import { configureDocumentWorkspace } from "../src/config.js";
import type { WorkspaceNotices } from "../src/notices.js";

const say =
  (key: string) =>
  (...data: unknown[]) =>
    `${key}: ${data.join(", ")}`;

export const testNotices: WorkspaceNotices = {
  updateReady: say("updateReady"),
  documentContentsCopied: "documentContentsCopied",
  copiedToClipboard: "copiedToClipboard",
  clipboardCopyFailed: "clipboardCopyFailed",
  renderedMarkdownCopied: "renderedMarkdownCopied",
  markdownCopied: "markdownCopied",
  copyAsMarkdownFailed: say("copyAsMarkdownFailed"),
  markdownRendererLoading: "markdownRendererLoading",
  exported: say("exported"),
  exportedWithWarnings: say("exportedWithWarnings"),
  exportFailed: say("exportFailed"),
  pastedFromClipboard: "pastedFromClipboard",
  clipboardEmpty: "clipboardEmpty",
  duplicatedAsDraft: "duplicatedAsDraft",
  crashTitle: say("crashTitle"),
  crashText: "crashText",
  crashReload: "crashReload",
  crashReloadLabel: say("crashReloadLabel"),
  crashCloseTab: "crashCloseTab",
  databaseQuarantined: say("databaseQuarantined"),
  databaseUnavailable: say("databaseUnavailable"),
  recoveryCopyFailed: say("recoveryCopyFailed"),
  setupBlockEditNotPreserved: "setupBlockEditNotPreserved",
  setupPreserveFailed: say("setupPreserveFailed"),
  setupRestoreFailed: say("setupRestoreFailed"),
  setupUnsavedPdf: say("setupUnsavedPdf"),
  setupNotPreserved: say("setupNotPreserved"),
  setupRecoveryDataMissing: say("setupRecoveryDataMissing"),
  sessionFilesMissing: say("sessionFilesMissing"),
  closeAllCancelled: say("closeAllCancelled"),
  quitCancelled: say("quitCancelled"),
  unsupportedFileType: say("unsupportedFileType"),
  openUrlRejected: "openUrlRejected",
  cannotFrameOwnOrigin: say("cannotFrameOwnOrigin"),
  saved: say("saved"),
  savedNewerEditsRemain: say("savedNewerEditsRemain"),
  saveFailed: say("saveFailed"),
  saveTargetHasEdits: say("saveTargetHasEdits"),
  imageCopyExtensions: "imageCopyExtensions",
  pdfSerializeFailed: "pdfSerializeFailed",
  undecodableSaveRefused: "undecodableSaveRefused",
  noChangesToSave: "noChangesToSave",
  pdfChangedOnDisk: "pdfChangedOnDisk",
  fileIdentityRefreshFailed: "fileIdentityRefreshFailed",
  // A usable file name: it is handed to the save dialog.
  untitledFileName: (extension) => `untitled.${extension}`,
  reopenFailed: "reopenFailed",
  blockSourceChanged: "blockSourceChanged",
  reloadFailed: "reloadFailed",
  webPrintUnsupported: "webPrintUnsupported",
  printDialogFailed: "printDialogFailed",
  printedWithWarnings: say("printedWithWarnings"),
  savedAsPdf: "savedAsPdf",
  saveAsPdfFailed: say("saveAsPdfFailed"),
  pdfFallbackName: "pdfFallbackName",
  distractionFreeHint: say("distractionFreeHint"),
  editCannotFinish: "editCannotFinish",
  legalReceiptMismatch: "legalReceiptMismatch",
  folderSearchUnavailable: "folderSearchUnavailable",
  folderSearchRunning: say("folderSearchRunning"),
  folderSearchStopped: say("folderSearchStopped"),
  folderSearchLimitReached: say("folderSearchLimitReached"),
  folderSearchDone: say("folderSearchDone"),
  searchSkippedTooLarge: say("searchSkippedTooLarge"),
  searchSkippedBinary: say("searchSkippedBinary"),
  searchUnreadable: say("searchUnreadable"),
  searchNotSearched: say("searchNotSearched"),
};

export function configureTestNotices(): void {
  configureDocumentWorkspace({ appName: "App", appVersion: "0.0.0", notices: testNotices });
}
