/** Draft state of the clip inspector: what is typed but not yet committed, and the commit itself. */
import { useState } from "react";
import { ticksToSeconds, type OverlayClip, type VideoClip } from "../lib/project.js";
import type { EditAction, UnderMode } from "./actions.js";
import type { EditSession } from "./adapter.js";
import { applyEdit } from "./commit.js";
import { duckDraftDb } from "./inspector.js";

/** Applies an inspector's actions as one edit; a failure is reported and the model still re-read. */
export function useInspectorCommit(
  session: EditSession,
  label: string,
  onCommitted: () => void,
  onError: (message: string) => void,
) {
  return (actions: EditAction[]) => applyEdit(session, actions.filter(Boolean), label, onCommitted, onError);
}

/** The source and source range "use this take" will swap in, seeded from the clip. */
export function useTakeDraft(clip: VideoClip) {
  const [source, setSource] = useState(clip.source);
  const [inS, setInS] = useState(ticksToSeconds(clip.source_in));
  const [outS, setOutS] = useState(ticksToSeconds(clip.source_out));
  return { source, setSource, inS, setInS, outS, setOutS };
}

export function useDuckDraft(under: UnderMode) {
  return useState(() => duckDraftDb(under));
}

export function useTitleDraft(clip: OverlayClip) {
  return useState(clip.template);
}
