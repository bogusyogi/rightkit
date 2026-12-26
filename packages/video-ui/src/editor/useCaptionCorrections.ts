/** Which caption is being corrected, its draft, and saving or restoring it through the edit session. */
import { useState } from "react";
import { editCaption, removeCaption } from "./actions.js";
import type { EditSession } from "./adapter.js";
import { captionValues, withCaptionValue, type CaptionNumberField } from "./caption.js";
import { applyEdit } from "./commit.js";
import type { EditorCaption, EditorModel } from "./model.js";

export function useCaptionCorrections({
  model,
  session,
  onCommitted,
  onError,
  words,
}: {
  model: EditorModel;
  session: EditSession;
  onCommitted: () => void;
  onError: (message: string) => void;
  /** Revision labels. */
  words: { correct: string; restore: string };
}) {
  const [id, select] = useState("");
  /** The picked caption, or the first one. */
  const cue = model.captions.find((c) => c.id === id) ?? model.captions[0];
  return {
    cue,
    select,
    save: async (next: EditorCaption) => {
      if (cue) await applyEdit(session, editCaption(cue.id, next), words.correct, onCommitted, onError);
    },
    restore: async () => {
      if (cue) await applyEdit(session, removeCaption(cue.id), words.restore, onCommitted, onError);
    },
  };
}

/** The typed, unsaved copy of a caption. Remount (by id and revision) to reseed it. */
export function useCaptionDraft(cue: EditorCaption, fps: number) {
  const [draft, setDraft] = useState(cue);
  return {
    draft,
    values: captionValues(draft, fps),
    setText: (text: string) => setDraft((c) => ({ ...c, text })),
    setValue: (field: CaptionNumberField, v: number) => setDraft((c) => withCaptionValue(c, fps, field, v)),
  };
}
