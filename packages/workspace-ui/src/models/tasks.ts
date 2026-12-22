// Tasks behaviour: the task list with its new-task form and list manager, and the sidebar's list picker.
import { useEffect } from "react";
import type { TaskItem, TaskListInfo } from "../client.js";
import { useWorkspaceClient, useWorkspaceHost, useWorkspaceState } from "../host.js";
import { latestFor } from "../lib/latest.js";
import { useWorkspaceLabels, type WorkspaceModelOptions } from "./labels.js";

/** The task list. Call it once per list; it loads on mount and on account change. */
export function useTasksModel(o: WorkspaceModelOptions = {}) {
  const labels = useWorkspaceLabels(o.labels);
  const { listTasks, listTaskLists, createTaskList, renameTaskList, deleteTaskList, clearCompletedTasks, setTaskStatus, createTaskIn, deleteTask } = useWorkspaceClient();
  const showDialog = useWorkspaceHost().dialog;
  const activeAccount = useWorkspaceState((s) => s.activeAccount);
  const setErr = useWorkspaceHost().reportError;
  const showUndo = useWorkspaceHost().notify;
  const gtasks = useWorkspaceState((s) => s.gtasks);
  const setGtasks = useWorkspaceState((s) => s.setGtasks);
  const taskLists = useWorkspaceState((s) => s.taskLists);
  const setTaskLists = useWorkspaceState((s) => s.setTaskLists);
  const taskListId = useWorkspaceState((s) => s.taskListId);
  const setTaskListId = useWorkspaceState((s) => s.setTaskListId);
  const taskDue = useWorkspaceState((s) => s.taskDue);
  const setTaskDue = useWorkspaceState((s) => s.setTaskDue);
  const showCompletedTasks = useWorkspaceState((s) => s.showCompletedTasks);
  const setShowCompletedTasks = useWorkspaceState((s) => s.setShowCompletedTasks);
  const listMgrOpen = useWorkspaceState((s) => s.listMgrOpen);
  const setListMgrOpen = useWorkspaceState((s) => s.setListMgrOpen);
  const taskFormOpen = useWorkspaceState((s) => s.taskFormOpen);
  const setTaskFormOpen = useWorkspaceState((s) => s.setTaskFormOpen);
  const taskCreate = useWorkspaceState((s) => s.taskCreate);
  const setTaskCreate = useWorkspaceState((s) => s.setTaskCreate);
  const tasksBusy = useWorkspaceState((s) => s.tasksBusy);
  const setTasksBusy = useWorkspaceState((s) => s.setTasksBusy);

  const store = useWorkspaceHost().useState;
  const taskLoads = latestFor(store, "tasks");
  const listLoads = latestFor(store, "taskLists");
  const busyLoads = latestFor(store, "tasksBusy");

  async function loadTasks(account: string, showCompleted?: boolean) {
    const isLatest = taskLoads.take();
    try {
      const tasks = await taskLoads.wait(listTasks(account, showCompleted));
      if (isLatest()) setGtasks(tasks);
    } catch (e) {
      if (isLatest()) setErr(String(e));
    }
  }
  async function loadLists(account: string) {
    const isLatest = listLoads.take();
    const lists = await listTaskLists(account);
    if (isLatest()) setTaskLists(lists);
  }
  async function reloadTasks(showCompleted = showCompletedTasks) {
    if (!activeAccount) return;
    taskLoads.again = () => loadTasks(activeAccount, showCompleted);
    await taskLoads.again();
  }
  // After a change these read the account on screen now, which may no longer be this render's.
  async function reloadTasksAfterChange() {
    await taskLoads.again?.();
  }
  async function reloadListsAfterChange() {
    await listLoads.again?.();
  }
  /** Create / rename / delete task lists (the list manager). */
  async function newList() {
    if (!activeAccount) return;
    const title = await showDialog({ kind: "prompt", message: labels.taskNewListPrompt });
    if (!title || !title.trim()) return;
    try {
      await createTaskList(activeAccount, title.trim());
      await reloadListsAfterChange();
      showUndo(labels.taskListCreated);
    } catch (e) {
      setErr(String(e));
    }
  }
  async function renameList(l: TaskListInfo) {
    if (!activeAccount) return;
    const title = await showDialog({ kind: "prompt", message: labels.taskRenameListPrompt, initial: l.title });
    if (!title || !title.trim() || title.trim() === l.title) return;
    try {
      await renameTaskList(activeAccount, l.id, title.trim());
      await reloadListsAfterChange();
      reloadTasksAfterChange();
    } catch (e) {
      setErr(String(e));
    }
  }
  async function deleteList(l: TaskListInfo) {
    if (!activeAccount) return;
    if ((await showDialog({ kind: "confirm", message: labels.taskConfirmDeleteList(l.title) })) !== "ok")
      return;
    try {
      await deleteTaskList(activeAccount, l.id);
      await reloadListsAfterChange();
      reloadTasksAfterChange();
      showUndo(labels.taskListDeleted);
    } catch (e) {
      setErr(String(e));
    }
  }
  async function clearCompleted(l: TaskListInfo) {
    if (!activeAccount) return;
    try {
      await clearCompletedTasks(activeAccount, l.id);
      reloadTasksAfterChange();
      showUndo(labels.taskClearedCompleted(l.title));
    } catch (e) {
      setErr(String(e));
    }
  }
  function toggle(t: TaskItem) {
    if (!activeAccount) return;
    const done = t.status === "completed";
    setGtasks((prev) =>
      prev.map((x) => (x.id === t.id ? { ...x, status: done ? "needsAction" : "completed" } : x))
    );
    const settled = taskLoads.edit(activeAccount);
    setTaskStatus(activeAccount, t.list_id, t.id, !done)
      .catch((e) => setErr(String(e)))
      .finally(settled);
  }
  function remove(t: TaskItem) {
    if (!activeAccount) return;
    deleteTask(activeAccount, t.list_id, t.id)
      .then(() => {
        setGtasks((prev) => prev.filter((x) => x.id !== t.id));
        // The server already has the change, so a superseded load repeats at once.
        taskLoads.edit(activeAccount)();
      })
      .catch((e) => setErr(String(e)));
  }
  async function submit() {
    if (!activeAccount || !taskCreate.title.trim()) {
      setErr(labels.taskNeedsTitle);
      return;
    }
    const list = taskListId || taskLists[0]?.id || "@default";
    const due = taskDue ? new Date(taskDue).toISOString() : "";
    try {
      await createTaskIn(activeAccount, list, taskCreate.title, taskCreate.notes, due);
      setTaskFormOpen(false);
      setTaskCreate({ title: "", notes: "" });
      setTaskDue("");
      await reloadTasksAfterChange();
    } catch (e) {
      setErr(String(e));
    }
  }

  // Load lists + tasks on mount / account change.
  useEffect(() => {
    setTaskFormOpen(false);
    if (taskLoads.switched(activeAccount)) {
      setGtasks([]);
      setTaskLists([]);
      setTaskListId("");
    }
    const ownsBusy = busyLoads.take();
    if (!activeAccount) {
      taskLoads.take();
      listLoads.take();
      taskLoads.again = undefined;
      listLoads.again = undefined;
      setTasksBusy(false);
      return;
    }
    setTasksBusy(true);
    listLoads.again = () => loadLists(activeAccount);
    loadLists(activeAccount).catch(() => {});
    taskLoads.again = () => loadTasks(activeAccount, showCompletedTasks);
    loadTasks(activeAccount).finally(() => {
      if (ownsBusy()) setTasksBusy(false);
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- setTaskFormOpen/setTasksBusy/setGtasks/setErr are store setters with unstable identity; tracking them would reload task lists on every render instead of only on account change.
  }, [activeAccount]);

  return {
    activeAccount,
    busy: tasksBusy,
    tasks: gtasks.map((task) => ({
      id: task.id,
      task,
      title: task.title || labels.taskUntitled,
      completed: task.status === "completed",
      listTitle: task.list_title,
      due: task.due ? labels.taskDue(task.due.slice(0, 10)) : "",
      toggle: () => toggle(task),
      remove: () => remove(task),
    })),
    showCompleted: showCompletedTasks,
    setShowCompleted: (on: boolean) => {
      setShowCompletedTasks(on);
      reloadTasks(on);
    },
    lists: taskLists.map((list) => ({
      id: list.id,
      title: list.title,
      clearCompleted: () => clearCompleted(list),
      rename: () => renameList(list),
      remove: () => deleteList(list),
    })),
    listManagerOpen: listMgrOpen,
    toggleListManager: () => setListMgrOpen((open) => !open),
    newList,
    formOpen: taskFormOpen,
    /** Opens an empty new-task form, or closes it. */
    toggleForm: () => {
      setTaskCreate({ title: "", notes: "" });
      setTaskDue("");
      setTaskFormOpen((open) => !open);
    },
    closeForm: () => setTaskFormOpen(false),
    form: {
      title: taskCreate.title,
      setTitle: (title: string) => setTaskCreate({ ...taskCreate, title }),
      notes: taskCreate.notes,
      setNotes: (notes: string) => setTaskCreate({ ...taskCreate, notes }),
      due: taskDue,
      setDue: setTaskDue,
      /** A list choice only matters with more than one list. */
      showListChoice: taskLists.length > 1,
      listId: taskListId || taskLists[0]?.id || "",
      listOptions: taskLists.map((l) => ({ value: l.id, label: l.title })),
      setListId: setTaskListId,
      submit,
    },
  };
}

/** The sidebar's task-list picker. */
export function useTasksNavModel() {
  const taskLists = useWorkspaceState((s) => s.taskLists);
  const taskListId = useWorkspaceState((s) => s.taskListId);
  const setTaskListId = useWorkspaceState((s) => s.setTaskListId);
  return {
    lists: taskLists.map((l) => ({ id: l.id, label: l.title })),
    activeId: taskListId ?? "",
    select: setTaskListId,
  };
}
