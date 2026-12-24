// A field that edits a local draft and saves it when the host says so (blur, Enter). Imports only `react`.
import { useState } from "react";

export interface DraftCommit<T = string> {
  /** The draft while editing, the published value otherwise. */
  value: T;
  setDraft: (next: T) => void;
  /** Ends the edit with a value the control hands over, and applies it. */
  commitValue: (next: T) => void;
  /** Drops the draft and hands it to `apply`; does nothing when nothing was typed. */
  commit: () => void;
}

export function useDraftCommit<T = string>(published: T, apply: (draft: T) => void): DraftCommit<T> {
  const [draft, setDraft] = useState<T | null>(null);
  return {
    value: draft ?? published,
    setDraft,
    commitValue: (next) => {
      setDraft(null);
      apply(next);
    },
    commit: () => {
      setDraft(null);
      if (draft !== null) apply(draft);
    },
  };
}
