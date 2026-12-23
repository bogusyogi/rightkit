// A field that edits a local draft and saves it when the host says so (blur, Enter). Imports only `react`.
import { useState } from "react";

export interface DraftCommit {
  /** The draft while editing, the published text otherwise. */
  value: string;
  setDraft: (next: string) => void;
  /** Drops the draft and hands it to `apply`; does nothing when nothing was typed. */
  commit: () => void;
}

export function useDraftCommit(published: string, apply: (draft: string) => void): DraftCommit {
  const [draft, setDraft] = useState<string | null>(null);
  return {
    value: draft ?? published,
    setDraft,
    commit: () => {
      setDraft(null);
      if (draft !== null) apply(draft);
    },
  };
}
