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

/** The store file the tasks were read from, when any of them names one. */
export function taskStorePathOf(tasks: ReadonlyArray<Pick<TaskRow, "taskStorePath">>) {
  return tasks.find((task) => task.taskStorePath)?.taskStorePath;
}

/** Who has a task and where it came from, in that order; either may be absent. */
export function taskMetaFacts(
  task: Pick<TaskRow, "assignedRole" | "category" | "source" | "kind">,
  wording: { persisted: string; live: string; task: string },
): string[] {
  const source =
    task.source === "workspace-record"
      ? task.kind || wording.persisted
      : task.source === "session-taskgraph"
        ? wording.live
        : task.source || wording.task;
  return [task.assignedRole || task.category, source].filter((fact): fact is string => Boolean(fact));
}

/** What is known about the process behind a task, in the order a task card lists it. */
export function taskShellFacts(
  task: Pick<TaskRow, "shellId" | "processStatus" | "processAttachment" | "canStop" | "canPollOutput">,
  wording: { stoppable: string; storedOutput: string },
): string[] {
  return [
    task.shellId,
    task.processStatus,
    task.processAttachment,
    task.canStop ? wording.stoppable : null,
    task.canPollOutput === false ? wording.storedOutput : null,
  ].filter((fact): fact is string => Boolean(fact));
}
