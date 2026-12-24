/** Draft state of the clip inspector: what is typed but not yet committed, and the commit itself. */
import { useState } from "react";
import { ticksToSeconds, type OverlayClip, type VideoClip } from "../lib/project.js";
import type { EditAction, UnderMode } from "./actions.js";
import type { EditSession } from "./adapter.js";
import { applyEdit } from "./commit.js";
import { duckDraftDb, gainKeyStep, parseDuckDb, parseNumberField } from "./inspector.js";
import { useInspectorGestureDraft } from "./vendor/hyperframes/useInspectorGestureTransaction.js";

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

/** The duck amount, its setter, and the setter for typed text. */
export function useDuckDraft(under: UnderMode) {
  const [db, setDb] = useState(() => duckDraftDb(under));
  return [db, setDb, (text: string) => setDb(parseDuckDb(text))] as const;
}

/** A number control: previewed while edited, committed once on blur or Enter, dropped on Escape. */
export function useNumberField(sourceValue: number, onCommit: (value: number) => void) {
  const { draft, setDraft, transaction } = useInspectorGestureDraft<number>({
    sourceValue,
    onPreview: () => undefined,
    onCommit: (value) => onCommit(value),
  });
  const preview = (value: number) => {
    setDraft(value);
    transaction.preview(value);
  };
  return {
    draft,
    begin: () => transaction.begin(),
    preview,
    type: (text: string) => {
      const value = parseNumberField(text);
      if (value !== null) preview(value);
    },
    settle: () => transaction.settle(),
    key: (key: string) => {
      if (key === "Enter") transaction.settle();
      if (key === "Escape") transaction.cancel();
    },
  };
}

/** A gain slider: previewed while dragged, committed on release; each left or right arrow press commits one step. */
export function useGainSlider(gainDb: number, onCommit: (value: number) => void) {
  const { draft, begin, preview, settle } = useNumberField(gainDb, onCommit);
  return {
    draft,
    begin,
    preview,
    settle,
    key: (key: string) => {
      const next = gainKeyStep(draft, key);
      if (next === null) return;
      begin();
      preview(next);
      settle();
    },
  };
}

export function useTitleDraft(clip: OverlayClip) {
  return useState(clip.template);
}
