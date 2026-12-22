import type { Document } from "@eigenpal/docx-editor-core/types/document";
import type { BlockContent, Endnote, Footnote } from "@eigenpal/docx-editor-core/types/content";
import { getParagraphText } from "@eigenpal/docx-editor-core/agent";

/** Most notes listed per kind; a file with more still opens, with the list cut short. */
export const MAX_LISTED_NOTES = 300;
/** Longest note text shown; anything past this is cut with an ellipsis. */
export const MAX_NOTE_CHARS = 4000;
/** Deepest table or content-control nesting read from a note. */
const MAX_NOTE_DEPTH = 8;

export interface DocxNoteItem {
  /** Note id from the file, used as the React key. */
  id: number;
  text: string;
}

export interface DocxNoteList {
  items: DocxNoteItem[];
  /** Real notes in the file, so the panel can say when the list was cut short. */
  total: number;
}

export interface DocxNotes {
  footnotes: DocxNoteList;
  endnotes: DocxNoteList;
}

// Separator notes (noteType other than "normal") are Word's rule lines, not notes a reader sees.
function isReadableNote(note: Footnote | Endnote): boolean {
  return note.noteType === undefined || note.noteType === "normal";
}

function collectText(blocks: readonly BlockContent[], out: string[], depth: number): void {
  if (depth > MAX_NOTE_DEPTH) return;
  for (const block of blocks) {
    if (block.type === "paragraph") {
      out.push(getParagraphText(block));
    } else if (block.type === "table") {
      for (const row of block.rows) {
        for (const cell of row.cells) collectText(cell.content, out, depth + 1);
      }
    } else if (block.type === "blockSdt") {
      collectText(block.content, out, depth + 1);
    }
  }
}

function noteText(content: readonly BlockContent[]): string {
  const parts: string[] = [];
  collectText(content, parts, 0);
  const text = parts.join("\n").trim();
  return text.length > MAX_NOTE_CHARS ? `${text.slice(0, MAX_NOTE_CHARS)}…` : text;
}

function listNotes(notes: readonly (Footnote | Endnote)[] | undefined): DocxNoteList {
  const readable = (notes ?? []).filter(isReadableNote);
  return {
    items: readable
      .slice(0, MAX_LISTED_NOTES)
      .map((note) => ({ id: note.id, text: noteText(note.content) })),
    total: readable.length,
  };
}

/** Read-only text of the document's footnotes and endnotes. Nothing here is written back. */
export function listDocxNotes(doc: Document | null): DocxNotes {
  const pkg = doc?.package;
  return {
    footnotes: listNotes(pkg?.footnotes),
    endnotes: listNotes(pkg?.endnotes),
  };
}
