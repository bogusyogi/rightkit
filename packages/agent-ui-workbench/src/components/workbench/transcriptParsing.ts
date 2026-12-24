import type { TranscriptMessage } from "@rightkit/agent-ui-core/lib/types";
import { parseExternalizedOutput, stripAgentBookkeeping } from "@rightkit/agent-ui-core/lib/messageNotices";
import { looksLikeDiff as looksLikeRenderableDiff } from "@rightkit/agent-ui-hooks/components/workbench/diffModel";

const FILE_EDIT_TOOL_NAMES = new Set(["edit_file", "multi_edit", "write_file", "apply_patch"]);
const HUNK_HEADER_PATTERN = /^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@/;
const DIFF_SHAPE_PATTERN = /^@@|\n@@|\n[+-]|\n```diff/m;

export function looksLikeDiff(text: string): boolean {
  return DIFF_SHAPE_PATTERN.test(text);
}

export interface EditedFileChange {
  filePath: string;
  additions: number;
  deletions: number;
  diff: string;
}

export function parseEditedFilePath(argumentsJson: string): string | null {
  try {
    const parsed = JSON.parse(argumentsJson) as Record<string, unknown>;
    const candidate = parsed.filePath ?? parsed.path ?? parsed.file_path ?? parsed.notebook_path;
    return typeof candidate === "string" ? candidate : null;
  } catch {
    return null;
  }
}

export function countDiffStats(diffText: string): { additions: number; deletions: number } {
  let additions = 0;
  let deletions = 0;
  // Lines still owed by the current hunk; inside a hunk every +/- line is a change.
  let oldLeft = 0;
  let newLeft = 0;
  const lines = diffText.split("\n");
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    if (oldLeft <= 0 && newLeft <= 0) {
      const hunk = HUNK_HEADER_PATTERN.exec(line);
      if (hunk) {
        oldLeft = Number(hunk[1] ?? 1);
        newLeft = Number(hunk[2] ?? 1);
        continue;
      }
      // A file header is a `---` line directly followed by a `+++` line.
      if (line.startsWith("--- ") && lines[index + 1]?.startsWith("+++ ")) {
        index += 1;
        continue;
      }
    }
    if (line.startsWith("+")) {
      additions += 1;
      newLeft -= 1;
    } else if (line.startsWith("-")) {
      deletions += 1;
      oldLeft -= 1;
    } else if (!line.startsWith("\\")) {
      oldLeft -= 1;
      newLeft -= 1;
    }
  }
  return { additions, deletions };
}

/** A tool call's JSON arguments as displayable key/value pairs. */
export function parseToolArguments(argumentsJson: string): Array<{ key: string; value: string }> {
  const trimmed = argumentsJson.trim();
  if (!trimmed) return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    return [{ key: "raw", value: trimmed }];
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return [{ key: "value", value: typeof parsed === "string" ? parsed : JSON.stringify(parsed) }];
  }
  return Object.entries(parsed as Record<string, unknown>).map(([key, raw]) => ({
    key,
    value:
      raw == null || typeof raw === "string" || typeof raw === "number" || typeof raw === "boolean"
        ? String(raw)
        : JSON.stringify(raw),
  }));
}

export function extractStdout(resultText: string): string {
  const fence = /```(?:[a-zA-Z0-9_-]*)\n([\s\S]*?)\n```/.exec(resultText);
  if (fence?.[1]) return fence[1];
  return resultText;
}

/** The exit code a command result reports and whether it passed (exit 0); null when none is reported. */
export function extractCommandExit(resultText: string): { code: number; passed: boolean } | null {
  const code = extractExitCode(resultText);
  return code === null ? null : { code, passed: code === 0 };
}

export function extractExitCode(resultText: string): number | null {
  const explicit = /(?:exit(?:ed)?[_ -]?code|exit)[:=]\s*(-?\d+)/i.exec(resultText);
  if (explicit) return Number(explicit[1]);
  return null;
}

/** Pairs file-edit tool calls with their diff results and collects the changes of one turn. */
export function createEditedFileCollector() {
  const pendingCallPaths = new Map<string, string>();
  let pending: EditedFileChange[] = [];
  return {
    callStarted(call: { id: string; name: string; argumentsJson: string }): void {
      if (!FILE_EDIT_TOOL_NAMES.has(call.name)) return;
      const filePath = parseEditedFilePath(call.argumentsJson);
      if (filePath) pendingCallPaths.set(call.id, filePath);
    },
    /** True when the result was taken as a file change. */
    resultAdded(result: { toolCallId?: string | null; summary: string }): boolean {
      const toolCallId = result.toolCallId;
      const filePath = toolCallId ? pendingCallPaths.get(toolCallId) : undefined;
      if (!toolCallId || !filePath || !looksLikeDiff(result.summary)) return false;
      pendingCallPaths.delete(toolCallId);
      const diff = extractStdout(result.summary);
      pending.push({ filePath, ...countDiffStats(diff), diff });
      return true;
    },
    take(): EditedFileChange[] {
      const files = pending;
      pending = [];
      return files;
    },
  };
}

export type ContentSegment =
  | { kind: "text"; text: string }
  | { kind: "code"; code: string; language: string };

export function splitFencedCodeBlocks(content: string): ContentSegment[] {
  const segments: ContentSegment[] = [];
  const fence = /```([^\n`]*)\n?([\s\S]*?)```/g;
  let lastIndex = 0;
  for (const match of content.matchAll(fence)) {
    if (match.index > lastIndex) {
      segments.push({ kind: "text", text: content.slice(lastIndex, match.index) });
    }
    segments.push({ kind: "code", language: match[1]?.trim() ?? "", code: match[2] ?? "" });
    lastIndex = match.index + match[0].length;
  }
  if (lastIndex < content.length) {
    segments.push({ kind: "text", text: content.slice(lastIndex) });
  }
  return segments.length > 0 ? segments : [{ kind: "text", text: content }];
}

export function isImageBlock(summary: string): boolean {
  return summary.startsWith("[image-block]");
}

export function parseImageBlock(summary: string) {
  const metadata: Record<string, string> = {};
  for (const line of summary.split("\n")) {
    const colonIndex = line.indexOf(":");
    if (colonIndex > 0) {
      metadata[line.slice(0, colonIndex).trim()] = line.slice(colonIndex + 1).trim();
    }
  }
  return {
    dataUrl: metadata.data_url,
    path: metadata.path,
    dimensions: metadata.dimensions || "",
    size: metadata.size || "",
  };
}

interface BubbleProps {
  message: TranscriptMessage;
  density?: unknown;
  onEdit?: unknown;
}

/** Memo comparison for a transcript bubble: true when nothing it draws has changed. */
export function sameBubbleProps(prev: BubbleProps, next: BubbleProps): boolean {
  if (prev.message === next.message && prev.density === next.density) return true;
  if (prev.message.id !== next.message.id) return false;
  if (prev.message.$kind !== next.message.$kind) return false;
  if (prev.density !== next.density) return false;
  if (
    (prev.message.$kind === "assistant" || prev.message.$kind === "user") &&
    (next.message.$kind === "assistant" || next.message.$kind === "user")
  ) {
    if (prev.message.content !== next.message.content) return false;
    if (
      prev.message.$kind === "user" &&
      next.message.$kind === "user" &&
      prev.message.attachments !== next.message.attachments
    ) {
      return false;
    }
    if (
      prev.message.$kind === "assistant" &&
      next.message.$kind === "assistant" &&
      prev.message.reasoningContent !== next.message.reasoningContent
    ) {
      return false;
    }
  }
  return prev.onEdit === next.onEdit;
}

export function editedFileTotals(files: ReadonlyArray<{ additions?: number; deletions?: number }>) {
  return files.reduce<{ additions: number; deletions: number }>(
    (acc, file) => ({
      additions: acc.additions + (file.additions ?? 0),
      deletions: acc.deletions + (file.deletions ?? 0),
    }),
    { additions: 0, deletions: 0 },
  );
}

/** How a tool result is shown: as an image, as a diff, or as text. */
export function toolResultKind(summary: string): "image" | "diff" | "text" {
  if (isImageBlock(summary)) return "image";
  return looksLikeRenderableDiff(summary) ? "diff" : "text";
}

/** A text result: the stored-elsewhere notice when it is one, else the text without agent bookkeeping, or nothing. */
export function toolResultText(text: string) {
  const external = parseExternalizedOutput(text);
  if (external) return { kind: "externalized" as const, ...external };
  const cleaned = stripAgentBookkeeping(text);
  return cleaned ? { kind: "text" as const, text: cleaned } : null;
}

/** What copying a message puts on the clipboard. */
export function messageCopyText(message: TranscriptMessage): string {
  const content = "content" in message ? (message.content as string) : "";
  return content ?? "";
}

/** Whether a transcript group view would render the same, so it need not render again. */
export function sameGroupViewProps<
  Props extends { group: unknown; onEdit?: unknown; density?: unknown; working?: unknown; steps?: unknown },
>(prev: Props, next: Props): boolean {
  return (
    prev.group === next.group &&
    prev.onEdit === next.onEdit &&
    prev.density === next.density &&
    prev.working === next.working &&
    prev.steps === next.steps
  );
}
