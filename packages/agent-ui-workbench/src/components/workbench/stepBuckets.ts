import type {
  ToolCall,
  TranscriptMessage,
  TranscriptStep,
  TranscriptStepKind,
} from "@rightkit/agent-ui-core/lib/types";
import type { TranscriptGroup } from "@rightkit/agent-ui-core/lib/transcriptGroups";

export type StepKind = "explore" | "edit" | "run" | "agent" | "other";

export type StepsByCall = ReadonlyMap<string, TranscriptStep>;

function engineKind(kind: TranscriptStepKind): StepKind {
  return kind === "read" || kind === "search" ? "explore" : kind;
}

export function formatStepDuration(ms: number): string | null {
  if (!Number.isFinite(ms) || ms <= 0) return null;
  const s = Math.round(ms / 1000);
  if (s < 1) return "<1s";
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${String(s % 60).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}
export type ToolResultMessage = Extract<TranscriptMessage, { $kind: "tool" }>;

const STEP_ORDER: StepKind[] = ["explore", "edit", "run", "agent", "other"];
const EDIT_TOOLS = new Set([
  "edit_file",
  "multi_edit",
  "write_file",
  "apply_patch",
  "notebook_edit",
  "undo_edit",
]);
const RUN_TOOLS = new Set(["shell", "powershell", "bash"]);
const EXPLORE_TOOL = /^(read|search|grep|glob|list|find|ls|view|lsp|code_search)/;
let hostExploreTools: readonly string[] = [];

/** Name prefixes of the host's own read-only tools, counted as exploration. Set once at startup. */
export function setHostExploreTools(prefixes: readonly string[]): void {
  hostExploreTools = prefixes.map((prefix) => prefix.toLowerCase());
}

function stepKind(name: string): StepKind {
  const n = name.trim().toLowerCase();
  if (EDIT_TOOLS.has(n)) return "edit";
  if (RUN_TOOLS.has(n)) return "run";
  if (EXPLORE_TOOL.test(n) || hostExploreTools.some((prefix) => n.startsWith(prefix))) return "explore";
  return "other";
}

function editedPath(argumentsJson: string): string | null {
  try {
    const parsed = JSON.parse(argumentsJson) as Record<string, unknown>;
    const candidate = parsed.filePath ?? parsed.path ?? parsed.file_path ?? parsed.notebook_path;
    return typeof candidate === "string" ? candidate : null;
  } catch {
    return null;
  }
}

export interface StepBucketData {
  kind: StepKind;
  calls: ToolCall[];
  results: ToolResultMessage[];
  /** Calls or results, whichever is larger. */
  count: number;
  failed: number;
  /** Distinct files the edit calls name; 0 for other kinds. */
  editedFiles: number;
  duration: string | null;
}

/** Sort a processing group's calls and results into buckets by kind, in a fixed order. */
export function bucketSteps(
  group: Extract<TranscriptGroup, { kind: "assistant:processing" }>,
  steps?: StepsByCall,
): StepBucketData[] {
  const kindByCall = new Map<string, StepKind>();
  const calls = new Map<StepKind, ToolCall[]>();
  const results = new Map<StepKind, ToolResultMessage[]>();
  for (const call of group.toolCalls) {
    const step = steps?.get(call.id);
    const kind = step ? engineKind(step.kind) : stepKind(call.name);
    kindByCall.set(call.id, kind);
    calls.set(kind, [...(calls.get(kind) ?? []), call]);
  }
  const resultCallIds: string[] = [];
  for (const result of group.toolResults) {
    const step = steps?.get(result.toolCallId);
    const kind = kindByCall.get(result.toolCallId) ?? (step ? engineKind(step.kind) : "other");
    results.set(kind, [...(results.get(kind) ?? []), result]);
    if (!kindByCall.has(result.toolCallId)) resultCallIds.push(result.toolCallId);
  }
  const buckets: StepBucketData[] = [];
  for (const kind of STEP_ORDER) {
    const bucketCalls = calls.get(kind) ?? [];
    const bucketResults = results.get(kind) ?? [];
    const count = Math.max(bucketCalls.length, bucketResults.length);
    if (count === 0) continue;
    const failed = bucketResults.filter((result) => result.isError).length;
    let totalMs = 0;
    for (const call of bucketCalls) totalMs += steps?.get(call.id)?.durationMs ?? 0;
    for (const result of bucketResults) {
      if (resultCallIds.includes(result.toolCallId))
        totalMs += steps?.get(result.toolCallId)?.durationMs ?? 0;
    }
    const editedFiles =
      kind === "edit"
        ? new Set(bucketCalls.map((call) => editedPath(call.argumentsJson) ?? call.id)).size
        : 0;
    buckets.push({
      kind,
      calls: bucketCalls,
      results: bucketResults,
      count,
      failed,
      editedFiles,
      duration: formatStepDuration(totalMs),
    });
  }
  return buckets;
}
