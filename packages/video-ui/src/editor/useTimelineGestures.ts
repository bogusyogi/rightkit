/**
 * Timeline interaction state: zoom, snapping, selection, the scrub / move / trim / slip drags,
 * split, remove, shuttle and undo. The host draws the ruler, lanes and clips and passes the words
 * for revision labels and refusals.
 */
import { useCallback, useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import type { CaptionCue } from "../lib/media.js";
import type { EditAction } from "./actions.js";
import { errorText, type EditSession } from "./adapter.js";
import { supports, type CapabilityReport, type EditorCapability } from "./capabilities.js";
import {
  IDLE_SHUTTLE,
  TIMELINE_ZOOM,
  clampZoom,
  fitZoom,
  gestureSelection,
  liveSelection,
  menuSelection,
  nextShuttle,
  planDragMove,
  planMoveGesture,
  planRemove,
  planSlipGesture,
  planSplit,
  planSplitClip,
  planTrimGesture,
  removeClipAction,
  rulerShowsFrames,
  timelineLanes,
  zoomAnchorScroll,
  type Edge,
} from "./gesture.js";
import { useEditorKeys } from "./keys.js";
import type { EditorClip, EditorModel } from "./model.js";
import { generateTicks, getTimelineGridStep } from "./vendor/hyperframes/rulerGeometry.js";

export type TimelineDrag =
  | { kind: "scrub"; pointerId: number }
  | { kind: "move"; pointerId: number; clipIds: string[]; startX: number; deltaS: number; dropIndex: number | null }
  | { kind: "trim"; pointerId: number; clip: EditorClip; edge: Edge; startX: number; deltaS: number }
  | { kind: "slip"; pointerId: number; clip: EditorClip; startX: number; deltaS: number };

export type TimelineGestureWords = {
  /** Revision labels. */
  trim: (clip: string) => string;
  slip: (clip: string) => string;
  move: (clip: string) => string;
  moveMany: string;
  splitAtPlayhead: string;
  split: (clip: string) => string;
  removeMany: string;
  remove: (clip: string) => string;
  /** Refusals. */
  playheadOutsideClips: string;
  playheadOutsideClip: string;
  unavailable: (capability: EditorCapability) => string;
};

export function useTimelineGestures({
  model,
  session,
  caps,
  busy,
  mode,
  cues,
  playheadS,
  onPlayhead,
  onCommitted,
  onSeek,
  onSelect,
  gutterPx,
  fitInsetPx,
  words,
}: {
  model: EditorModel;
  session: EditSession;
  caps: CapabilityReport | null;
  busy: boolean;
  /** `review` = navigate only (click/scrub to seek). `edit` = full gestures. */
  mode: "review" | "edit";
  cues: CaptionCue[];
  playheadS: number;
  onPlayhead: (timeS: number) => void;
  onCommitted: () => void;
  onSeek: (revisionCursor: number, timeS: number) => void;
  onSelect: (ids: ReadonlySet<string>) => void;
  /** Width of the host's lane-label column, left of time zero. */
  gutterPx: number;
  /** Right-hand space `fit` leaves free. */
  fitInsetPx: number;
  words: TimelineGestureWords;
}) {
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const [pps, setPps] = useState<number>(TIMELINE_ZOOM.initial);
  const [snapping, setSnapping] = useState(true);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [drag, setDrag] = useState<TimelineDrag | null>(null);
  const [error, setError] = useState<string | null>(null);
  const shuttle = useRef(IDLE_SHUTTLE);
  const editing = mode === "edit";
  /** Whether the toolbar's split runs: in edit mode, when the engine can split. */
  const canSplitAtPlayhead = editing && supports("edit.split", caps);

  const duration = Math.max(model.durationS, 1);
  const showFrames = rulerShowsFrames(pps, model.fps);
  const { major, minor } = useMemo(
    () => generateTicks(duration, pps, showFrames ? model.fps : undefined),
    [duration, pps, model.fps, showFrames],
  );
  const majorInterval = major.length > 1 ? major[1]! - major[0]! : 1;
  const gridStep = useMemo(() => getTimelineGridStep(duration, pps, model.fps), [duration, pps, model.fps]);
  const lanes = useMemo(() => timelineLanes(model, cues), [model, cues]);

  // Drop selection that no longer exists after a refresh (agent edits, undo).
  useEffect(() => {
    setSelected((prev) => liveSelection(model, prev));
  }, [model]);

  useEffect(() => onSelect(selected), [selected, onSelect]);

  const seekTo = useCallback(
    (t: number) => {
      const clamped = Math.max(0, Math.min(duration, t));
      onPlayhead(clamped);
      onSeek(model.revisionCursor, clamped);
    },
    [duration, model.revisionCursor, onPlayhead, onSeek],
  );

  const timeAtClientX = useCallback(
    (clientX: number): number => {
      const el = viewportRef.current;
      if (!el) return 0;
      const rect = el.getBoundingClientRect();
      return (clientX - rect.left + el.scrollLeft - gutterPx) / pps;
    },
    [pps, gutterPx],
  );

  const commit = useCallback(
    async (actions: EditAction[], label: string) => {
      if (actions.length === 0) return;
      setError(null);
      try {
        await session.apply(actions, label);
        onCommitted();
      } catch (e) {
        setError(errorText(e));
        onCommitted(); // still refresh: engine is the source of truth
      }
    },
    [session, onCommitted],
  );

  // ---- pointer handling -------------------------------------------------

  const startScrub = (e: ReactPointerEvent) => {
    if (e.button !== 0) return;
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    setDrag({ kind: "scrub", pointerId: e.pointerId });
    seekTo(timeAtClientX(e.clientX));
  };

  const startClipGesture = (e: ReactPointerEvent, clip: EditorClip, edge?: Edge) => {
    if (e.button !== 0 || busy) return;
    e.stopPropagation();
    if (!editing) {
      // Review mode: the timeline navigates; a clip click seeks to it.
      seekTo(clip.start);
      return;
    }
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    const nextSelected = gestureSelection(selected, clip.id, e.shiftKey);
    setSelected(nextSelected);
    if (edge) {
      setDrag({ kind: "trim", pointerId: e.pointerId, clip, edge, startX: e.clientX, deltaS: 0 });
    } else if (e.altKey && clip.ref.kind !== "title") {
      if (!supports("edit.slip", caps)) {
        setError(words.unavailable("edit.slip"));
        return;
      }
      setDrag({ kind: "slip", pointerId: e.pointerId, clip, startX: e.clientX, deltaS: 0 });
    } else {
      setDrag({ kind: "move", pointerId: e.pointerId, clipIds: [...nextSelected], startX: e.clientX, deltaS: 0, dropIndex: null });
    }
  };

  const moveGesture = (e: ReactPointerEvent) => {
    if (!drag || e.pointerId !== drag.pointerId) return;
    const t = timeAtClientX(e.clientX);
    if (drag.kind === "scrub") {
      seekTo(t);
      return;
    }
    if (drag.kind === "trim" || drag.kind === "slip") {
      setDrag({ ...drag, deltaS: (e.clientX - drag.startX) / pps });
      return;
    }
    const raw = (e.clientX - drag.startX) / pps;
    setDrag({ ...drag, ...planDragMove(model, drag.clipIds, raw, { snapping, gridStep, dropTimeS: t }) });
  };

  const endGesture = (e: ReactPointerEvent) => {
    if (!drag || e.pointerId !== drag.pointerId) return;
    const done = drag;
    setDrag(null);
    if (done.kind === "scrub") {
      seekTo(timeAtClientX(e.clientX));
      return;
    }
    if (done.kind === "trim") {
      void commit(planTrimGesture(model, done.clip, done.edge, done.deltaS), words.trim(done.clip.label));
      return;
    }
    if (done.kind === "slip") {
      void commit(planSlipGesture(model, done.clip, done.deltaS, gridStep), words.slip(done.clip.label));
      return;
    }
    const move = planMoveGesture(model, done.clipIds, done.deltaS, done.dropIndex, gridStep);
    void commit(move.actions, move.kind === "reorder" && move.clip ? words.move(move.clip.label) : words.moveMany);
  };

  // ---- split and remove ---------------------------------------------------

  const splitAtPlayhead = () => {
    if (!supports("edit.split", caps)) {
      setError(words.unavailable("edit.split"));
      return;
    }
    const actions = planSplit(model, selected, playheadS);
    if (actions.length === 0) {
      setError(words.playheadOutsideClips);
      return;
    }
    void commit(actions, words.splitAtPlayhead);
  };

  const splitClipNow = (clip: EditorClip) => {
    setSelected(new Set([clip.id]));
    const actions = planSplitClip(model, clip, playheadS);
    if (actions.length === 0) {
      setError(words.playheadOutsideClip);
      return;
    }
    void commit(actions, words.split(clip.label));
  };

  const removeSelected = async () => {
    const actions = planRemove(model, selected);
    setSelected(new Set());
    await commit(actions, words.removeMany);
  };

  /** Selects a right-clicked clip; false when no menu may open. */
  const selectForMenu = (clip: EditorClip) => {
    const next = menuSelection(editing, clip.id);
    if (next) setSelected(next);
    return next !== null;
  };

  const removeClipNow = (clip: EditorClip) => {
    setSelected(new Set([clip.id]));
    void commit([removeClipAction(clip)], words.remove(clip.label));
  };

  // ---- zoom and history ---------------------------------------------------

  const zoom = (next: number, anchorClientX?: number) => {
    const el = viewportRef.current;
    const clamped = clampZoom(next);
    if (el && anchorClientX != null) {
      const rect = el.getBoundingClientRect();
      el.scrollLeft = zoomAnchorScroll(timeAtClientX(anchorClientX), clamped, gutterPx, anchorClientX - rect.left);
    }
    setPps(clamped);
  };

  const fit = () => {
    const el = viewportRef.current;
    if (!el) return;
    setPps(fitZoom(el.clientWidth - gutterPx - fitInsetPx, duration));
  };

  const reportError = (e: unknown) => setError(errorText(e));
  const undo = () => session.undo().then(onCommitted).catch(reportError);
  const redo = () => session.redo().then(onCommitted).catch(reportError);

  // ---- keyboard ------------------------------------------------------------

  // The chords live in ./keys (registered on the shell's shortcut registry); these are the actions,
  // active while focus is inside the timeline.
  const step = (dir: number) => {
    shuttle.current = IDLE_SHUTTLE;
    seekTo(playheadS + dir / model.fps);
  };
  const shuttleBy = (d: number) => {
    shuttle.current = nextShuttle(shuttle.current, d);
    seekTo(playheadS + (d * shuttle.current.mag) / model.fps);
  };
  useEditorKeys(rootRef, {
    undo: () => void undo(),
    redo: () => void redo(),
    redoY: () => void session.redo().then(onCommitted).catch(() => undefined),
    stepBack: () => step(-1),
    stepForward: () => step(1),
    shuttleBack: () => shuttleBy(-1),
    pause: () => {
      shuttle.current = IDLE_SHUTTLE;
    },
    shuttleForward: () => shuttleBy(1),
    ...(editing
      ? {
          remove: () => (selected.size > 0 ? void removeSelected() : false),
          split: () => splitAtPlayhead(),
        }
      : {}),
  });

  return {
    rootRef,
    viewportRef,
    editing,
    pps,
    duration,
    showFrames,
    major,
    minor,
    majorInterval,
    lanes,
    snapping,
    toggleSnapping: () => setSnapping((s) => !s),
    selected,
    setSelected,
    selectForMenu,
    drag,
    error,
    seekTo,
    startScrub,
    startClipGesture,
    moveGesture,
    endGesture,
    splitAtPlayhead,
    canSplitAtPlayhead,
    splitClipNow,
    removeClipNow,
    zoom,
    fit,
    undo,
    redo,
  };
}
