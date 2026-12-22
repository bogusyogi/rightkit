import { errorMessage } from "@rightkit/document-core/state/errors";

/** Why the PDF engine refused an edit, in words for the reader. */
export function pdfEditRefusal(error: unknown): string {
  const code = (error as { code?: unknown } | null)?.code;
  if (code === "text_overflow") return "The new text is too long for its place on the page.";
  if (code === "missing_glyph") {
    const missing = /for: (.+)$/.exec(errorMessage(error))?.[1];
    return missing
      ? `The font inside this PDF does not have ${missing}. Use letters that are already in this text style.`
      : "The font inside this PDF does not have every letter you typed.";
  }
  return errorMessage(error);
}
