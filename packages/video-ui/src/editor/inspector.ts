/**
 * The rules behind a clip inspector: audio gain and ducking units, title text, placement and timing,
 * and the source time under the playhead. Pure; the host draws the controls.
 */
import {
  editTitle,
  linkNarration,
  positionTitle,
  setUnder,
  trimTitle,
  unlinkNarration,
  type EditAction,
  type UnderMode,
} from "./actions.js";
import { findClip, type EditorClip, type EditorModel } from "./model.js";
import { ticksToSeconds, type OverlayClip, type TitleTemplate } from "../lib/project.js";

/** Range and step of a clip gain control, in decibels. */
export const GAIN_LIMITS_DB = { min: -60, max: 12, step: 0.5 } as const;
export const DEFAULT_DUCK_DB = 12;
export const MAX_TITLE_CHARS = 160;

/** The first selected clip the model holds. */
export function inspectedClip(model: EditorModel, selection: ReadonlySet<string>): EditorClip | null {
  for (const id of selection) {
    const hit = findClip(model, id);
    if (hit) return hit;
  }
  return null;
}

/** Sources a video take can come from. */
export const videoSources = (model: EditorModel) => model.sources.filter((s) => s.info.video);

/** Source time of a video clip under the playhead when it is inside the clip; otherwise source-in. */
export function sourceTimeAt(clip: EditorClip, playheadS: number | undefined): number {
  if (clip.ref.kind !== "video") return 0;
  const inS = ticksToSeconds(clip.ref.clip.source_in);
  const outS = ticksToSeconds(clip.ref.clip.source_out);
  if (playheadS === undefined || playheadS < clip.start || playheadS > clip.start + clip.duration) return inS;
  return Math.min(outS, Math.max(inS, inS + (playheadS - clip.start)));
}

/** MilliDb (thousandths of a dB) to decibels. */
export const milliDbToDb = (milliDb: number) => milliDb / 1000;

/** The gain correction on a video clip's own audio, in decibels. */
export const clipGainCorrectionDb = (model: EditorModel, clipId: string) =>
  milliDbToDb(model.corrections.audio[clipId]?.gain ?? 0);

/** One arrow-key step of a gain control, held inside its limits. */
export const nudgeGainDb = (db: number, direction: 1 | -1) =>
  Math.max(GAIN_LIMITS_DB.min, Math.min(GAIN_LIMITS_DB.max, db + direction * GAIN_LIMITS_DB.step));

/** One arrow key on a gain slider; null for a key that does not step it. */
export const gainKeyStep = (db: number, key: string): number | null =>
  key === "ArrowRight" ? nudgeGainDb(db, 1) : key === "ArrowLeft" ? nudgeGainDb(db, -1) : null;

/** A typed number. Blank reads as 0; text that is not a number is null, so the field keeps its value. */
export function parseNumberField(text: string): number | null {
  const value = Number(text);
  return Number.isFinite(value) ? value : null;
}

/** A typed duck amount; blank or not a number reads as 0 dB. */
export const parseDuckDb = (text: string): number => Number(text) || 0;

/** The duck amount a control opens with: the saved one while ducking, else the default. */
export const duckDraftDb = (under: UnderMode) =>
  under.mode === "duck" ? milliDbToDb(under.amount) : DEFAULT_DUCK_DB;

/** The `under` value for a chosen mode; `duckDb` is how far ducking turns the video audio down. */
export function underAudio(mode: string, duckDb: number): UnderMode {
  if (mode === "mute") return { mode: "mute" };
  if (mode === "duck") return { mode: "duck", amount: Math.round(duckDb * 1000) };
  return { mode: "keep" };
}

/** The edit that sets what an audio clip does to the video audio under it. */
export const underAudioEdit = (audioId: string, mode: string, duckDb: number): EditAction =>
  setUnder(audioId, underAudio(mode, duckDb));

export const titleText = (t: TitleTemplate) => (t.template === "lower_third" ? t.title : t.text);

/** The same words in another template. */
export function titleAs(kind: string, text: string): TitleTemplate {
  if (kind === "lower_third") return { template: "lower_third", title: text };
  return kind === "centered" ? { template: "centered", text } : { template: "caption", text };
}

export function withTitleText(t: TitleTemplate, text: string): TitleTemplate {
  return t.template === "lower_third" ? { ...t, title: text } : { ...t, text };
}

/** An empty subtitle is no subtitle. */
export function withTitleSubtitle(t: TitleTemplate, subtitle: string): TitleTemplate {
  return t.template === "lower_third" ? { ...t, subtitle: subtitle || undefined } : t;
}

/** Stored positions run 0..1000 across the frame; controls show percent. An unplaced title is centred. */
export function titlePositionPct(model: EditorModel, clipId: string): { x: number; y: number } {
  const p = model.corrections.positions[clipId];
  return { x: (p?.x ?? 500) / 10, y: (p?.y ?? 500) / 10 };
}

export function planTitlePosition(model: EditorModel, clipId: string, axis: "x" | "y", pct: number): EditAction {
  const p = model.corrections.positions[clipId];
  const next = { x: p?.x ?? 500, y: p?.y ?? 500, [axis]: pct * 10 };
  return positionTitle(clipId, next.x, next.y);
}

export type TitleTimingField = "start" | "duration" | "fadeIn" | "fadeOut";

export function titleTimingS(model: EditorModel, clip: OverlayClip): Record<TitleTimingField, number> {
  return {
    start: clip.start_frame / model.fps,
    duration: clip.frames / model.fps,
    fadeIn: (clip.fade_in_frames ?? 0) / model.fps,
    fadeOut: (clip.fade_out_frames ?? 0) / model.fps,
  };
}

/**
 * One typed timing value in seconds. Duration keeps at least a frame and a fade is never negative.
 * `template` is the drafted one, which a fade edit saves with it.
 */
export function planTitleTiming(
  model: EditorModel,
  clip: OverlayClip,
  template: TitleTemplate,
  field: TitleTimingField,
  seconds: number,
): EditAction {
  const frames = seconds * model.fps;
  const fadeIn = clip.fade_in_frames ?? 0;
  const fadeOut = clip.fade_out_frames ?? 0;
  if (field === "start") return trimTitle(clip.id, frames, clip.frames);
  if (field === "duration") return trimTitle(clip.id, clip.start_frame, Math.max(1, frames));
  if (field === "fadeIn") return editTitle(clip.id, template, Math.max(0, frames), fadeOut);
  return editTitle(clip.id, template, fadeIn, Math.max(0, frames));
}

/** Saves a drafted title with the clip's own fades. */
export const planTitleEdit = (clip: OverlayClip, template: TitleTemplate): EditAction =>
  editTitle(clip.id, template, clip.fade_in_frames ?? 0, clip.fade_out_frames ?? 0);

/** Links an audio clip to the picked video clip; picking none unlinks it. */
export const planNarrationLink = (audioId: string, videoId: string): EditAction =>
  videoId ? linkNarration(audioId, videoId) : unlinkNarration(audioId);
