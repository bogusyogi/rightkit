// What an attachment preview shows, without presentation: the kind of preview, its content and the
// limits that apply. Draw the file-type mark from `typeInfo`.
import { useEffect, useMemo, useState } from "react";
import {
  attachmentTypeInfo,
  inferAttachmentMime,
  isInlinePreviewableSpreadsheet,
  isPdfAttachment,
  isRenderableImageAttachment,
  isSpreadsheetAttachment,
  isTextLikeAttachment,
} from "../lib/attachmentTypes.js";
import { mailLabels } from "../lib/host.js";

export interface AttachmentPreviewPayload {
  filename: string;
  mimeType: string;
  dataB64: string;
}

export interface SheetPreview {
  sheetName: string;
  rows: string[][];
  totalRows: number;
  totalCols: number;
}

export type SheetStatus = "ready" | "loading" | "failed";

export type AttachmentPreviewKind =
  | "image"
  | "pdf"
  /** A binary spreadsheet: download only. */
  | "spreadsheet-blocked"
  | "spreadsheet"
  | "text"
  | "unsupported";

const MAX_SHEET_ROWS = 120;
const MAX_SHEET_COLS = 32;
const MAX_TEXT_CHARS = 180_000;
/** xlsx has unpatched HIGH CVEs — skip parse for files over this threshold. */
const MAX_SPREADSHEET_BYTES = 5 * 1024 * 1024; // 5 MB
const OOXML_SHEET_MIME = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

export interface SheetCut {
  shownRows: number;
  totalRows: number;
  /** The column limit when columns were cut; null when they were not. */
  columnLimit: number | null;
}

/** What a sheet shows less of than it holds, or null when it shows all of it. */
export function sheetCutOf(sheet: SheetPreview | null): SheetCut | null {
  return sheet && (sheet.totalRows > MAX_SHEET_ROWS || sheet.totalCols > MAX_SHEET_COLS)
    ? {
        shownRows: Math.min(sheet.totalRows, MAX_SHEET_ROWS),
        totalRows: sheet.totalRows,
        columnLimit: sheet.totalCols > MAX_SHEET_COLS ? MAX_SHEET_COLS : null,
      }
    : null;
}

/**
 * The file to draw for an empty sheet's head icon, or null when the sheet has rows. Its name ends in `.xlsx`
 * and its type is OOXML for every sheet, as the preview has always drawn it.
 */
export function emptySheetFileOf(sheet: SheetPreview | null): { filename: string; mimeType: string } | null {
  if (!sheet || sheet.rows.length > 0) return null;
  return { filename: `${sheet.sheetName}.xlsx`, mimeType: OOXML_SHEET_MIME };
}

function bytesFromBase64(dataB64: string): Uint8Array {
  const binary = atob(dataB64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

function decodeText(bytes: Uint8Array): string {
  return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
}

async function buildSheetPreview(
  bytes: Uint8Array,
  filename: string,
  mimeType: string,
): Promise<SheetPreview> {
  // Security gate: xlsx 0.18.5 carries two unpatched HIGH-severity advisories
  // and pnpm audit --prod flags it. Until we swap parsers or isolate parsing
  // in a sandbox, the inline preview is restricted to plain-text tabular
  // formats (CSV/TSV) that we can parse with the Web Platform's TextDecoder
  // + a tiny split — never touching the vulnerable library. Binary
  // spreadsheet formats (.xlsx/.xls/.xlsm/.xlsb/.ods) are download-only;
  // `isInlinePreviewableSpreadsheet` keeps them out of this code path.
  if (bytes.length > MAX_SPREADSHEET_BYTES) {
    throw new Error(mailLabels().previewSheetTooLarge(MAX_SPREADSHEET_BYTES / (1024 * 1024)));
  }
  const ext = filename.split(".").pop()?.toLowerCase() ?? "";
  const isTsv =
    ext === "tsv" || mimeType === "text/tab-separated-values";
  // Bare-bones CSV/TSV parser: split on the row separator, then on the
  // delimiter. Quote handling is intentionally minimal — inline preview
  // is best-effort, and the user can download the file for full fidelity.
  const text = decodeText(bytes);
  const delimiter = isTsv ? "\t" : ",";
  const lines = text.split(/\r\n|\n|\r/);
  const rows: string[][] = [];
  let maxCols = 0;
  for (let i = 0; i < lines.length && i < MAX_SHEET_ROWS; i += 1) {
    const line = lines[i];
    if (!line) {
      rows.push([]);
      continue;
    }
    const cells = line.split(delimiter).slice(0, MAX_SHEET_COLS);
    maxCols = Math.max(maxCols, cells.length);
    rows.push(cells);
  }
  const totalRows = lines.filter((l) => l.length > 0).length;
  return {
    sheetName: ext === "tsv" ? mailLabels().previewSheetNameTsv : mailLabels().previewSheetNameCsv,
    rows,
    totalRows,
    totalCols: maxCols,
  };
}

export function useAttachmentPreview(preview: AttachmentPreviewPayload) {
  const bytes = useMemo(() => bytesFromBase64(preview.dataB64), [preview.dataB64]);
  const effectiveMime = useMemo(
    () => inferAttachmentMime(preview.filename, preview.mimeType, bytes),
    [bytes, preview.filename, preview.mimeType],
  );
  const renderableImage = useMemo(
    () => isRenderableImageAttachment(preview.filename, effectiveMime, bytes),
    [bytes, effectiveMime, preview.filename],
  );
  const pdfPreview = useMemo(
    () => isPdfAttachment(preview.filename, effectiveMime, bytes),
    [bytes, effectiveMime, preview.filename],
  );
  // Inline spreadsheet preview is intentionally restricted to plain-text
  // tabular formats (CSV/TSV). Binary spreadsheet formats (.xlsx/.xls/.ods/…)
  // are still recognised as spreadsheet attachments for the icon/chip, but
  // they must be downloaded to open — parsing them through xlsx 0.18.5 hits
  // the audit-flagged CVE surface against untrusted Gmail attachment bytes.
  const spreadsheetPreview = useMemo(
    () => isInlinePreviewableSpreadsheet(preview.filename, effectiveMime),
    [effectiveMime, preview.filename],
  );
  const isBinarySpreadsheet = useMemo(
    () =>
      isSpreadsheetAttachment(preview.filename, effectiveMime) &&
      !isInlinePreviewableSpreadsheet(preview.filename, effectiveMime),
    [effectiveMime, preview.filename],
  );
  const contentKey = `${preview.filename}:${preview.dataB64.length}`;
  const [sheetResult, setSheetResult] = useState<{
    key: string;
    sheet: SheetPreview | null;
    error: string | null;
  } | null>(null);

  useEffect(() => {
    let cancelled = false;
    if (!spreadsheetPreview) return;
    buildSheetPreview(bytes, preview.filename, effectiveMime)
      .then((next) => {
        if (cancelled) return;
        setSheetResult({ key: contentKey, sheet: next, error: null });
      })
      .catch((e) => {
        if (cancelled) return;
        setSheetResult({
          key: contentKey,
          sheet: null,
          error: e instanceof Error ? e.message : String(e),
        });
      });
    return () => {
      cancelled = true;
    };
  }, [bytes, effectiveMime, contentKey, spreadsheetPreview, preview.filename]);

  const currentSheetResult = sheetResult?.key === contentKey ? sheetResult : null;
  const sheet = currentSheetResult?.sheet ?? null;

  const textPreview = useMemo(() => {
    if (!isTextLikeAttachment(preview.filename, effectiveMime)) return null;
    const text = decodeText(bytes);
    return text.length > MAX_TEXT_CHARS
      ? `${text.slice(0, MAX_TEXT_CHARS)}\n\n${mailLabels().previewTruncated}`
      : text;
  }, [bytes, effectiveMime, preview.filename]);

  const imageSrc = useMemo(
    () => `data:${effectiveMime};base64,${preview.dataB64}`,
    [effectiveMime, preview.dataB64],
  );

  const kind: AttachmentPreviewKind = renderableImage
    ? "image"
    : pdfPreview
      ? "pdf"
      : isBinarySpreadsheet
        ? "spreadsheet-blocked"
        : spreadsheetPreview
          ? "spreadsheet"
          : textPreview != null
            ? "text"
            : "unsupported";

  const sheetStatus: SheetStatus = sheet ? "ready" : spreadsheetPreview && !currentSheetResult ? "loading" : "failed";
  const sheetCut = sheetCutOf(sheet);

  return {
    kind,
    filename: preview.filename,
    mimeType: effectiveMime,
    bytes,
    typeInfo: attachmentTypeInfo(preview.filename, effectiveMime, bytes),
    /** Changes with the file: use it to key a viewer. */
    contentKey,
    imageSrc,
    text: textPreview,
    sheet,
    /** The spreadsheet's state: `ready` when `sheet` is set, `loading` while it is read, else `failed` (see `sheetError`). */
    sheetStatus,
    sheetLoading: spreadsheetPreview && !currentSheetResult,
    sheetError: currentSheetResult?.error ?? null,
    /** The spreadsheet failed with a reason: offer the download in place of the preview. */
    offerDownload: !!currentSheetResult?.error,
    /** Set when the sheet shows less than the file holds; `columnLimit` when columns were cut. */
    sheetCut,
    /** The sheet's note for `sheetCut`, in the host's words; null when the sheet is shown whole. */
    sheetCutText: sheetCut
      ? mailLabels().previewSheetRows(sheetCut.shownRows, sheetCut.totalRows, sheetCut.columnLimit)
      : null,
    /** The head icon's file when the sheet has no rows; null otherwise. */
    emptySheetFile: emptySheetFileOf(sheet),
  };
}
