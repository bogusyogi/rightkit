// What a tab's preview card can say about a document, from what the app already holds.
import type { DocFormat, LoadedDocument } from "@rightkit/document-core/documents/types";

/** Longest excerpt shown, in characters. The card never grows past a few lines. */
export const PREVIEW_EXCERPT_MAX = 240;

/** Formats whose last text is worth an excerpt. Binary and web documents show no text. */
const TEXT_FORMATS: ReadonlySet<DocFormat> = new Set<DocFormat>(["md", "mdx", "txt"]);

/** The excerpt the card shows for a document, or null when there is no text to show. */
export function previewExcerpt(doc: LoadedDocument, snapshot: string | undefined): string | null {
  if (!TEXT_FORMATS.has(doc.format) || typeof snapshot !== "string") return null;
  const collapsed = snapshot.replace(/\s+/g, " ").trim();
  if (!collapsed) return null;
  return collapsed.length > PREVIEW_EXCERPT_MAX
    ? `${collapsed.slice(0, PREVIEW_EXCERPT_MAX)}…`
    : collapsed;
}

/** Where a tab's document lives: the URL for a web page that has one, else the path. */
export function tabLocation(doc: LoadedDocument): string {
  return doc.format === "web" ? (doc.web?.url ?? doc.path) : doc.path;
}
