import * as pdfjs from "pdfjs-dist";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { createPdfRangeTransport, pdfDocumentInit, pdfRangeDocumentInit } from "@rightkit/pdf-ui";
import { isTauri } from "@rightkit/platform-ui";
import { isWindows } from "@rightkit/document-core/platform";

export type PdfLoadMode = "buffer" | "custom-range";

export function defaultPdfLoadMode(): PdfLoadMode {
  // Mac WKWebView corpus: custom range matched/surpassed full-fetch latency while avoiding the
  // initial whole-file read on large PDFs. Windows/WebView2 keeps the full-buffer default until a
  // recorded Windows corpus confirms custom range there. Web previews can use data/blob/http URLs
  // that do not promise byte-range semantics, so non-Tauri runtimes stay on the portable
  // full-buffer path.
  return !isTauri() || isWindows() ? "buffer" : "custom-range";
}

export { formatPdfRangeHeader, parseContentRangeTotal } from "@rightkit/pdf-ui";

/** Above this size the whole-file buffer fallback is skipped in favour of range loading. */
export const MAX_BUFFERED_PDF_BYTES = 150 * 1024 * 1024;

export function shouldRangeLoadInsteadOfBuffer(contentLength: string | null): boolean {
  const n = Number(contentLength);
  return Number.isFinite(n) && n > MAX_BUFFERED_PDF_BYTES;
}

export interface PreparedPdfLoading {
  readonly task: ReturnType<typeof pdfjs.getDocument>;
  readonly promise: Promise<PDFDocumentProxy>;
  dispose(): void;
}

interface PreparePdfLoadingArgs {
  readonly url: string;
  readonly mode: PdfLoadMode;
  readonly signal: AbortSignal;
  readonly wasmUrl: string;
}

function commonOptions(wasmUrl: string) {
  return {
    wasmUrl,
    useWorkerFetch: false,
    // pdf.js's save path REQUIRES OffscreenCanvas to encode Stamp (image) annotations: with it
    // forced off, `saveDocument()` hands the stamp writer a null image and throws ("Cannot
    // destructure property 'imageRef'"), so every image-stamp save failed with "annotations could
    // not be serialized". Let pdf.js detect support in the real app.
    isOffscreenCanvasSupported: typeof OffscreenCanvas !== "undefined",
    isImageDecoderSupported: false,
  } as const;
}

export async function preparePdfLoading({
  url,
  mode,
  signal,
  wasmUrl,
}: PreparePdfLoadingArgs): Promise<PreparedPdfLoading> {
  let bufferResponse: Response | null = null;
  if (mode === "buffer") {
    const response = await fetch(url, { signal });
    if (!response.ok) {
      throw new Error(`PDF fetch failed: ${response.status} ${response.statusText}`.trim());
    }
    if (shouldRangeLoadInsteadOfBuffer(response.headers.get("content-length"))) {
      void response.body?.cancel().catch(() => {});
    } else {
      bufferResponse = response;
    }
  }
  if (bufferResponse) {
    const response = bufferResponse;
    const data = new Uint8Array(await response.arrayBuffer());
    signal.throwIfAborted();
    const task = pdfjs.getDocument(pdfDocumentInit(data, commonOptions(wasmUrl)));
    let disposed = false;
    const dispose = () => {
      if (disposed) return;
      disposed = true;
      void task.destroy();
    };
    signal.addEventListener("abort", dispose, { once: true });
    return { task, promise: task.promise, dispose };
  }

  const transport = await createPdfRangeTransport(url, { signal });
  signal.throwIfAborted();
  const task = pdfjs.getDocument(pdfRangeDocumentInit(transport, commonOptions(wasmUrl)));

  transport.setFailureHandler((error) => {
    console.error("[pdf] custom range transport failed", error);
    void task.destroy();
  });

  const promise = task.promise.catch((error) => {
    throw transport.failure ?? error;
  });

  let disposed = false;
  const dispose = () => {
    if (disposed) return;
    disposed = true;
    transport.abort();
    void task.destroy();
  };
  signal.addEventListener("abort", dispose, { once: true });

  return {
    task,
    promise,
    dispose,
  };
}
