// Shape and state of a folder search. The Rust side is crates/rightkit-document-workspace/src/
// folder_search.rs; these types mirror its serde output (camelCase fields, snake_case end values).
import { notices } from "../../../notices.js";

export interface FolderSearchOptions {
  matchCase: boolean;
  wholeWord: boolean;
  /** Treat the text as a regular expression. */
  pattern: boolean;
}

export interface FolderSearchMatch {
  /** 1-based line number. */
  line: number;
  /** Line text around the match, at most 240 characters. */
  text: string;
  /** Character offset of the highlight start in `text`. */
  start: number;
  /** Character offset just past the highlight in `text`. */
  end: number;
}

export interface FolderSearchFileHit {
  /** Display path of the file. */
  path: string;
  matches: FolderSearchMatch[];
}

export interface FolderSearchStats {
  filesVisited: number;
  filesSearched: number;
  matches: number;
  skippedBinary: number;
  skippedTooLarge: number;
  unreadable: number;
}

export type FolderSearchEnd = "complete" | "limit_reached" | "cancelled";

export interface FolderSearchBatch {
  hits: FolderSearchFileHit[];
  stats: FolderSearchStats;
  /** Set only on the final batch. */
  end: FolderSearchEnd | null;
}

/** One row of the results list: a match with the file it belongs to. */
export interface FolderSearchRow {
  path: string;
  match: FolderSearchMatch;
}

export type FolderSearchStatus = "idle" | "running" | "stopping" | "done" | "error";

export interface FolderSearchState {
  status: FolderSearchStatus;
  /** Id of the search that owns the results on screen. */
  searchId: number | null;
  hits: FolderSearchFileHit[];
  stats: FolderSearchStats;
  end: FolderSearchEnd | null;
  /** Plain-language error, shown to the user. */
  error: string | null;
}

export const EMPTY_FOLDER_SEARCH_STATS: FolderSearchStats = {
  filesVisited: 0,
  filesSearched: 0,
  matches: 0,
  skippedBinary: 0,
  skippedTooLarge: 0,
  unreadable: 0,
};

export const IDLE_FOLDER_SEARCH: FolderSearchState = {
  status: "idle",
  searchId: null,
  hits: [],
  stats: EMPTY_FOLDER_SEARCH_STATS,
  end: null,
  error: null,
};

/** Start a new search: clears the previous results. */
export function beginFolderSearch(searchId: number): FolderSearchState {
  return { ...IDLE_FOLDER_SEARCH, status: "running", searchId };
}

/** Fold one batch from search `searchId` into the state. Batches from other searches are ignored. */
export function applyFolderSearchBatch(
  state: FolderSearchState,
  searchId: number,
  batch: FolderSearchBatch,
): FolderSearchState {
  if (state.searchId !== searchId) return state;
  if (state.status !== "running" && state.status !== "stopping") return state;
  const hits = batch.hits.length > 0 ? [...state.hits, ...batch.hits] : state.hits;
  if (batch.end === null) {
    return { ...state, hits, stats: batch.stats };
  }
  return {
    ...state,
    hits,
    stats: batch.stats,
    end: batch.end,
    status: "done",
  };
}

/** Results flattened to one row per match, in display order. */
export function flattenFolderSearchRows(hits: readonly FolderSearchFileHit[]): FolderSearchRow[] {
  const rows: FolderSearchRow[] = [];
  for (const hit of hits) {
    for (const match of hit.matches) rows.push({ path: hit.path, match });
  }
  return rows;
}

/** Results grouped by file for display. Each match carries its row index, the same one it has in
 *  `flattenFolderSearchRows`, which keyboard movement and opening use. */
export function groupFolderSearchHits(
  hits: readonly FolderSearchFileHit[],
): { path: string; matches: { match: FolderSearchMatch; index: number }[] }[] {
  let next = 0;
  return hits.map((hit) => ({
    path: hit.path,
    matches: hit.matches.map((match) => ({ match, index: next++ })),
  }));
}

/** Split a match's text into before, highlighted and after parts. Offsets count code points. */
export function splitHighlight(match: FolderSearchMatch): {
  before: string;
  marked: string;
  after: string;
} {
  const chars = Array.from(match.text);
  const start = Math.max(0, Math.min(match.start, chars.length));
  const end = Math.max(start, Math.min(match.end, chars.length));
  return {
    before: chars.slice(0, start).join(""),
    marked: chars.slice(start, end).join(""),
    after: chars.slice(end).join(""),
  };
}

/** Last path segment, for file headers. Accepts either separator. */
export function fileNameOf(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

/** Summary of the state, for the status line. */
export function folderSearchSummary(state: FolderSearchState): string {
  const { matches } = state.stats;
  const files = state.hits.length;
  if (state.status === "running" || state.status === "stopping") {
    return notices().folderSearchRunning(matches, files);
  }
  if (state.end === "cancelled") {
    return notices().folderSearchStopped(matches, files);
  }
  if (state.end === "limit_reached") {
    return notices().folderSearchLimitReached(matches, files);
  }
  return notices().folderSearchDone(matches, files);
}

/** Note on files the search did not read. Empty when every text file was read. */
export function folderSearchSkipNote(stats: FolderSearchStats): string {
  const parts: string[] = [];
  if (stats.skippedTooLarge > 0) {
    parts.push(notices().searchSkippedTooLarge(stats.skippedTooLarge));
  }
  if (stats.skippedBinary > 0) {
    parts.push(notices().searchSkippedBinary(stats.skippedBinary));
  }
  if (stats.unreadable > 0) {
    parts.push(notices().searchUnreadable(stats.unreadable));
  }
  if (parts.length === 0) return "";
  return notices().searchNotSearched(parts);
}
