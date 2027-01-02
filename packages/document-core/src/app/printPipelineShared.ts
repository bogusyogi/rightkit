import {
  printCurrentWebview,
  saveCurrentWebviewAsPdf,
  saveFileDialog,
} from "../state/tauriBridge.js";
import { isWindows } from "../platform.js";
import { openPrintPreviewWindow } from "./nativePrintPreview.js";

const PRINT_HOST_ATTR = "data-vr-print-host";
const PRINT_ACTIVE_ATTR = "data-vr-print-active";
const PRINT_IMAGE_LOAD_TIMEOUT_MS = 30_000;
let activePrintCleanup: (() => void) | null = null;

async function waitForPrintImage(img: HTMLImageElement, src: string): Promise<void> {
  let resolveLoad!: () => void;
  let rejectLoad!: (error: Error) => void;
  const loaded = new Promise<void>((resolve, reject) => {
    resolveLoad = resolve;
    rejectLoad = reject;
  });
  void loaded.catch(() => undefined);
  // Install handlers before assigning src so an already-failed image cannot leave fallback waiting
  // forever after decode() rejects.
  img.onload = resolveLoad;
  img.onerror = () => rejectLoad(new Error("Print image failed to load"));
  img.src = src;

  let timer: number | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = window.setTimeout(
      () => reject(new Error("Print image load timed out")),
      PRINT_IMAGE_LOAD_TIMEOUT_MS,
    );
  });
  try {
    if (typeof img.decode === "function") {
      try {
        await Promise.race([img.decode(), timeout]);
        return;
      } catch {
        // Decode is unavailable or failed; bounded load/error fallback below preserves existing
        // browser behavior while ensuring broken images cannot hold print forever.
      }
    }
    await Promise.race([loaded, timeout]);
  } finally {
    window.clearTimeout(timer);
    img.onload = null;
    img.onerror = null;
  }
}

const SHARED_IMAGE_ATTR = "data-vr-print-shared";
/** Long enough for the print window to load every page; the pictures it has loaded stay with it. */
const SHARED_IMAGE_LIFETIME_MS = 10 * 60_000;
let sharedImages: string[] = [];

function releaseSharedImages(): void {
  for (const url of sharedImages) URL.revokeObjectURL(url);
  sharedImages = [];
}

/** The host's markup for the print window, with a short `blob:` address in place of each picture's
 *  bytes. The markup travels through the app's window thread, which on Windows reads it 1 KB at a
 *  time: 60 PDF pages as text were 53 MB, and the app stood still until they had passed. The print
 *  window has the same origin, so it loads the pictures from the address. The host keeps its own. */
export function markupWithSharedImages(host: HTMLElement): {
  html: string;
  shadowHtml: string | null;
} {
  releaseSharedImages();
  const shadow = host.shadowRoot;
  const images = [host, ...(shadow ? [shadow] : [])].flatMap((root) =>
    Array.from(root.querySelectorAll("img")),
  );
  const restore: (() => void)[] = [];
  try {
    for (const image of images) {
      const src = image.getAttribute("src") ?? "";
      const head = /^data:(image\/(?:png|jpeg));base64,/.exec(src);
      if (!head?.[1]) continue;
      const bytes = Uint8Array.from(atob(src.slice(head[0].length)), (char) => char.charCodeAt(0));
      const url = URL.createObjectURL(new Blob([bytes], { type: head[1] }));
      sharedImages.push(url);
      image.setAttribute("src", url);
      image.setAttribute(SHARED_IMAGE_ATTR, "");
      restore.push(() => {
        image.setAttribute("src", src);
        image.removeAttribute(SHARED_IMAGE_ATTR);
      });
    }
    return { html: host.innerHTML, shadowHtml: shadow?.innerHTML ?? null };
  } finally {
    for (const undo of restore) undo();
    const mine = sharedImages;
    window.setTimeout(() => {
      if (sharedImages === mine) releaseSharedImages();
    }, SHARED_IMAGE_LIFETIME_MS);
  }
}

/** In the print window: waits for the pictures of `markupWithSharedImages`. One that does not load
 *  fails the print, so that a blank page is never printed for it. */
export async function waitForSharedPrintImages(host: HTMLElement): Promise<void> {
  const roots: ParentNode[] = host.shadowRoot ? [host, host.shadowRoot] : [host];
  await Promise.all(
    roots
      .flatMap((root) => Array.from(root.querySelectorAll<HTMLImageElement>(`img[${SHARED_IMAGE_ATTR}]`)))
      .map((image) => waitForPrintImage(image, image.getAttribute("src") ?? "")),
  );
}

/** Mount arbitrary content in a body-level, print-only host, then invoke the app's native print
 *  command. The host and the rest of the app are toggled via [data-vr-print-active] in
 *  src/styles/index.css so this never touches the normal (non-print) native path used by
 *  md/txt/source/image, which prints the live app tree directly and must be left alone. */
export async function printHost(
  fill: (host: HTMLDivElement) => unknown,
  isCurrent?: () => boolean,
): Promise<boolean> {
  // Windows WebView2 does not reliably emit `afterprint` when its native dialog closes. Replace
  // any surviving host before mounting the next format so a later print can never capture stale
  // HTML/PDF/Markdown content.
  activePrintCleanup?.();

  const host = document.createElement("div");
  host.setAttribute(PRINT_HOST_ATTR, "");
  document.body.appendChild(host);
  document.body.setAttribute(PRINT_ACTIVE_ATTR, "");
  let cleaned = false;
  let fallback: number | undefined;
  let onAfterPrint: (() => void) | undefined;
  const cleanup = () => {
    if (cleaned) return;
    cleaned = true;
    if (onAfterPrint) window.removeEventListener("afterprint", onAfterPrint);
    if (fallback !== undefined) window.clearTimeout(fallback);
    host.remove();
    if (activePrintCleanup === cleanup) {
      activePrintCleanup = null;
      document.body.removeAttribute(PRINT_ACTIVE_ATTR);
    }
  };
  activePrintCleanup = cleanup;
  try {
    const filled = await fill(host);
    if (filled === false) {
      cleanup();
      return false;
    }
    // Chromium adds page title/date headers whenever @page leaves room for them. A final zero-margin
    // rule suppresses that browser chrome for every format; document hosts provide their own cloned
    // page padding where needed.
    const pageGuard = document.createElement("style");
    pageGuard.setAttribute("data-vr-print-page-guard", "");
    pageGuard.textContent = "@page { margin: 0 !important; }";
    host.appendChild(pageGuard);
    // Let the mounted content actually paint before the native print pipeline captures the page —
    // otherwise a just-set image src (even a decoded one) or freshly-attached-to-DOM markup can be
    // snapshotted mid-layout and print blank.
    await new Promise<void>((resolve) =>
      requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
    );
    if (pdfRequest) {
      if (cleaned || (isCurrent && !isCurrent())) {
        takePdfRequest()?.fail(new Error("The document changed. Nothing was saved."));
      } else {
        await finishPdfRequest();
      }
      cleanup();
      return true;
    }
    // The owned preview window exists only on Windows. Avoid serializing the complete image host
    // on WKWebView/Linux, where the command is a guaranteed no-op; native print captures the live
    // host directly there. Windows still receives the full host so preview never drops pages.
    if (cleaned || (isCurrent && !isCurrent())) {
      cleanup();
      return false;
    }
    const previewOpened = isWindows()
      ? await openPrintPreviewWindow({
          ...markupWithSharedImages(host),
          waitForMarkdownImages: isCurrent !== undefined,
        })
      : false;
    if (previewOpened) {
      cleanup();
      return true;
    }
    if (cleaned || (isCurrent && !isCurrent())) {
      cleanup();
      return false;
    }
    const printed = await printCurrentWebview();
    // Native print UI returns before the platform has captured this print-only host. Tearing it down
    // here races WKWebView's sheet and WebView2's system dialog, producing blank or wrong content.
    // Defer cleanup to `afterprint`, with a generous fallback for Windows runtimes that omit it.
    onAfterPrint = cleanup;
    fallback = window.setTimeout(cleanup, 90_000);
    window.addEventListener("afterprint", onAfterPrint, { once: true });
    return printed;
  } catch (e) {
    cleanup();
    throw e;
  }
}

/** Append a flat `<img>` print page and wait for it to decode, falling back to onload/onerror for
 *  runtimes without a working HTMLImageElement.decode. Flat images are used instead of canvases
 *  because WKWebView's print pass re-renders into a print context that canvas backing stores do
 *  not reliably survive. */
export async function mountPrintImage(
  host: HTMLDivElement,
  src: string,
  cssText: string,
): Promise<void> {
  const img = document.createElement("img");
  img.style.cssText = cssText;
  host.appendChild(img);
  await waitForPrintImage(img, src);
}

export async function waitForApprovedMarkdownPrintImages(host: HTMLDivElement): Promise<void> {
  await Promise.all(
    Array.from(host.querySelectorAll<HTMLImageElement>("img[data-vr-print-approved-markdown-image]"), (image) => {
      const src = image.getAttribute("src") ?? "";
      if (!/^data:image\/(?:png|jpeg);base64,/.test(src) || (image.complete && image.naturalWidth)) return;
      return waitForPrintImage(image, src);
    }),
  );
}

/** How long a format may take to build its print content before a PDF request is given up. */
const PDF_REQUEST_TIMEOUT_MS = 120_000;

interface PdfRequest {
  path: string;
  finish: () => void;
  fail: (error: unknown) => void;
}

let pdfRequest: PdfRequest | null = null;

function takePdfRequest(): PdfRequest | null {
  const request = pdfRequest;
  pdfRequest = null;
  return request;
}

/** Writes the webview as it is laid out for print now to the waiting PDF request. For a format that
 *  prints the live page instead of a print host. `false` when no request is waiting. */
export async function finishPdfRequest(): Promise<boolean> {
  const request = takePdfRequest();
  if (!request) return false;
  try {
    await saveCurrentWebviewAsPdf(request.path);
    request.finish();
  } catch (error) {
    request.fail(error);
  }
  return true;
}

/** Runs a format's own print path, but writes a PDF to `path` where it would open the print dialog.
 *  Resolves when the file is complete; rejects when the format or the native writer refuses, in
 *  which case an existing file at `path` is unchanged. One request at a time. */
export async function printToPdfFile(
  print: () => unknown,
  path: string,
  timeoutMs: number = PDF_REQUEST_TIMEOUT_MS,
): Promise<void> {
  if (pdfRequest) throw new Error("Another PDF is still being saved.");
  let finish!: () => void;
  let fail!: (error: unknown) => void;
  const done = new Promise<void>((resolve, reject) => {
    finish = resolve;
    fail = reject;
  });
  const request: PdfRequest = { path, finish, fail };
  pdfRequest = request;
  const timer = window.setTimeout(
    () => fail(new Error("The page was not ready in time. Nothing was saved.")),
    timeoutMs,
  );
  try {
    // A print path that answers `false` or throws never reached the native step.
    void Promise.resolve()
      .then(print)
      .then(
        (printed) => {
          if (printed === false) request.fail(new Error("This document can't be laid out for printing."));
        },
        (error: unknown) => request.fail(error),
      );
    await done;
  } finally {
    window.clearTimeout(timer);
    if (pdfRequest === request) pdfRequest = null;
  }
}

/** Asks where to save, then writes the content `mount` builds as a PDF. `false` when cancelled. */
export async function savePrintHostAsPdf(
  mount: (host: HTMLDivElement) => void | Promise<void>,
  suggestedName: string,
): Promise<boolean> {
  const path = await saveFileDialog(suggestedName, "pdf");
  if (!path) return false;
  await printToPdfFile(() => printHost(mount), path);
  return true;
}
