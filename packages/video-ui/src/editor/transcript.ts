/**
 * Source↔output time mapping for transcript-driven editing. Mirrors
 * `clip_ranges` in rightkit-video-project (`engine::clip_ranges`): every placed clip
 * range (video gapless accumulation, audio explicit starts) maps a source-ms
 * window onto output seconds. Word-edge evidence stays in the engine's
 * validated `transcript.show` payload — this module only maps numbers.
 */
import type { CaptionCue, TranscriptWord } from "../lib/media.js";
import type { ProjectShow } from "../lib/project.js";
import { fpsValue, ticksToSeconds } from "../lib/project.js";

/** One placed source range: source [inS,outS) lands at outOffS + (t - inS). `alone` marks audio
 * that is not linked to footage. */
export type ClipRange = { inS: number; outS: number; outOffS: number; alone?: boolean };

/** source id → placed ranges, in output order (same walk as the engine). */
export function clipRanges(show: ProjectShow): Map<string, ClipRange[]> {
  const tl = show.timeline;
  const fps = fpsValue(tl.fps);
  const ranges = new Map<string, ClipRange[]>();
  const push = (source: string, r: ClipRange) => {
    const list = ranges.get(source) ?? [];
    list.push(r);
    ranges.set(source, list);
  };
  const placements = new Map(show.layout.map((p) => [p.clip, p]));
  for (const track of tl.video_tracks) {
    for (const clip of track.clips) {
      const p = placements.get(clip.id);
      const inS = ticksToSeconds(clip.source_in);
      const outS = ticksToSeconds(clip.source_out);
      if (!p || outS <= inS) continue;
      push(clip.source, { inS, outS, outOffS: p.start_frame / fps });
    }
  }
  for (const track of tl.audio_tracks) {
    for (const clip of track.clips) {
      const inS = ticksToSeconds(clip.trim_in);
      const outS = ticksToSeconds(clip.trim_out);
      if (outS <= inS) continue;
      push(clip.source, { inS, outS, outOffS: ticksToSeconds(clip.start), alone: clip.link == null });
    }
  }
  for (const list of ranges.values()) list.sort((a, b) => a.outOffS - b.outOffS);
  return ranges;
}

/** Output seconds for a source timestamp in ms, or null when unplaced. */
export function sourceToOutput(ranges: readonly ClipRange[], sourceMs: number): number | null {
  const s = sourceMs / 1000;
  const r = ranges.find((r) => s >= r.inS && s < r.outS);
  return r ? r.outOffS + (s - r.inS) : null;
}

/**
 * Output ranges (seconds) covered by a source window [startMs, endMs). A word
 * or span can be placed more than once; every covered piece is returned so a
 * ripple-delete excises all of them. Pieces that overlap or touch (footage and
 * its linked audio) are merged, and they come latest first: a ripple delete
 * moves only what follows it, so applying them in this order keeps every later
 * piece's coordinates true. Unlinked audio of a source that also has footage is
 * left out: a ripple delete there would remove whatever footage plays under it.
 */
export function coveredOutputRanges(
  ranges: readonly ClipRange[],
  startMs: number,
  endMs: number,
): { startS: number; endS: number }[] {
  const out: { startS: number; endS: number }[] = [];
  const a = startMs / 1000;
  const b = endMs / 1000;
  const footage = ranges.some((r) => r.alone === undefined);
  for (const r of ranges) {
    if (footage && r.alone) continue;
    const lo = Math.max(a, r.inS);
    const hi = Math.min(b, r.outS);
    if (hi <= lo) continue;
    out.push({ startS: r.outOffS + (lo - r.inS), endS: r.outOffS + (hi - r.inS) });
  }
  out.sort((x, y) => x.startS - y.startS);
  const merged: typeof out = [];
  for (const span of out) {
    const last = merged[merged.length - 1];
    if (last && span.startS <= last.endS + 1e-6) last.endS = Math.max(last.endS, span.endS);
    else merged.push(span);
  }
  return merged.reverse();
}

// ---- cues and word selection -----------------------------------------------

/** Index of the cue on screen at `timeS`, or -1. */
export function cueIndexAt(cues: readonly CaptionCue[], timeS: number): number {
  return cues.findIndex((c) => timeS * 1000 >= c.start_ms && timeS * 1000 < c.end_ms);
}

export type TimedWord = TranscriptWord & { confidence?: number; end_source?: string };

/** A run of words in one source, from where the selection started to where it now ends. */
export type WordSelection = { source: string; anchor: number; focus: number };

/** A press on a word: with `extend` in the same source the run grows from its anchor. */
export function selectWord(prev: WordSelection | null, source: string, index: number, extend: boolean): WordSelection {
  return extend && prev && prev.source === source
    ? { source, anchor: prev.anchor, focus: index }
    : { source, anchor: index, focus: index };
}

export const isWordSelected = (sel: WordSelection | null, source: string, index: number): boolean =>
  sel != null &&
  sel.source === source &&
  index >= Math.min(sel.anchor, sel.focus) &&
  index <= Math.max(sel.anchor, sel.focus);

/** The engine placed this word's end by estimate, not from the model's own timing. */
export const wordEndApproximate = (w: TimedWord) => Boolean(w.end_source && w.end_source !== "model");

/** What a selection covers: its source window, the output ranges it occupies, and whether it is all cut. */
export function selectionInfo(words: readonly TimedWord[], ranges: readonly ClipRange[], sel: WordSelection) {
  const picked = words.slice(Math.min(sel.anchor, sel.focus), Math.max(sel.anchor, sel.focus) + 1);
  if (picked.length === 0) return null;
  const startMs = picked[0]!.start_ms;
  const endMs = picked[picked.length - 1]!.end_ms;
  return {
    source: sel.source,
    count: picked.length,
    startMs,
    endMs,
    spans: coveredOutputRanges(ranges, startMs, endMs),
    // A struck selection is one whose words are all unplaced.
    allCut: picked.every((w) => sourceToOutput(ranges, w.start_ms) == null),
  };
}

/**
 * Where a restored source span goes in the footage track: before the first clip of the same source
 * starting at or after it, else after the last one ending at or before it (the point the
 * ripple-delete collapsed), else at the end.
 */
export function restoreIndex(
  clips: readonly { source: string; source_in: number; source_out: number }[],
  source: string,
  inTicks: number,
  outTicks: number,
): number {
  const sameSource = clips.filter((c) => c.source === source);
  const after = sameSource.find((c) => c.source_in >= outTicks);
  if (after) return clips.indexOf(after);
  const before = [...sameSource].reverse().find((c) => c.source_out <= inTicks);
  return before ? clips.indexOf(before) + 1 : clips.length;
}
