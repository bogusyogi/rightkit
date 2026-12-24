// The open thread's actions: per-folder buttons, labels and move pickers, mute, task, images and
// previous and next. The host draws them.
import { useAppStore } from "../store/index.js";
import { imagesShownFor } from "../lib/imageTrust.js";
import { useThreadView } from "../hooks/useThreadView.js";
import { computeListSource, userLabelsOf } from "../lib/mail.js";
import { actionScope, getReaderActions, isDangerAction, isDraftThread, type ThreadAction } from "../lib/folderActions.js";
import { deleteDrafts, bulkAction } from "../lib/ipc.js";
import { clickTrace } from "../lib/telemetry.js";

export function useReaderToolbar() {
  const navTo = useAppStore((s) => s.navTo);
  const actOnOpen = useAppStore((s) => s.actOnOpen);
  const threads = useAppStore((s) => s.threads);
  const results = useAppStore((s) => s.results);
  const query = useAppStore((s) => s.query);
  const unreadOnly = useAppStore((s) => s.unreadOnly);
  const sortMode = useAppStore((s) => s.sortMode);
  const labels = useAppStore((s) => s.labels);
  const openLabels = useAppStore((s) => s.openLabels);
  const openThread = useAppStore((s) => s.openThread);
  const labelPickerOpen = useAppStore((s) => s.labelPickerOpen);
  const setLabelPickerOpen = useAppStore((s) => s.setLabelPickerOpen);
  const movePickerOpen = useAppStore((s) => s.movePickerOpen);
  const setMovePickerOpen = useAppStore((s) => s.setMovePickerOpen);
  const moveFilter = useAppStore((s) => s.moveFilter);
  const setMoveFilter = useAppStore((s) => s.setMoveFilter);
  // The button reads as the newest received message does; pressing it chooses for the whole conversation.
  const showImages = useAppStore((s) =>
    imagesShownFor(s, [...s.threadMsgs].reverse().find((m) => !m.draft)?.from_addr ?? ""),
  );
  const setShowImages = useAppStore((s) => s.setShowImages);
  const setOpenThread = useAppStore((s) => s.setOpenThread);
  const folder = useAppStore((s) => s.folder);
  const searchHere = useAppStore((s) => s.searchHere);
  const activeLabel = useAppStore((s) => s.activeLabel);
  const run = useAppStore((s) => s.run);
  const { muteOpen, unmuteOpen, addThreadToTask, toggleThreadLabel, moveToLabel, toggleImportant, unsnoozeOpen } =
    useThreadView();

  function bulk(action: "untrash" | "unspam" | "unarchive") {
    run("bulk_action", () =>
      bulkAction([{ account_id: openThread!.account_id, thread_id: openThread!.thread_id }], action),
    );
  }

  function perform(a: ThreadAction) {
    if (!openThread) return;
    switch (a) {
      case "delete_drafts":
        // Only when the open thread carries DRAFT: a stale button on another thread must not call
        // the drafts delete.
        if (!isDraftThread(openLabels)) return;
        run("delete_drafts", () =>
          deleteDrafts([{ account_id: openThread!.account_id, thread_id: openThread!.thread_id }]),
        );
        return;
      case "trash":
        actOnOpen("trash");
        return;
      case "untrash":
      case "unspam":
      case "unarchive":
        bulk(a);
        return;
      case "unsnooze":
        unsnoozeOpen();
        return;
      case "archive":
        actOnOpen("archive");
        return;
      case "spam":
        actOnOpen("spam");
        return;
      case "mark_unread":
        actOnOpen("unread");
        return;
      case "mute":
        if (openLabels.includes("MUTED")) unmuteOpen();
        else muteOpen();
        return;
      case "important":
        toggleImportant();
        return;
      default:
        // Other actions have their own paths outside the toolbar.
        break;
    }
  }

  const userLabels = userLabelsOf(labels);
  const listSource = computeListSource(threads, results, query, unreadOnly, sortMode);
  const openIndex = openThread
    ? listSource.findIndex((t) => t.account_id === openThread.account_id && t.thread_id === openThread.thread_id)
    : -1;
  const muted = openLabels.includes("MUTED");

  return {
    back: () => setOpenThread(null),
    /** The buttons for this folder, in order. Mute is not among them: it is `mute`, in every folder. */
    actions: getReaderActions(actionScope(folder, query, searchHere, activeLabel))
      .filter((id) => id !== "mute")
      .map((id) => ({
        id,
        danger: isDangerAction(id),
        pressed: id === "important" ? openLabels.includes("IMPORTANT") : undefined,
        run() {
          clickTrace(`reader.${id}`, { surface: "reader", folder, slot: id });
          perform(id);
        },
      })),
    images: { on: showImages, toggle: () => setShowImages(!showImages) },
    mute: {
      muted,
      toggle() {
        clickTrace("reader.mute", { surface: "reader", folder, slot: "mute" });
        perform("mute");
      },
    },
    addTask: addThreadToTask,
    /** Null when the account has no labels of its own. */
    labelPicker:
      userLabels.length > 0
        ? {
            open: labelPickerOpen,
            toggle: () => setLabelPickerOpen((o) => !o),
            close: () => setLabelPickerOpen(false),
            items: userLabels.map((l) => ({
              id: l.id,
              name: l.name,
              checked: openLabels.includes(l.id),
              toggle: () => toggleThreadLabel(l.id),
            })),
          }
        : null,
    movePicker:
      userLabels.length > 0
        ? {
            open: movePickerOpen,
            toggle: () => setMovePickerOpen((o) => !o),
            close: () => setMovePickerOpen(false),
            filter: moveFilter,
            setFilter: setMoveFilter,
            items: userLabels
              .filter((l) => l.name.toLowerCase().includes(moveFilter.toLowerCase()))
              .map((l) => ({ id: l.id, name: l.name, run: () => moveToLabel(l.id) })),
          }
        : null,
    /** Null when the open thread is not in the current list. */
    position: openIndex >= 0 ? { index: openIndex + 1, total: listSource.length } : null,
    previous: { disabled: openIndex <= 0, run: () => navTo(-1) },
    next: { disabled: openIndex < 0 || openIndex >= listSource.length - 1, run: () => navTo(1) },
  };
}
