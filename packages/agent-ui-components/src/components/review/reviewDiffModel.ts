import type { ChangeEntry, DiffRow } from "./runChangesClient.js";
import type { RevisionComment } from "./runChangesStore.js";

const SCOPE_ORDER: ChangeEntry["classification"][] = [
  "tracked",
  "untracked",
  "renamed",
  "deleted",
  "generated",
  "binary",
  "secret",
  "too_large",
  "conflict",
  "complete",
  "partial",
];

export interface GroupedScope {
  scope: ChangeEntry["classification"];
  entries: ChangeEntry[];
}

export function groupByScope(entries: ChangeEntry[]): GroupedScope[] {
  const byScope = new Map<ChangeEntry["classification"], ChangeEntry[]>();
  for (const entry of entries) {
    const bucket = byScope.get(entry.classification) ?? [];
    bucket.push(entry);
    byScope.set(entry.classification, bucket);
  }
  return SCOPE_ORDER.filter((scope) => byScope.has(scope)).map((scope) => ({
    scope,
    entries: byScope.get(scope) ?? [],
  }));
}

export interface ReviewDiffLabels {
  changes: string;
  line: (line: number) => string;
  removedLine: (line: number) => string;
}

export interface CommentTarget {
  anchorOffset: number;
  rowKey: string;
  lineLabel: string | null;
}

export interface KeyedRow {
  key: string;
  row: DiffRow;
}

export interface Hunk {
  key: string;
  name: string;
  lines: DiffRow[];
}

export function groupHunks(rows: DiffRow[], labels: ReviewDiffLabels): { hunks: Hunk[]; notes: string[] } {
  const hunks: Hunk[] = [];
  const notes: string[] = [];
  let current: Hunk | null = null;
  for (const row of rows) {
    if (row.kind === "file") {
      if (!row.text.startsWith("diff --git")) notes.push(row.text);
      continue;
    }
    if (row.kind === "hunk") {
      const start = row.newLine ?? row.oldLine;
      const name = /^@@[^@]*@@\s*(.*)$/.exec(row.text)?.[1]?.trim() ?? "";
      current = {
        key: `h${hunks.length}`,
        name: name || (start === null ? labels.changes : labels.line(start)),
        lines: [],
      };
      hunks.push(current);
      continue;
    }
    if (!current) {
      const start = row.newLine ?? row.oldLine;
      current = {
        key: `h${hunks.length}`,
        name: start === null ? labels.changes : labels.line(start),
        lines: [],
      };
      hunks.push(current);
    }
    current.lines.push(row);
  }
  return { hunks, notes };
}

export function anchorOf(row: DiffRow): number | null {
  const line = row.newLine ?? row.oldLine;
  return line === null ? null : Math.max(0, line - 1);
}

export function lineLabelOf(row: DiffRow, labels: ReviewDiffLabels): string | null {
  const line = row.newLine ?? row.oldLine;
  if (line === null) return null;
  return row.kind === "del" ? labels.removedLine(line) : labels.line(line);
}

export function placeComments(rows: KeyedRow[], comments: RevisionComment[]) {
  const byKey = new Map(rows.map((item) => [item.key, item.row]));
  const byAnchor = new Map<number, string>();
  for (const { key, row } of rows) {
    const anchor = anchorOf(row);
    if (anchor === null) continue;
    if (!byAnchor.has(anchor) || row.kind !== "del") byAnchor.set(anchor, key);
  }
  const placed = new Map<string, RevisionComment[]>();
  const loose: RevisionComment[] = [];
  for (const comment of comments) {
    const own = comment.rowKey ? byKey.get(comment.rowKey) : undefined;
    const key =
      own && (anchorOf(own) ?? comment.anchorOffset) === comment.anchorOffset
        ? comment.rowKey
        : byAnchor.get(comment.anchorOffset);
    if (!key) {
      loose.push(comment);
      continue;
    }
    placed.set(key, [...(placed.get(key) ?? []), comment]);
  }
  return { placed, loose };
}

/** The line a diff row is numbered by: the new one, else the old one. */
export function lineNumberOf(row: DiffRow): number | null {
  return row.newLine ?? row.oldLine ?? null;
}
