import type { RefObject } from "react";
import type { EditorView } from "prosemirror-view";
import type { Comment } from "@eigenpal/docx-editor-core/types/content";
import type { DocxEditorRef } from "./eigenpalReact.js";
import { DocxChangesPanel } from "./DocxChangesPanel.js";
import { DocxCommentsPanel } from "./DocxCommentsPanel.js";
import { DocxNotesPanel } from "./DocxNotesPanel.js";
import { railHeadClass, railButtonClass, railTitleClass, railClass } from "./docxReviewClasses.js";

export type DocxRailTab = "changes" | "comments" | "notes";

const TABS: readonly { id: DocxRailTab; label: string; heading: string }[] = [
  { id: "changes", label: "Changes", heading: "Tracked changes" },
  { id: "comments", label: "Comments", heading: "Comments" },
  { id: "notes", label: "Notes", heading: "Footnotes and endnotes" },
];

interface Props {
  tab: DocxRailTab;
  onSelectTab: (tab: DocxRailTab) => void;
  onClose: () => void;
  view: EditorView | null;
  editorRef: RefObject<DocxEditorRef | null>;
  /** False in Read mode. */
  editable: boolean;
  suggesting: boolean;
  /** Bumped on every document change so the panels read the document again. */
  version: number;
  comments: Comment[];
  onCommentsChange: (next: Comment[]) => void;
  /** Called after an action in the rail changes the document. */
  onEdited: () => void;
  /** The typed reviewer name, and its setter (stores the name on this machine). */
  reviewName: string;
  onReviewNameChange: (raw: string) => void;
}

/** Docked review panel beside the page: tracked changes, comments and notes. */
export function DocxReviewRail({
  tab,
  onSelectTab,
  onClose,
  view,
  editorRef,
  editable,
  suggesting,
  version,
  comments,
  onCommentsChange,
  onEdited,
  reviewName,
  onReviewNameChange,
}: Props) {
  const active = TABS.find((t) => t.id === tab) ?? TABS[0];
  return (
    <aside className={railClass} aria-label="Review">
      <div className={railHeadClass}>
        <div role="group" aria-label="Review panels" className="flex gap-1">
          {TABS.map((t) => (
            <button
              key={t.id}
              type="button"
              aria-pressed={t.id === tab}
              className={`${railButtonClass} ${t.id === tab ? "border-copper/70 text-copper-hi" : ""}`}
              onClick={() => onSelectTab(t.id)}
            >
              {t.label}
            </button>
          ))}
        </div>
        <button type="button" className={railButtonClass} aria-label="Close review panel" onClick={onClose}>
          Close
        </button>
      </div>
      <h2 className={`${railTitleClass} px-3 pt-2`}>{active.heading}</h2>
      {tab === "changes" && (
        <DocxChangesPanel
          view={view}
          editable={editable}
          suggesting={suggesting}
          version={version}
          onEdited={onEdited}
        />
      )}
      {tab === "comments" && (
        <DocxCommentsPanel
          view={view}
          editorRef={editorRef}
          editable={editable}
          comments={comments}
          onCommentsChange={onCommentsChange}
          onEdited={onEdited}
          reviewName={reviewName}
          onReviewNameChange={onReviewNameChange}
        />
      )}
      {tab === "notes" && <DocxNotesPanel editorRef={editorRef} version={version} />}
    </aside>
  );
}
