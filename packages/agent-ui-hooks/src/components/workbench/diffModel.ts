export type DiffRow =
  | { kind: "hunk"; text: string }
  | { kind: "file"; text: string }
  | { kind: "add"; text: string; oldN: number | null; newN: number | null }
  | { kind: "del"; text: string; oldN: number | null; newN: number | null }
  | { kind: "ctx"; text: string; oldN: number | null; newN: number | null };

export type DiffHunkDecision = "approve" | "reject";

export interface DiffHunk {
  id: string;
  index: number;
  filePath: string | null;
  header: string;
  patch: string;
  rows: DiffRow[];
}

export interface StageDiffHunkPayload {
  toolCallId: string;
  decision: DiffHunkDecision;
  hunkId: string;
  hunkIndex: number;
  filePath: string | null;
  hunkHeader: string;
  patch: string;
}

export function looksLikeDiff(text: string): boolean {
  if (!text.includes("\n")) return false;
  const lines = text.split("\n");
  if (
    lines.some((l) => l.startsWith("@@") || l.startsWith("```diff") || l.startsWith("diff --git"))
  ) {
    return true;
  }
  const hasAdded = lines.some((l) => /^\+(?!\+\+)/.test(l));
  const hasRemoved = lines.some((l) => /^-(?!--)/.test(l));
  return hasAdded && hasRemoved;
}

function cleanDiffText(text: string): string {
  return text.replace(/```diff\n?|```/g, "");
}

export function parseDiffRows(text: string): DiffRow[] {
  const lines = cleanDiffText(text).split("\n");
  let oldN = 0;
  let newN = 0;
  let insideHunk = false;
  const rows: DiffRow[] = [];
  for (const line of lines) {
    const hunk = /^@@\s*-(\d+)(?:,\d+)?\s+\+(\d+)(?:,\d+)?\s*@@/.exec(line);
    if (line.startsWith("diff --git")) {
      insideHunk = false;
      rows.push({ kind: "file", text: line });
    } else if (hunk) {
      oldN = Number(hunk[1]);
      newN = Number(hunk[2]);
      insideHunk = true;
      rows.push({ kind: "hunk", text: line });
    } else if (
      !insideHunk &&
      /^(\+\+\+|---|index |new file|deleted file|rename |similarity )/.test(line)
    ) {
      rows.push({ kind: "file", text: line });
    } else if (line.startsWith("+")) {
      rows.push({ kind: "add", text: line.slice(1), oldN: null, newN: newN++ });
    } else if (line.startsWith("-")) {
      rows.push({ kind: "del", text: line.slice(1), oldN: oldN++, newN: null });
    } else {
      rows.push({
        kind: "ctx",
        text: line.startsWith(" ") ? line.slice(1) : line,
        oldN: oldN++,
        newN: newN++,
      });
    }
  }
  return rows;
}

function filePathFromLine(line: string): string | null {
  const plusPath = /^\+\+\+\s+b\/(.+)$/.exec(line);
  if (plusPath) return plusPath[1];
  const diffPath = /^diff --git\s+a\/(.+?)\s+b\/(.+)$/.exec(line);
  if (diffPath) return diffPath[2];
  return null;
}

function isFileHeaderLine(line: string): boolean {
  return /^(\+\+\+|---|diff --git|index |new file|deleted file|rename |similarity )/.test(line);
}

export function parseDiffHunks(text: string): DiffHunk[] {
  const lines = cleanDiffText(text).split("\n");
  const hunks: DiffHunk[] = [];
  let fileHeaderLines: string[] = [];
  let filePath: string | null = null;
  let currentHeader: string | null = null;
  let currentLines: string[] = [];

  const flush = () => {
    if (!currentHeader) return;
    const hunkIndex = hunks.length;
    const id = `${filePath ?? "diff"}:${hunkIndex}`;
    const patchLines = [...fileHeaderLines, ...currentLines];
    hunks.push({
      id,
      index: hunkIndex,
      filePath,
      header: currentHeader,
      patch: patchLines.join("\n"),
      rows: parseDiffRows(currentLines.join("\n")),
    });
    currentHeader = null;
    currentLines = [];
  };

  for (const line of lines) {
    if (line.startsWith("@@")) {
      flush();
      currentHeader = line;
      currentLines = [line];
      continue;
    }

    if (currentHeader && !line.startsWith("diff --git")) {
      currentLines.push(line);
      continue;
    }

    if (isFileHeaderLine(line)) {
      if (currentHeader) flush();
      if (line.startsWith("diff --git")) {
        fileHeaderLines = [line];
      } else {
        fileHeaderLines.push(line);
      }
      filePath = filePathFromLine(line) ?? filePath;
      continue;
    }

    if (currentHeader) {
      currentLines.push(line);
    }
  }
  flush();
  return hunks;
}

export function buildStageDiffHunkPayload(
  toolCallId: string,
  hunk: Pick<DiffHunk, "id" | "index" | "filePath" | "header" | "patch">,
  decision: DiffHunkDecision,
): StageDiffHunkPayload {
  return {
    toolCallId,
    decision,
    hunkId: hunk.id,
    hunkIndex: hunk.index,
    filePath: hunk.filePath,
    hunkHeader: hunk.header,
    patch: hunk.patch,
  };
}
