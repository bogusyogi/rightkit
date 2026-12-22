// Small preview card for a tab, shown while Ctrl+Tab is held or after the pointer rests on a tab. It shows
// only what the app already holds: the title, the path or URL, the format, the unsaved state, and for
// plain-text formats a short excerpt of the last text the app has for that document. No screenshots are
// made. The card is decorative (aria-hidden): the tab itself already carries the same name as its label.
import type { DocFormat, LoadedDocument } from "@rightkit/document-core/documents/types";
import "./tabStripExtras.css";

/** Longest excerpt shown, in characters. The card never grows past a few lines. */
export const PREVIEW_EXCERPT_MAX = 240;

const FORMAT_LABEL: Record<DocFormat, string> = {
  md: "Markdown",
  mdx: "MDX",
  txt: "Plain text",
  pdf: "PDF",
  html: "HTML",
  docx: "Word document",
  image: "Image",
  web: "Web page",
  unknown: "Document",
};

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

export function TabPreview({
  doc,
  title,
  dirty,
  excerpt,
  left,
  top,
}: {
  doc: LoadedDocument;
  title: string;
  dirty: boolean;
  excerpt: string | null;
  left: number;
  top: number;
}) {
  const location = doc.format === "web" ? (doc.web?.url ?? doc.path) : doc.path;
  return (
    <div
      aria-hidden="true"
      className="vr-tab-preview"
      data-vr-tab-preview=""
      style={{ left, top }}
    >
      <div className="vr-tab-preview-title">{title}</div>
      <div className="vr-tab-preview-meta">
        {FORMAT_LABEL[doc.format] ?? FORMAT_LABEL.unknown}
        {dirty ? " · Unsaved edits" : ""}
      </div>
      <div className="vr-tab-preview-path">{location}</div>
      {excerpt && <div className="vr-tab-preview-excerpt">{excerpt}</div>}
    </div>
  );
}
