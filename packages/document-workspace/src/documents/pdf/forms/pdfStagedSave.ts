// Shared by the form, redaction and searchable-layer features. Each feature builds its new bytes in
// the native host and stages them under a single-use token; the existing `commitPdfSave` writes the
// staged candidate. The token and hash shape match `PreparedPdfSaveMeta` in `pdf_save.rs`.

export interface PdfStagedSave {
  token: string;
  candidateSha256: string;
  affectedPages: readonly number[];
}

/** Plain-words message for a failed native call. Native errors arrive as `{ code, message }`, a
 *  bare string, or an `Error`; anything else gets a generic line rather than an empty message. */
export function describePdfError(error: unknown): string {
  if (typeof error === "string" && error.trim() !== "") return error;
  if (error instanceof Error && error.message.trim() !== "") return error.message;
  if (typeof error === "object" && error !== null && "message" in error) {
    const message = (error as { message: unknown }).message;
    if (typeof message === "string" && message.trim() !== "") return message;
  }
  return "The change could not be saved. The file was not changed.";
}
