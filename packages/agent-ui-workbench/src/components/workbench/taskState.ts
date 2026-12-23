import type { TaskRow } from "@rightkit/agent-ui-core/lib/types";

export interface TasksPaneProps {
  tasks: TaskRow[];
}

export type TaskStateKind = "open" | "active" | "blocked" | "done" | "failed" | "unknown";

const KINDS: Record<string, TaskStateKind> = {
  open: "open",
  Open: "open",
  split: "open",
  Split: "open",
  "0": "open",
  inProgress: "active",
  InProgress: "active",
  "1": "active",
  blocked: "blocked",
  Blocked: "blocked",
  escalated: "blocked",
  Escalated: "blocked",
  "2": "blocked",
  done: "done",
  Done: "done",
  merged: "done",
  Merged: "done",
  "3": "done",
  failed: "failed",
  Failed: "failed",
  "4": "failed",
};

/** The engine reports a task state by name or by number. */
export function taskStateKind(state: unknown): TaskStateKind {
  const key = String(state);
  return Object.hasOwn(KINDS, key) ? (KINDS[key] ?? "unknown") : "unknown";
}

export function countTasks(tasks: ReadonlyArray<{ state: unknown }>) {
  const counts = { open: 0, active: 0, blocked: 0, done: 0, failed: 0, unknown: 0 };
  for (const task of tasks) counts[taskStateKind(task.state)] += 1;
  return counts;
}
