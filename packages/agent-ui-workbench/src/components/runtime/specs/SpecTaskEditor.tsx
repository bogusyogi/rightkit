import { EmptyState } from "@rightkit/react-shell/react";
import { canAddSpecTask, specOpPending } from "./derivations.js";
import type { SpecTaskEditorProps } from "./types.js";
import { presentSpecsLook, type SpecsLook } from "./specsLook.js";

export default function SpecTaskEditor({
  specId,
  taskDraft,
  pending,
  tasks,
  onTaskDraft,
  onAddTask,
  look,
}: SpecTaskEditorProps & { look?: Partial<SpecsLook> }) {
  const l = { ...presentSpecsLook, ...look };
  const taskPending = specOpPending(pending, "task", specId);
  return (
    <div className="min-w-0">
      <div className={l.taskHeading}>
        Tasks
      </div>
      <div className="border-b border-line px-5 py-3">
        <textarea
          aria-label="Task description"
          className={l.taskBody}
          placeholder="Task description"
          value={taskDraft.description}
          onChange={(event) => onTaskDraft({ description: event.target.value })}
        />
        <div className="mt-2 grid grid-cols-2 gap-2">
          <input
            aria-label="Requirement IDs"
            className={l.taskField}
            placeholder="Requirement IDs"
            value={taskDraft.requirementIds}
            onChange={(event) => onTaskDraft({ requirementIds: event.target.value })}
          />
          <input
            aria-label="Success criterion IDs"
            className={l.taskField}
            placeholder="Success criterion IDs"
            value={taskDraft.successCriterionIds}
            onChange={(event) => onTaskDraft({ successCriterionIds: event.target.value })}
          />
          <input
            aria-label="Evidence IDs"
            className={l.taskField}
            placeholder="Evidence IDs"
            value={taskDraft.evidenceIds}
            onChange={(event) => onTaskDraft({ evidenceIds: event.target.value })}
          />
          <input
            aria-label="Foundation phase"
            className={l.taskField}
            placeholder="Foundation phase"
            value={taskDraft.foundationPhase}
            onChange={(event) => onTaskDraft({ foundationPhase: event.target.value })}
          />
        </div>
        <button
          className="mt-2 inline-flex h-8 items-center rounded-md border border-line bg-raised px-3 text-[12px] font-semibold text-text disabled:cursor-not-allowed disabled:opacity-50"
          disabled={!canAddSpecTask(taskDraft, taskPending)}
          type="button"
          onClick={onAddTask}
        >
          {taskPending ? "Adding" : "Add task"}
        </button>
      </div>
      {tasks.length ? (
        <div className="flex flex-col divide-y divide-line">
          {tasks.map((task) => (
            <div className="px-5 py-3" key={task.id}>
              <div className="flex items-center gap-2">
                <code className={l.taskId}>
                  {task.id}
                </code>
                <strong className="min-w-0 flex-1 truncate text-[13px] text-text">
                  {task.description}
                </strong>
                <span className={l.taskStatus}>{task.status}</span>
              </div>
              <p className={l.taskDetail}>
                req {task.requirementIds.join(", ") || "none"} · evidence{" "}
                {task.evidenceIds.join(", ") || "none"}
              </p>
            </div>
          ))}
        </div>
      ) : (
        <EmptyState title="No tasks">{"Mapped tasks are required before spec analysis can prove requirement coverage."}</EmptyState>
      )}
    </div>
  );
}
