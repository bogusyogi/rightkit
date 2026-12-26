import type { TranscriptDensity } from "@rightkit/agent-ui-core/lib/types";
import { extractCommandExit, extractStdout, parseToolArguments } from "./transcriptParsing.js";

export const TOOL_OUTPUT_LIMIT = 2000;
export const TOOL_OUTPUT_PREVIEW_LIMIT = 320;

const SHOWN_ARGUMENTS: Record<TranscriptDensity, number> = { summary: 1, normal: 3, verbose: 5 };

/** The arguments a tool card has room for at a density, and how many are left out. */
export function previewToolArguments<T>(args: readonly T[], density: TranscriptDensity): { shown: T[]; hidden: number } {
  const shown = args.slice(0, SHOWN_ARGUMENTS[density]);
  return { shown, hidden: args.length - shown.length };
}

/** Cuts tool output to `limit` characters and reports whether anything was cut. */
export function truncateOutput(text: string, limit: number): { head: string; truncated: boolean } {
  return { head: text.slice(0, limit), truncated: text.length > limit };
}

/** The path a diff header shows, without the git `a/` or `b/` prefix. */
export function diffDisplayPath(filePath: string): string {
  return filePath.replace(/^(a|b)\//, "");
}

/** A tool call card's parts: its arguments, its output within the card's limits and its exit status. */
export function toolCallDisplay(argumentsJson: string | undefined, resultText: string | undefined) {
  const stdout = extractStdout(resultText ?? "");
  return {
    args: parseToolArguments(argumentsJson ?? ""),
    stdout,
    exit: extractCommandExit(resultText ?? ""),
    full: truncateOutput(stdout, TOOL_OUTPUT_LIMIT),
    preview: truncateOutput(stdout, TOOL_OUTPUT_PREVIEW_LIMIT),
  };
}

/** Reviewing edited files uses the files handler when there is one, else opens the review surface. */
export function editedFilesReviewHandler<Files>(
  onReviewFiles: ((files: Files) => void) | undefined,
  onOpenReview: (() => void) | undefined,
): ((files: Files) => void) | undefined {
  return onReviewFiles ?? (onOpenReview ? () => onOpenReview() : undefined);
}
