// Tasks' contextual sidebar (interim): the task-list picker. The task items +
// add/complete live in TasksView; this nav just switches the active list via the
// shared host state.
import { NavList } from "@rightkit/react-shell/react";
import { Icon } from "../../icons.js";
import { useTasksNavModel } from "../../models/tasks.js";

export function TasksNav() {
  const nav = useTasksNavModel();

  return (
    <div className="appnav">
      <div className="labels-head"><span>Lists</span></div>
      {nav.lists.length === 0 ? (
        <p className="hint nav-hint">No task lists yet.</p>
      ) : (
        <NavList
          label="Task lists"
          groups={[
            {
              items: nav.lists.map((l) => ({
                id: l.id,
                label: l.label,
                ariaLabel: l.label,
                icon: <Icon name="check" size={17} className="f-ic" />,
              })),
            },
          ]}
          activeId={nav.activeId}
          onNavigate={nav.select}
          itemProps={(_item, { active }) => ({ className: `nav-shelf${active ? " active" : ""}` })}
        />
      )}
    </div>
  );
}
