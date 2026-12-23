// Tasks view (Google Tasks): a prop-less, memoized component over
// models/tasks, which owns the handlers and the load-on-mount.
import { memo } from "react";
import { Icon } from "../icons.js";
import { Button, IconButton, SkeletonRows, Input, Select, Checkbox } from "@rightkit/react-shell/react";
import { useTasksModel } from "../models/tasks.js";
import { useViewLabels } from "./viewLabels.js";

function TasksViewInner() {
  const model = useTasksModel({ labels: useViewLabels() });
  const { form, lists, tasks } = model;

  return (
    <div className="ws-panel">
      <div className="ws-head">
        <h2>Tasks</h2>
        <div className="ws-inline-toggle" title="Include completed tasks">
          <Checkbox
            label="Show completed"
            checked={model.showCompleted}
            onChange={model.setShowCompleted}
          />
        </div>
        <Button variant="secondary" size="sm" onClick={model.toggleListManager}>
          Lists
        </Button>
        <Button
          variant="secondary"
          size="sm"
          onClick={model.toggleForm}
        >
          + New task
        </Button>
      </div>
      {model.listManagerOpen && (
        <div className="ws-form list-mgr">
          <div className="list-mgr-head">
            <span>Task lists</span>
            <Button variant="primary" size="sm" onClick={model.newList}>
              + New list
            </Button>
          </div>
          {lists.map((l) => (
            <div className="list-mgr-row" key={l.id}>
              <span className="ws-title">{l.title}</span>
              <Button variant="ghost" size="sm" onClick={l.clearCompleted}>
                Clear completed
              </Button>
              <Button variant="ghost" size="sm" onClick={l.rename}>
                Rename
              </Button>
              <Button variant="danger" size="sm" onClick={l.remove}>
                Delete
              </Button>
            </div>
          ))}
          {lists.length === 0 && <p className="hint">No lists yet.</p>}
        </div>
      )}
      {model.formOpen && (
        <div className="ws-form">
          <Input
            placeholder="Task title"
            value={form.title}
            onChange={(e) => form.setTitle(e.target.value)}
          />
          <textarea
            placeholder="Notes (optional)"
            value={form.notes}
            onChange={(e) => form.setNotes(e.target.value)}
          />
          <label className="ws-form-row">
            <span>Due</span>
            <Input type="date" value={form.due} onChange={(e) => form.setDue(e.target.value)} />
          </label>
          {form.showListChoice && (
            <Select
              label="Task list"
              value={form.listId}
              options={form.listOptions}
              onChange={form.setListId}
            />
          )}
          <div className="ws-form-foot">
            <Button variant="primary" onClick={form.submit}>
              Create
            </Button>
            <Button variant="ghost" size="sm" onClick={model.closeForm}>
              Cancel
            </Button>
          </div>
        </div>
      )}
      {model.busy ? (
        <SkeletonRows />
      ) : tasks.length === 0 ? (
        <p className="hint">No open tasks.</p>
      ) : (
        <div className="ws-list">
          {tasks.map((t) => (
            <div className="ws-row task-row" key={t.id}>
              <Checkbox
                label={<span className="sr-only">Complete</span>}
                checked={t.completed}
                onChange={t.toggle}
              />
              <span className={`ws-title ${t.completed ? "task-done" : ""}`}>
                {t.title}
              </span>
              <span className="ws-sub">
                {t.listTitle}
                {t.due ? ` · ${t.due}` : ""}
              </span>
              <IconButton label="Delete task" onClick={t.remove}>
                <Icon name="trash" size={14} />
              </IconButton>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

export const TasksView = memo(TasksViewInner);
