import { useCallback } from "react";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";
import { finishPdfRequest, printToPdfFile } from "@rightkit/document-core/app/printPipelineShared";
import {
  editImageExternal,
  printCurrentWebview,
  saveFileDialog,
} from "@rightkit/document-core/state/tauriBridge";
import { errorMessage } from "@rightkit/document-core/state/errors";
import { toast } from "@rightkit/platform-ui/headless";
import { logError, logEvent } from "@rightkit/document-core/state/diagnostics";
import { documentEvent } from "@rightkit/document-core/host";
import { notices } from "../notices.js";

/** Lazy PDF print path: the pdf.js rasterizer stays out of the shell's entry chunk and resolves the
 *  same module the on-screen PDF viewer already loaded (see documents/pdf/pdfPrinting.ts). */
const printPdf = (assetUrl: string): Promise<boolean> =>
  import("../documents/pdf/pdfPrinting.js").then((m) => m.printPdf(assetUrl));

/** External-edit and print entry points (no shared document state beyond the error setter). */
export function useDocumentOutputActions(setError: (message: string | null) => void) {
  const onEditImageExternal = useCallback(
    (doc: LoadedDocument | null) => {
      if (doc?.format !== "image") return;
      void editImageExternal(doc.path).catch((e) => setError(errorMessage(e)));
    },
    [setError],
  );

  /** `mode` sizes an image on the page: "fit" (the default) or "actual" (its pixel size). */
  const onPrint = useCallback((doc: LoadedDocument | null, mode: "fit" | "actual" = "fit") => {
    if (doc?.format === "web") {
      toast(notices().webPrintUnsupported, "info");
      return;
    }
    if (doc?.format === "pdf" && doc.assetUrl) {
      void printPdf(doc.assetUrl)
        .then((printed) => {
          if (printed) return;
          logError("print:failed:pdf");
          toast(notices().printDialogFailed, "error");
        })
        .catch(() => {
          logError("print:failed:pdf");
          toast(notices().printDialogFailed, "error");
        });
      return;
    }
    if (!window.dispatchEvent(new CustomEvent(documentEvent("print"), { cancelable: true, detail: { mode } }))) return;
    // Frame previews claim print above; native documents use the window-level print command.
    logEvent("print:requested");
    void printCurrentWebview().then((printed) => {
      if (printed) return;
      logError("print:failed");
      toast(notices().printDialogFailed, "error");
    });
  }, []);

  /** Any format that prints can be saved as a PDF: the same print content, written to a file. */
  const onSaveAsPdf = useCallback((doc: LoadedDocument | null) => {
    if (!doc || doc.format === "pdf" || doc.format === "web") return;
    void (async () => {
      const name = doc.displayName.replace(/\.[^.]+$/, "") || notices().pdfFallbackName;
      const path = await saveFileDialog(`${name}.pdf`, "pdf");
      if (!path) return;
      await printToPdfFile(() => {
        if (!window.dispatchEvent(new Event(documentEvent("print"), { cancelable: true }))) return;
        return finishPdfRequest();
      }, path);
      toast(notices().savedAsPdf, "success");
    })().catch((error: unknown) => {
      logError("save-as-pdf:failed");
      toast(notices().saveAsPdfFailed(errorMessage(error)), "error");
    });
  }, []);

  return { onEditImageExternal, onPrint, onSaveAsPdf };
}
