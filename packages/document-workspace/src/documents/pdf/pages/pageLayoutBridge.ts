/**
 * IPC for the page organiser. Two native commands prepare a candidate document and stage it under
 * a save token; the commit is the existing `commit_pdf_save` (see `commitPdfSave` in
 * `../pdfBridge.ts`), so every write goes through the same stale-file check and atomic replacement
 * as a text or annotation save.
 *
 * Native commands (implemented in the host app; see `crates/rightkit-pdf/src/host/pages.rs`):
 *  - `prepare_pdf_page_layout` { sourcePath, expectedSourceSha256, layout, mergePath }
 *  - `prepare_pdf_page_split`  { sourcePath, expectedSourceSha256, pages }
 * Both return the same shape as `prepare_pdf_save`: { token, candidateSha256, candidateBytes,
 * affectedPages, expectedText }. A refusal rejects with { code, message }.
 */
import { inTauri, nativeIpc } from "@rightkit/document-core/state/tauriBridge";
import type { PreparedPdfSave } from "../pdfEditModel.js";
import type { PageLayoutWire } from "./pageLayoutModel.js";

const invoke = nativeIpc.invoke;

export interface PreparePageLayoutRequest {
  sourcePath: string;
  expectedSourceSha256: string;
  layout: PageLayoutWire;
  /** Path of the PDF to merge in, or `null` when the layout has no merge block. */
  mergePath: string | null;
}

export interface PreparePageSplitRequest {
  sourcePath: string;
  expectedSourceSha256: string;
  /** 1-based pages to copy into the new document, in the order wanted. */
  pages: readonly number[];
}

/** Raw metadata as the native command returns it: candidate bytes arrive as a JSON number array. */
interface RawPreparedPageEdit {
  token: string;
  candidateSha256: string;
  candidateBytes: number[];
  affectedPages: number[];
  expectedText: { page: number; text: string }[];
}

/** A refusal from the native side, or a failure raised in the webview. */
export interface PageEditFailure {
  readonly code: string;
  readonly message: string;
}

function requireNative(command: string): void {
  if (!inTauri()) {
    throw { code: "unsupported_outside_tauri", message: `${command} requires the native app` };
  }
}

function toPrepared(meta: RawPreparedPageEdit): PreparedPdfSave {
  return {
    token: meta.token,
    candidateSha256: meta.candidateSha256,
    candidateBytes: Uint8Array.from(meta.candidateBytes),
    affectedPages: meta.affectedPages,
    expectedText: meta.expectedText.map((check) => ({
      page: check.page,
      islandId: "",
      expectedText: check.text,
    })),
  };
}

/** Prepares the organiser layout as one candidate. Nothing is written to disk. */
export async function preparePageLayout(
  request: PreparePageLayoutRequest,
): Promise<PreparedPdfSave> {
  requireNative("prepare_pdf_page_layout");
  const meta = await invoke<RawPreparedPageEdit>("prepare_pdf_page_layout", {
    request: {
      sourcePath: request.sourcePath,
      expectedSourceSha256: request.expectedSourceSha256,
      layout: request.layout,
      mergePath: request.mergePath,
    },
  });
  return toPrepared(meta);
}

/** Prepares a new document made of the selected pages. Nothing is written to disk. */
export async function preparePageSplit(request: PreparePageSplitRequest): Promise<PreparedPdfSave> {
  requireNative("prepare_pdf_page_split");
  const meta = await invoke<RawPreparedPageEdit>("prepare_pdf_page_split", {
    request: {
      sourcePath: request.sourcePath,
      expectedSourceSha256: request.expectedSourceSha256,
      pages: [...request.pages],
    },
  });
  return toPrepared(meta);
}

/** Turns anything thrown by the bridge into a code and a message the screen can show. */
export function failureOf(error: unknown): PageEditFailure {
  if (typeof error === "object" && error !== null) {
    const code = "code" in error && typeof error.code === "string" ? error.code : "unknown";
    const message =
      "message" in error && typeof error.message === "string" ? error.message : "";
    return { code, message };
  }
  return { code: "unknown", message: "" };
}
