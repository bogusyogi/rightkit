import { useMemo, useState } from "react";
import Icon from "@rightkit/agent-ui-core/components/Icon";
import { positional } from "@rightkit/agent-ui-core/lib/positional";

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

function renderRows(rows: DiffRow[]) {
  return positional(rows).map(({ position, value: r }) => {
    if (r.kind === "hunk" || r.kind === "file") {
      return (
        <div key={position} className="select-none bg-bg px-2.5 text-text-3">
          {r.text || " "}
        </div>
      );
    }
    const add = r.kind === "add";
    const del = r.kind === "del";
    return (
      <div key={position} className={`flex gap-2.5 px-2.5 ${add ? "bg-tint" : del ? "bg-rose" : ""}`}>
        <span className="w-8 flex-none select-none text-right text-text-3 tabular-nums">
          {r.newN ?? r.oldN ?? ""}
        </span>
        <span className={`w-2 flex-none select-none ${add ? "text-accent" : del ? "text-danger" : ""}`}>
          {add ? "+" : del ? "−" : ""}
        </span>
        <span className="min-w-0 flex-1 whitespace-pre-wrap text-text [overflow-wrap:anywhere]">
          {r.text || " "}
        </span>
      </div>
    );
  });
}

function DiffHeader({ text, right }: { text: string; right?: React.ReactNode }) {
  const [copied, setCopied] = useState(false);
  const [copyFailed, setCopyFailed] = useState(false);

  function copyDiff() {
    navigator.clipboard
      .writeText(text ?? "")
      .then(() => {
        setCopied(true);
        setCopyFailed(false);
        window.setTimeout(() => setCopied(false), 1500);
      })
      .catch(() => {
        setCopyFailed(true);
        setCopied(false);
        window.setTimeout(() => setCopyFailed(false), 2000);
      });
  }

  return (
    <div className="flex items-center gap-2 border-b border-line bg-bg px-2.5 py-1 text-[12px] font-medium text-text-3">
      <span className="min-w-0 flex-1 truncate">Diff</span>
      {right}
      <button
        type="button"
        title={copyFailed ? "Copy failed" : copied ? "Copied" : "Copy diff"}
        aria-label={copyFailed ? "Copy failed" : copied ? "Copied diff" : "Copy diff"}
        data-testid="diff-copy-button"
        className="cr-control-pill inline-flex h-6 items-center gap-1 rounded-lg border border-line-2 bg-panel px-2 text-[12px] font-medium text-text-3 hover:bg-bg hover:text-text"
        onClick={copyDiff}
      >
        <Icon name={copyFailed ? "flag" : copied ? "check" : "copy"} size={11} />
        {copied ? "Copied!" : copyFailed ? "Failed" : "Copy"}
      </button>
    </div>
  );
}

export default function DiffView({
  text,
  onStageHunk,
}: {
  text: string;
  onStageHunk?: (hunk: DiffHunk, decision: DiffHunkDecision) => Promise<void> | void;
}) {
  const rows = useMemo(() => parseDiffRows(text), [text]);
  const hunks = useMemo(() => parseDiffHunks(text), [text]);
  const [hunkStates, setHunkStates] = useState<
    Record<string, DiffHunkDecision | "pending" | "error">
  >({});

  const handleHunkDecision = async (hunk: DiffHunk, decision: DiffHunkDecision) => {
    if (!onStageHunk) return;
    setHunkStates((current) => ({ ...current, [hunk.id]: "pending" }));
    try {
      await onStageHunk(hunk, decision);
      setHunkStates((current) => ({ ...current, [hunk.id]: decision }));
    } catch {
      setHunkStates((current) => ({ ...current, [hunk.id]: "error" }));
    }
  };

  if (hunks.length === 0) {
    return (
      <div className="m-0 overflow-hidden rounded-xl border border-line bg-panel font-mono text-[12px] leading-[1.7]">
        <DiffHeader text={text} right={null} />
        <div className="max-h-[360px] overflow-auto">{renderRows(rows)}</div>
      </div>
    );
  }

  return (
    <div className="m-0 flex max-h-[460px] flex-col overflow-hidden rounded-xl border border-line bg-panel font-mono text-[12px] leading-[1.7]">
      <DiffHeader text={text} />
      <div className="min-h-0 flex-1 overflow-auto">
        {hunks.map((hunk) => {
          const state = hunkStates[hunk.id];
          const actionDisabled = state === "pending";
          return (
            <div key={hunk.id} className="border-b border-line last:border-b-0">
              <div className="flex min-h-9 items-center gap-2 bg-bg px-2.5 py-1 text-[12px] text-text-3">
                <span className="min-w-0 flex-1 truncate">
                  {hunk.filePath ? `${hunk.filePath}  ${hunk.header}` : hunk.header}
                </span>
                {state && state !== "pending" ? (
                  <span className="select-none rounded-[7px] bg-mist px-2 py-[3px] text-[11.5px] font-medium text-text-3">
                    {state === "error" ? "Failed" : state === "approve" ? "Approved" : "Rejected"}
                  </span>
                ) : null}
                {onStageHunk ? (
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      title="Approve hunk"
                      aria-label={`Approve hunk ${hunk.index + 1}`}
                      disabled={actionDisabled}
                      className="inline-flex h-7 items-center gap-1 rounded-lg border border-line-2 bg-panel px-2 text-[12px] font-medium text-accent hover:bg-mist disabled:cursor-not-allowed disabled:opacity-50"
                      onClick={() => void handleHunkDecision(hunk, "approve")}
                    >
                      <Icon name="check" size={13} />
                      Approve
                    </button>
                    <button
                      type="button"
                      title="Reject hunk"
                      aria-label={`Reject hunk ${hunk.index + 1}`}
                      disabled={actionDisabled}
                      className="inline-flex h-7 items-center gap-1 rounded-lg border border-line-2 bg-panel px-2 text-[12px] font-medium text-danger hover:bg-mist disabled:cursor-not-allowed disabled:opacity-50"
                      onClick={() => void handleHunkDecision(hunk, "reject")}
                    >
                      <Icon name="close" size={13} />
                      Reject
                    </button>
                  </div>
                ) : null}
              </div>
              <div>
                {renderRows(hunk.rows.filter((row) => row.kind !== "hunk" && row.kind !== "file"))}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
