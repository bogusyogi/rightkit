// Pure helpers behind the reader's find bar, SRT tab and timestamped
// transcript lines. Kept free of React and CSS imports so they can be unit
// tested directly (tests/detail-find-interaction.test.ts).
import type { LibraryDetail } from "../contract.js";

/** Shorter queries match nearly every character; they neither count nor highlight. */
export const FIND_MIN_CHARS = 2;
/** Highlights rendered per transcript. The count still reports every match. */
export const FIND_HIGHLIGHT_CAP = 2000;

export function normalizeFindQuery(query: string): string {
  const q = query.trim();
  return q.length >= FIND_MIN_CHARS ? q : "";
}

/** Keys of a find field: Enter steps (Shift + Enter back), Escape closes the field alone. */
export function findKeyDown(
  event: { key: string; shiftKey: boolean; preventDefault: () => void; stopPropagation: () => void },
  actions: { onStep: (delta: number) => void; onClose: () => void },
): void {
  if (event.key === "Enter") {
    event.preventDefault();
    actions.onStep(event.shiftKey ? -1 : 1);
  } else if (event.key === "Escape") {
    event.preventDefault();
    // A window-level Escape handler must not close the view under the field too.
    event.stopPropagation();
    actions.onClose();
  }
}

/** The active match of all matches, counted from one; null while nothing is typed. */
export function findPosition(
  query: string,
  matchCount: number,
  matchIndex: number,
): { current: number; total: number } | null {
  if (!query.trim()) return null;
  return { current: matchCount === 0 ? 0 : matchIndex + 1, total: matchCount };
}

export function countMatches(text: string, query: string): number {
  const q = normalizeFindQuery(query).toLowerCase();
  if (!q) return 0;
  const haystack = text.toLowerCase();
  let count = 0;
  let from = 0;
  for (;;) {
    const idx = haystack.indexOf(q, from);
    if (idx === -1) break;
    count += 1;
    from = idx + q.length;
  }
  return count;
}

export type FindSegment =
  | { type: "text"; value: string }
  | { type: "match"; value: string; index: number };

/** One pass over the text. Matches past `cap` stay plain text. */
export function findSegments(
  text: string,
  query: string,
  cap: number = FIND_HIGHLIGHT_CAP,
): FindSegment[] {
  const q = normalizeFindQuery(query).toLowerCase();
  if (!q) return [];
  const segs: FindSegment[] = [];
  const lower = text.toLowerCase();
  let from = 0;
  let matchCounter = 0;
  for (;;) {
    const idx = matchCounter < cap ? lower.indexOf(q, from) : -1;
    if (idx === -1) {
      if (from < text.length) segs.push({ type: "text", value: text.slice(from) });
      break;
    }
    if (idx > from) segs.push({ type: "text", value: text.slice(from, idx) });
    segs.push({ type: "match", value: text.slice(idx, idx + q.length), index: matchCounter++ });
    from = idx + q.length;
  }
  return segs;
}

export type QueryMatchPart =
  | { type: "text"; value: string }
  | { type: "match"; value: string; start: number };

/**
 * Every case-insensitive match of the trimmed query, with its position, for a host that numbers and caps the
 * highlights across many lines itself. Unlike `findSegments` there is no minimum length. Null for a blank query.
 */
export function splitQueryMatches(text: string, query: string): QueryMatchPart[] | null {
  const needle = query.trim();
  if (!needle) return null;
  const parts: QueryMatchPart[] = [];
  const pattern = new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "ig");
  let end = 0;
  for (const match of text.matchAll(pattern)) {
    const start = match.index ?? 0;
    if (start > end) parts.push({ type: "text", value: text.slice(end, start) });
    parts.push({ type: "match", value: match[0], start });
    end = start + match[0].length;
  }
  if (end < text.length) parts.push({ type: "text", value: text.slice(end) });
  return parts;
}

export type LineMatchPart =
  | { type: "text"; value: string }
  | { type: "match"; value: string; start: number; index: number };

export interface FindLine<E> {
  entry: E;
  /** Unique among the lines, also when a line repeats. */
  key: string;
  /** The line cut at the query's matches; null for a blank query. */
  parts: LineMatchPart[] | null;
}

/**
 * The lines of a transcript view ready to draw. Matches are numbered from 0 across all lines, so a host can
 * mark the active one; matches from `cap` on are plain text.
 */
export function findLines<E extends { time?: string; text: string }>(
  entries: readonly E[],
  query: string,
  cap: number = FIND_HIGHLIGHT_CAP,
): FindLine<E>[] {
  let next = 0;
  const seen = new Map<string, number>();
  return entries.map((entry) => {
    const parts =
      splitQueryMatches(entry.text, query)?.map((part): LineMatchPart => {
        if (part.type === "text") return part;
        const index = next++;
        return index >= cap ? { type: "text", value: part.value } : { ...part, index };
      }) ?? null;
    const base = `${entry.time ?? "p"}-${entry.text}`;
    const occurrence = seen.get(base) ?? 0;
    seen.set(base, occurrence + 1);
    return { entry, key: `${base}-${occurrence}`, parts };
  });
}

/** The playing line: the last timestamped entry at or before the playhead, or -1. Untimed lines never match. */
export function activeLineIndex(
  entries: ReadonlyArray<{ seconds?: number | null }>,
  playheadS: number | null | undefined,
): number {
  if (playheadS == null) return -1;
  let index = -1;
  entries.forEach((entry, i) => {
    if (entry.seconds != null && entry.seconds <= playheadS) index = i;
  });
  return index;
}

/** Strip markdown syntax for readable display. Handles headings, bold, italic,
 *  links, lists, and horizontal rules. Not a full parser — good enough for
 *  transcript exports which use simple formatting. */
export function stripMarkdown(md: string): string {
  return md
    .replace(/^#{1,6}\s+/gm, "") // headings
    .replace(/\*\*(.+?)\*\*/g, "$1") // bold
    .replace(/__(.+?)__/g, "$1") // bold alt
    .replace(/\*(.+?)\*/g, "$1") // italic
    .replace(/_(.+?)_/g, "$1") // italic alt
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1") // links
    .replace(/^[-*+]\s+/gm, "") // unordered lists
    .replace(/^\d+\.\s+/gm, "") // ordered lists
    .replace(/^>\s+/gm, "") // blockquotes
    .replace(/^---+$/gm, "") // horizontal rules
    .replace(/`([^`]+)`/g, "$1") // inline code
    .trim();
}

/** The text the find bar searches on a markdown tab: exactly what MarkdownBody renders. */
export function findTextForMarkdown(text: string): string {
  return stripMarkdown(text);
}

export interface TranscriptEntry {
  time?: string;
  seconds?: number;
  text: string;
}

/** Lines of the desktop transcript view. With timestamps, `[MM:SS] text` lines
 *  become seekable entries; otherwise blank-line separated blocks. */
export function transcriptEntries(
  detail: Pick<LibraryDetail, "text" | "timedText">,
  timestamps: boolean,
): TranscriptEntry[] {
  const source = timestamps ? (detail.timedText?.trim() ?? "") : detail.text.trim();
  const list: TranscriptEntry[] = [];
  if (timestamps && source) {
    for (const line of source.split(/\r?\n/)) {
      const found = line.match(/^\s*(?:[-*+]\s*)?\[(\d{1,2}:\d{2}(?::\d{2})?)\]\s*(.*)$/);
      if (found) {
        const seconds = stampToSeconds(found[1]);
        list.push({ time: found[1], seconds: seconds ?? undefined, text: found[2] });
      } else if (line.trim()) {
        list.push({ text: line.trim() });
      }
    }
  } else {
    for (const block of source.split(/\n\s*\n/)) {
      const text = block.trim();
      if (text) list.push({ text });
    }
  }
  return list;
}

/** Match count over the entries, computed per entry the way they render. */
export function countEntryMatches(entries: TranscriptEntry[], query: string): number {
  let total = 0;
  for (const entry of entries) total += countMatches(entry.text, query);
  return total;
}

/** `MM:SS` / `H:MM:SS` line stamps from timed_text → seconds (WS-7). */
export function stampToSeconds(stamp: string): number | null {
  const parts = stamp.trim().split(":");
  if (parts.length < 2 || parts.length > 3) return null;
  const nums = parts.map((part) => Number(part));
  if (nums.some((value) => !Number.isFinite(value) || value < 0)) return null;
  return parts.length === 3 ? nums[0] * 3600 + nums[1] * 60 + nums[2] : nums[0] * 60 + nums[1];
}

export interface SrtCue {
  timecode: string;
  startS?: number;
  endS?: number;
  text: string;
}

/** `HH:MM:SS,mmm` (or `.mmm`) SRT timecode → seconds. */
export function srtTimeToSeconds(value: string): number | undefined {
  const m = value.trim().match(/(\d{1,3}):(\d{2}):(\d{2})[,.](\d{1,3})/);
  if (!m) return undefined;
  return Number(m[1]) * 3600 + Number(m[2]) * 60 + Number(m[3]) + Number(m[4]) / 1000;
}

export function parseSrt(srt: string): SrtCue[] {
  const blocks = srt.trim().split(/\n\n+/);
  const cues: SrtCue[] = [];
  for (const block of blocks) {
    const lines = block.trim().split("\n");
    if (lines.length < 2) continue;
    const tcLine = lines.find((line) => line.includes("-->"));
    if (!tcLine) continue;
    const tcIdx = lines.indexOf(tcLine);
    const text = lines
      .slice(tcIdx + 1)
      .join(" ")
      .trim();
    const [start, end] = tcLine.split("-->");
    cues.push({
      timecode: tcLine,
      startS: start ? srtTimeToSeconds(start) : undefined,
      endS: end ? srtTimeToSeconds(end) : undefined,
      text,
    });
  }
  return cues;
}
