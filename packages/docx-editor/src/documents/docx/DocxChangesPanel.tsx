import { useMemo, useState } from "react";
import type { EditorView } from "prosemirror-view";
import type { TrackedChangeEntry } from "@eigenpal/docx-editor-core/utils/comments";
import { formatDate, truncateText } from "@eigenpal/docx-editor-core/utils/comments";
import {
  acceptAllTrackedChanges,
  acceptTrackedChange,
  listTrackedChanges,
  rejectAllTrackedChanges,
  rejectTrackedChange,
  TRACKED_CHANGE_LABELS,
} from "./docxTrackChanges.js";
import {
  railBodyClass,
  railButtonClass,
  railCardClass,
  railEmptyClass,
  railErrorClass,
  railMetaClass,
  railNoteClass,
  railPrimaryButtonClass,
  railQuoteClass,
} from "./docxReviewClasses.js";

interface Props {
  view: EditorView | null;
  /** False in Read mode: the list shows, accept and reject are not offered. */
  editable: boolean;
  suggesting: boolean;
  /** Changes whenever the document changes, so the list is scanned again. */
  version: number;
  /** Called after an accept or reject changes the document. */
  onEdited: () => void;
}

/** Tracked changes: list them, and accept or reject one or all of them while editing. */
export function DocxChangesPanel({ view, editable, suggesting, version, onEdited }: Props) {
  const [error, setError] = useState<string | null>(null);
  // `version` is a change counter: the scan must run again after each edit, not only on mount.
  const list = useMemo(() => (view ? listTrackedChanges(view) : null), [view, version]);

  const act = (run: (v: EditorView) => boolean, failure: string) => {
    if (!view) return;
    if (run(view)) {
      setError(null);
      onEdited();
    } else {
      setError(failure);
    }
  };

  if (!view || !list) {
    return <div className={railBodyClass}><p className={railEmptyClass}>The document is still loading.</p></div>;
  }

  return (
    <div className={railBodyClass}>
      {suggesting && editable && (
        <p className={railNoteClass}>Suggesting is on. New edits appear as tracked changes.</p>
      )}
      {!editable && (
        <p className={railNoteClass}>Reading. Switch to Editing to accept or reject changes.</p>
      )}
      {editable && list.total > 0 && (
        <div className="flex flex-wrap gap-2">
          <button
            type="button"
            className={railPrimaryButtonClass}
            onClick={() => act(acceptAllTrackedChanges, "There were no changes to accept.")}
          >
            Accept all changes
          </button>
          <button
            type="button"
            className={railButtonClass}
            onClick={() => act(rejectAllTrackedChanges, "There were no changes to reject.")}
          >
            Reject all changes
          </button>
        </div>
      )}
      {error && <p role="alert" className={railErrorClass}>{error}</p>}
      {list.total === 0 && <p className={railEmptyClass}>This document has no tracked changes.</p>}
      {list.total > list.entries.length && (
        <p className={railNoteClass}>
          Showing the first {list.entries.length} of {list.total} changes.
        </p>
      )}
      <ol className="space-y-3" aria-label="Tracked changes">
        {list.entries.map((entry) => (
          <ChangeCard
            key={`${entry.type}-${entry.revisionId}-${entry.from}`}
            entry={entry}
            editable={editable}
            onAccept={() =>
              act((v) => acceptTrackedChange(v, entry), "That change is no longer in the document.")
            }
            onReject={() =>
              act((v) => rejectTrackedChange(v, entry), "That change is no longer in the document.")
            }
          />
        ))}
      </ol>
    </div>
  );
}

function ChangeCard({
  entry,
  editable,
  onAccept,
  onReject,
}: {
  entry: TrackedChangeEntry;
  editable: boolean;
  onAccept: () => void;
  onReject: () => void;
}) {
  const label = TRACKED_CHANGE_LABELS[entry.type];
  const when = entry.date ? formatDate(entry.date) : "";
  const body =
    entry.type === "replacement"
      ? `${truncateText(entry.deletedText ?? "", 160)} → ${truncateText(entry.text, 160)}`
      : truncateText(entry.text, 240);
  return (
    <li className={railCardClass}>
      <div className={railMetaClass}>
        {label}
        {entry.author ? ` · ${entry.author}` : ""}
        {when ? ` · ${when}` : ""}
      </div>
      {body && <p className={railQuoteClass}>{body}</p>}
      {editable && (
        <div className="flex gap-2">
          <button
            type="button"
            className={railPrimaryButtonClass}
            aria-label={`Accept change: ${label}`}
            onClick={onAccept}
          >
            Accept
          </button>
          <button
            type="button"
            className={railButtonClass}
            aria-label={`Reject change: ${label}`}
            onClick={onReject}
          >
            Reject
          </button>
        </div>
      )}
    </li>
  );
}
