import { useMemo, type RefObject } from "react";
import type { DocxEditorRef } from "./eigenpalReact.js";
import { listDocxNotes, type DocxNoteList } from "./docxNotes.js";
import { railBodyClass, railEmptyClass, railMetaClass, railNoteClass } from "./docxReviewClasses.js";

interface Props {
  editorRef: RefObject<DocxEditorRef | null>;
  /** Changes whenever the document changes, so the notes are read again. */
  version: number;
}

/** Footnotes and endnotes, shown as text for reading. Nothing here can be edited or saved. */
export function DocxNotesPanel({ editorRef, version }: Props) {
  // `version` is a change counter: notes are read again after each edit, not only on mount.
  const notes = useMemo(() => listDocxNotes(editorRef.current?.getDocument() ?? null), [editorRef, version]);
  return (
    <div className={railBodyClass}>
      <p className={railNoteClass}>Notes are shown for reading only.</p>
      <NoteSection title="Footnotes" kind="Footnote" list={notes.footnotes} />
      <NoteSection title="Endnotes" kind="Endnote" list={notes.endnotes} />
    </div>
  );
}

function NoteSection({ title, kind, list }: { title: string; kind: string; list: DocxNoteList }) {
  return (
    <section aria-label={title} className="space-y-2">
      <h3 className={railMetaClass}>{title}</h3>
      {list.total === 0 && <p className={railEmptyClass}>This document has no {title.toLowerCase()}.</p>}
      {list.total > list.items.length && (
        <p className={railNoteClass}>
          Showing the first {list.items.length} of {list.total}.
        </p>
      )}
      <ol className="space-y-2">
        {list.items.map((note, index) => (
          <li key={note.id} className="text-sm leading-5 text-paper">
            <span className={railMetaClass}>
              {kind} {index + 1}
            </span>
            <p className="whitespace-pre-wrap">{note.text || "(empty)"}</p>
          </li>
        ))}
      </ol>
    </section>
  );
}
