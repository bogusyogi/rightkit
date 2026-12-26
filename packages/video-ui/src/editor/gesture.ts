/**
 * Pure gesture → action planning. Pointer handlers report transient deltas
 * here; on release the planned actions go through `EditSession.apply` as one
 * transaction. Nothing here mutates the canonical timeline — the returned
 * `EditAction`s are proposals the engine validates.
 */
import type { EditAction } from "./actions.js";
import {
  moveAudioClip,
  moveClip,
  moveTitle,
  trimAudioClip,
  trimClip,
  trimTitle,
  removeAudioClip,
  removeClip,
  removeTitle,
  slipAudioClip,
  slipClip,
  splitAudioClip,
  splitClip,
} from "./actions.js";
import { findClip, type EditorClip, type EditorModel } from "./model.js";
import type { CaptionCue } from "../lib/media.js";
import { newClipId } from "../lib/project.js";
import { supports, type CapabilityReport } from "./capabilities.js";
import type { TimelineDrag } from "./useTimelineGestures.js";

export type Edge = "in" | "out";

/** Snap `t` to the nearest grid step, or to a clip edge within `threshold` s. */
export function snapTime(t: number, gridStep: number, edges: readonly number[], threshold: number): number {
  let best = gridStep > 0 ? Math.round(t / gridStep) * gridStep : t;
  let bestDist = Math.abs(best - t);
  for (const e of edges) {
    const d = Math.abs(e - t);
    if (d <= threshold && d < bestDist) {
      best = e;
      bestDist = d;
    }
  }
  return Math.max(0, best);
}

export function clipEdges(model: EditorModel, exclude: ReadonlySet<string>): number[] {
  const out: number[] = [0];
  for (const lane of model.lanes) {
    for (const c of lane.clips) {
      if (exclude.has(c.id)) continue;
      out.push(c.start, c.start + c.duration);
    }
  }
  return out;
}

/**
 * Video tracks are gapless: a horizontal drag is a reorder, never a free
 * position. Returns the index the dragged clip occupies once removed, from the
 * lane position of `dropTime`.
 */
export function videoDropIndex(lane: { clips: EditorClip[] }, clipId: string, dropTime: number): number {
  const clips = lane.clips.filter((c) => c.id !== clipId);
  const idx = clips.findIndex((c) => dropTime < c.start + c.duration / 2);
  return idx < 0 ? clips.length : idx;
}

/** Plan a completed move gesture for one clip. */
export function planMove(model: EditorModel, clip: EditorClip, target: { time?: number; index?: number }): EditAction[] {
  const lane = model.lanes.find((l) => l.id === clip.ref.trackId);
  switch (clip.ref.kind) {
    case "video": {
      const index =
        target.index ??
        (lane && target.time != null ? videoDropIndex(lane, clip.id, target.time) : clip.ref.index);
      if (index === clip.ref.index) return [];
      return [moveClip(clip.id, index)];
    }
    case "audio": {
      if (target.time == null) return [];
      return [moveAudioClip(clip.id, target.time)];
    }
    case "title": {
      if (target.time == null) return [];
      return [moveTitle(clip.id, target.time * model.fps)];
    }
  }
}

/** Plan a completed multi-clip move: one action per clip (grouped transaction). */
export function planMoveMany(
  model: EditorModel,
  clips: readonly EditorClip[],
  deltaS: number,
): EditAction[] {
  const out: EditAction[] = [];
  for (const c of clips) {
    if (c.ref.kind === "audio") {
      out.push(...planMove(model, c, { time: Math.max(0, c.start + deltaS) }));
    } else if (c.ref.kind === "title") {
      out.push(...planMove(model, c, { time: Math.max(0, c.start + deltaS) }));
    }
    // Video clips ignore pure time deltas — gapless track; reorder via drop index.
  }
  return out;
}

/** Plan a completed edge trim. Returns [] when the trim is a no-op. */
export function planTrim(model: EditorModel, clip: EditorClip, edge: Edge, deltaS: number): EditAction[] {
  if (deltaS === 0 || clip.duration <= 0) return [];
  switch (clip.ref.kind) {
    case "video": {
      const inS = clip.ref.clip.source_in / TICKS;
      const outS = clip.ref.clip.source_out / TICKS;
      const sourceDur = sourceDuration(model, clip.ref.clip.source);
      const [lo, hi] =
        edge === "in"
          ? [Math.max(0, Math.min(inS + deltaS, outS - MIN_CLIP_S)), outS]
          : [inS, Math.min(sourceDur ?? Infinity, Math.max(outS + deltaS, inS + MIN_CLIP_S))];
      if (lo === inS && hi === outS) return [];
      return [trimClip(clip.id, lo, hi)];
    }
    case "audio": {
      const inS = clip.ref.clip.trim_in / TICKS;
      const outS = clip.ref.clip.trim_out / TICKS;
      const sourceDur = sourceDuration(model, clip.ref.clip.source);
      const [lo, hi] =
        edge === "in"
          ? [Math.max(0, Math.min(inS + deltaS, outS - MIN_CLIP_S)), outS]
          : [inS, Math.min(sourceDur ?? Infinity, Math.max(outS + deltaS, inS + MIN_CLIP_S))];
      if (lo === inS && hi === outS) return [];
      return [trimAudioClip(clip.id, lo, hi)];
    }
    case "title": {
      const startF = clip.ref.clip.start_frame;
      const frames = clip.ref.clip.frames;
      const d = Math.round(deltaS * model.fps);
      const [sf, fr] =
        edge === "in"
          ? [startF + d, frames - d]
          : [startF, frames + d];
      if (fr < 1) return [];
      if (sf === startF && fr === frames) return [];
      return [trimTitle(clip.id, sf, fr)];
    }
  }
}

const TICKS = 705_600_000;
const MIN_CLIP_S = 1 / 60;
/** Shortest span a typed trim leaves, in seconds (rightkit-timeline MIN_TRIM). */
export const MIN_TRIM_S = 11_289_600 / TICKS;

/**
 * Plan a typed trim: set one edge of a video or audio clip to the source time
 * `valueS`, keeping at least `MIN_TRIM_S`. A video out stops at the source end
 * (the current out when the duration is unknown); an audio out has no upper
 * bound here, so the engine rejects one past the source. Titles trim in frames.
 */
export function planTrimTo(model: EditorModel, clip: EditorClip, edge: Edge, valueS: number): EditAction[] {
  if (clip.ref.kind === "title") return [];
  const video = clip.ref.kind === "video";
  const inS = (clip.ref.kind === "video" ? clip.ref.clip.source_in : clip.ref.clip.trim_in) / TICKS;
  const outS = (clip.ref.kind === "video" ? clip.ref.clip.source_out : clip.ref.clip.trim_out) / TICKS;
  const maxOutS = video ? sourceDuration(model, clip.ref.clip.source) ?? outS : Infinity;
  const [lo, hi] =
    edge === "in"
      ? [Math.max(0, Math.min(valueS, outS - MIN_TRIM_S)), outS]
      : [inS, Math.min(maxOutS, Math.max(valueS, inS + MIN_TRIM_S))];
  return [video ? trimClip(clip.id, lo, hi) : trimAudioClip(clip.id, lo, hi)];
}

function sourceDuration(model: EditorModel, sourceId: string): number | null {
  return model.sourceDurationS.get(sourceId) ?? null;
}

// ---- zoom and ruler --------------------------------------------------------

/** Timeline zoom limits and opening value, in pixels per second. */
export const TIMELINE_ZOOM = { min: 4, max: 640, initial: 48 } as const;
export const clampZoom = (pps: number) => Math.max(TIMELINE_ZOOM.min, Math.min(TIMELINE_ZOOM.max, pps));
/** The zoom that shows `durationS` across `widthPx`. */
export const fitZoom = (widthPx: number, durationS: number) => clampZoom(widthPx / durationS);
/** Zoom multiplier of one wheel notch: down zooms out, up zooms in. */
export const wheelZoomFactor = (deltaY: number) => (deltaY > 0 ? 0.85 : 1.18);
/** Scroll offset that keeps `timeS` under the pointer at `anchorPx` from the viewport's left edge. */
export const zoomAnchorScroll = (timeS: number, pps: number, gutterPx: number, anchorPx: number) =>
  timeS * pps + gutterPx - anchorPx;
/** The ruler labels frames once a frame is 3 px wide. */
export const rulerShowsFrames = (pps: number, fps: number) => pps >= fps * 3;
/** Frame number within its second for a ruler tick at `timeS`. */
export const rulerFrameNumber = (timeS: number, fps: number) => Math.round((timeS * fps) % fps);

// ---- drag planning ---------------------------------------------------------

/** How close (seconds) a moved clip's start must be to a clip edge or grid line to take it. */
export const SNAP_THRESHOLD_S = 0.08;

/** The transient state of a move drag: the (snapped) time delta and, for footage, the reorder slot. */
export function planDragMove(
  model: EditorModel,
  clipIds: readonly string[],
  rawDeltaS: number,
  { snapping, gridStep, dropTimeS }: { snapping: boolean; gridStep: number; dropTimeS: number },
): { deltaS: number; dropIndex: number | null } {
  const first = findClip(model, clipIds[0] ?? "");
  const targetStart = Math.max(0, (first?.start ?? 0) + rawDeltaS);
  const snapped = snapping
    ? snapTime(targetStart, gridStep, clipEdges(model, new Set(clipIds)), SNAP_THRESHOLD_S)
    : targetStart;
  const deltaS = Math.abs(snapped - targetStart) <= SNAP_THRESHOLD_S ? snapped - (first?.start ?? 0) : rawDeltaS;
  const lane = first?.ref.kind === "video" ? model.lanes.find((l) => l.id === first.ref.trackId) : undefined;
  return { deltaS, dropIndex: first && lane ? videoDropIndex(lane, first.id, dropTimeS) : null };
}

/**
 * Where `clip` is drawn while `drag` is in progress, in seconds. A move shifts every dragged audio and
 * title clip; footage stays put (its track is gapless, so the drop slot shows the reorder). A trim moves
 * the dragged clip's one edge. A scrub or a slip leaves clips where they are.
 */
export function dragPreview(clip: EditorClip, drag: TimelineDrag | null): { start: number; duration: number } {
  const shift = drag?.kind === "move" && clip.ref.kind !== "video" && drag.clipIds.includes(clip.id) ? drag.deltaS : 0;
  const trim = drag?.kind === "trim" && drag.clip.id === clip.id ? drag : null;
  const trimIn = trim?.edge === "in" ? trim.deltaS : 0;
  const trimOut = trim?.edge === "out" ? trim.deltaS : 0;
  return { start: clip.start + shift + trimIn, duration: clip.duration + trimOut - trimIn };
}

/** A released trim handle: a drag under half a frame is a click, not a trim. */
export function planTrimGesture(model: EditorModel, clip: EditorClip, edge: Edge, deltaS: number): EditAction[] {
  return Math.abs(deltaS) < 1 / model.fps / 2 ? [] : planTrim(model, clip, edge, deltaS);
}

/** A released slip drag, rounded to the grid step (or a frame). */
export function planSlipGesture(model: EditorModel, clip: EditorClip, deltaS: number, gridStep: number): EditAction[] {
  const step = gridStep > 0 ? gridStep : 1 / model.fps;
  const d = Math.abs(deltaS) < step / 2 ? 0 : Math.round(deltaS / step) * step;
  if (d === 0) return [];
  return [clip.ref.kind === "audio" ? slipAudioClip(clip.id, d) : slipClip(clip.id, d)];
}

/**
 * A released move drag. `reorder` is footage taking a new slot (`clip` names it); `shift` moves
 * the selection in time, unless the drag is under both a quarter grid step and 20 ms.
 */
export function planMoveGesture(
  model: EditorModel,
  clipIds: readonly string[],
  deltaS: number,
  dropIndex: number | null,
  gridStep: number,
): { kind: "reorder" | "shift" | "none"; clip: EditorClip | null; actions: EditAction[] } {
  const clips = clipIds.map((id) => findClip(model, id)).filter((c): c is EditorClip => Boolean(c));
  const first = clips[0] ?? null;
  if (!first) return { kind: "none", clip: null, actions: [] };
  if (first.ref.kind === "video" && dropIndex != null) {
    return { kind: "reorder", clip: first, actions: planMove(model, first, { index: dropIndex }) };
  }
  if (Math.abs(deltaS) < gridStep / 4 && Math.abs(deltaS) < 0.02) return { kind: "none", clip: first, actions: [] };
  return { kind: "shift", clip: first, actions: planMoveMany(model, clips, deltaS) };
}

// ---- remove and split ------------------------------------------------------

export function removeClipAction(clip: EditorClip): EditAction {
  if (clip.ref.kind === "video") return removeClip(clip.id);
  if (clip.ref.kind === "audio") return removeAudioClip(clip.id);
  return removeTitle(clip.id);
}

export function planRemove(model: EditorModel, clipIds: Iterable<string>): EditAction[] {
  return [...clipIds].flatMap((id) => {
    const clip = findClip(model, id);
    return clip ? [removeClipAction(clip)] : [];
  });
}

/**
 * Splits `clip` at the playhead. The playhead can sit between frames (a seek the player has not
 * answered yet); a cut must land on a frame, so it goes to the nearest one. Titles do not split.
 */
export function planSplitClip(model: EditorModel, clip: EditorClip, playheadS: number): EditAction[] {
  const at = Math.round((playheadS - clip.start) * model.fps) / model.fps;
  if (at <= 0 || at >= clip.duration) return [];
  if (clip.ref.kind === "video") return [splitClip(clip.id, at, newClipId())];
  if (clip.ref.kind === "audio") return [splitAudioClip(clip.id, at, newClipId())];
  return [];
}

/** Split the selected clips, or with no selection whatever the playhead crosses. */
export function planSplit(model: EditorModel, selected: ReadonlySet<string>, playheadS: number): EditAction[] {
  const targets =
    selected.size > 0
      ? [...selected]
      : model.lanes
          .flatMap((l) => l.clips)
          .filter((c) => playheadS > c.start && playheadS < c.start + c.duration)
          .map((c) => c.id);
  return targets.flatMap((id) => {
    const clip = findClip(model, id);
    return clip ? planSplitClip(model, clip, playheadS) : [];
  });
}

// ---- shuttle and selection ---------------------------------------------------

export type ShuttleState = { dir: number; mag: number };
export const IDLE_SHUTTLE: ShuttleState = { dir: 0, mag: 1 };
/** Repeating a shuttle direction quadruples the frame stride, up to 16; a new direction starts at 1. */
export const nextShuttle = (state: ShuttleState, dir: number): ShuttleState => ({
  dir,
  mag: state.dir === dir ? Math.min(state.mag * 4, 16) : 1,
});

/** Selection after a press on `clipId`: additive keeps the rest; a press inside the selection keeps it. */
export function gestureSelection(selected: ReadonlySet<string>, clipId: string, additive: boolean): ReadonlySet<string> {
  if (additive) return new Set(selected).add(clipId);
  return selected.has(clipId) ? selected : new Set([clipId]);
}

/** A clip's context menu opens only while editing, and acts on that clip alone; null means no menu. */
export const menuSelection = (editing: boolean, clipId: string): ReadonlySet<string> | null =>
  editing ? new Set([clipId]) : null;

/** Where drop slot `index` of a footage lane sits, in seconds: the end of the clip before it. */
export function dropSlotTimeS(clips: readonly Pick<EditorClip, "start" | "duration">[], index: number): number {
  const before = clips[index - 1];
  return before ? before.start + before.duration : 0;
}

/** Drops ids the model no longer holds; returns `selected` itself when nothing changed. */
export function liveSelection(model: EditorModel, selected: ReadonlySet<string>): ReadonlySet<string> {
  const live = new Set(model.lanes.flatMap((l) => l.clips.map((c) => c.id)));
  const next = new Set([...selected].filter((id) => live.has(id)));
  return next.size === selected.size ? selected : next;
}

// ---- lanes -----------------------------------------------------------------

export type TimelineLaneRole = "footage" | "broll" | "titles" | "captions" | "voice" | "music" | "other";

/** One drawn lane. `label` is the track's own name; the host words the role. */
export type TimelineLane =
  | { id: string; kind: "video" | "audio" | "overlay"; role: Exclude<TimelineLaneRole, "captions">; label: string; clips: EditorClip[] }
  | { id: string; kind: "captions"; role: "captions"; label: string; cues: CaptionCue[] };

export function audioLaneRole(label: string): "voice" | "music" | "other" {
  const role = label.toLowerCase();
  if (role === "narr" || role === "narration" || role === "dialogue" || role === "voice") return "voice";
  return role === "music" ? "music" : "other";
}

/** Lanes in draw order: footage, B-roll, titles, captions (when there are cues), audio. */
export function timelineLanes(model: EditorModel, cues: CaptionCue[]): TimelineLane[] {
  const out: TimelineLane[] = [];
  model.lanes
    .filter((l) => l.kind === "video")
    .forEach((l, i) => out.push({ id: l.id, kind: "video", role: i === 0 ? "footage" : "broll", label: l.label, clips: l.clips }));
  for (const l of model.lanes.filter((l) => l.kind === "overlay")) {
    out.push({ id: l.id, kind: "overlay", role: "titles", label: l.label, clips: l.clips });
  }
  if (cues.length > 0) out.push({ id: "captions", kind: "captions", role: "captions", label: "captions", cues });
  for (const l of model.lanes.filter((l) => l.kind === "audio")) {
    out.push({ id: l.id, kind: "audio", role: audioLaneRole(l.label), label: l.label, clips: l.clips });
  }
  return out;
}

export const videoClips = (model: EditorModel): EditorClip[] =>
  model.lanes.filter((l) => l.kind === "video").flatMap((l) => l.clips);

/**
 * Which timeline edits apply to a clip: footage and audio split and slip (when the engine can), and
 * unlinked audio can link. `cuttable` says the split and slip rows show; `canSplit` and `canSlip` that they run.
 */
export function clipEditOptions(
  model: EditorModel,
  clip: EditorClip,
  caps: CapabilityReport | null,
): { cuttable: boolean; canSplit: boolean; canSlip: boolean; linkTarget: EditorClip | null } {
  const cuttable = clip.ref.kind === "video" || clip.ref.kind === "audio";
  return {
    cuttable,
    canSplit: cuttable && supports("edit.split", caps),
    canSlip: cuttable && supports("edit.slip", caps),
    linkTarget: clip.ref.kind === "audio" && !clip.link ? (videoClips(model)[0] ?? null) : null,
  };
}
