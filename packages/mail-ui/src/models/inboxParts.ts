// The parts of the inbox screen as plain functions of their inputs: toolbar, category tabs, empty
// state, folder banner. useInboxModel composes them; a host that keeps its own state may call them.
import { setPref } from "../lib/preferences.js";
import { syncAll, deleteDrafts, addAccount } from "../lib/ipc.js";
import { type ActionScope, type ThreadAction, getListToolbarActions, invokeAction, isDangerAction, parseSnoozeTime, SNOOZE_PRESETS } from "../lib/folderActions.js";
import { snoozeProblem } from "./useBulkLabels.js";
import { CATEGORY_TABS, type Folder } from "../lib/mail.js";
import type { BulkAction } from "../store/types.js";
import { clickTrace } from "../lib/telemetry.js";

type SelectedRef = { account_id: string; thread_id: string };

export const INBOX_SEARCH_OPERATORS = ["has:attachment", "is:unread", "is:starred"] as const;

export interface InboxToolbarInput {
  activeScopeTotal: number;
  allSelected: boolean;
  busy: string | null;
  folder: string;
  /** Whose actions fit the rows, when that is not the folder (a search). */
  actionScope?: ActionScope;
  listSnoozeOpen: boolean;
  runRelabel: (done: string, groups: { refs: SelectedRef[]; add: string[]; remove: string[] }[]) => void;
  /** Every selected thread is already marked important. */
  selectedImportant: boolean;
  setListSnoozeOpen: (open: boolean) => void;
  snoozeRows: (refs: SelectedRef[], untilMs: number) => void;
  listLength: number;
  loadOlderMessages: () => void;
  loadingOlder: boolean;
  noMoreOlder: boolean;
  pageEnd: number;
  run: (key: string, fn: () => Promise<unknown>) => void;
  runBulk: (action: BulkAction, refs: SelectedRef[]) => void;
  selectedRefs: SelectedRef[];
  selectedSize: number;
  setSelected: (selected: Set<string>) => void;
  setSortMode: (mode: "newest" | "oldest") => void;
  setUnreadOnly: (updater: (value: boolean) => boolean) => void;
  someSelected: boolean;
  sortMode: "newest" | "oldest";
  /** Present while searching: the list may then be ordered by relevance. */
  searchOrder?: { newest: boolean; setNewest: (newest: boolean) => void };
  toggleSelectAll: () => void;
  /** More rows match than `activeScopeTotal` says. */
  totalMore?: boolean;
  unreadOnly: boolean;
  unsnoozeRows: (refs: SelectedRef[]) => void;
}

const OWN_ACTIONS: ThreadAction[] = ["delete_drafts", "untrash", "unspam", "unsnooze", "unarchive"];

export function inboxToolbarModel(i: InboxToolbarInput) {
  const { folder, selectedRefs } = i;
  const f = i.actionScope ?? (folder as Folder);

  function perform(a: ThreadAction) {
    const route = invokeAction(a, selectedRefs);
    if (!OWN_ACTIONS.includes(a) && route.kind !== "bulk") return;
    clickTrace(`toolbar.${a}`, { surface: "list", folder, slot: a, selected: selectedRefs.length });
    if (a === "delete_drafts") i.run("delete_drafts", () => deleteDrafts(selectedRefs));
    else if (a === "untrash" || a === "unspam" || a === "unarchive") i.runBulk(a, selectedRefs);
    else if (a === "unsnooze") {
      // Snoozed threads need the dedicated unsnooze call, not a label change: the snooze record
      // is in the snoozes table.
      i.unsnoozeRows(selectedRefs);
    } else if (route.kind === "bulk") i.runBulk(route.action as BulkAction, selectedRefs);
  }

  const canLabel = i.someSelected && !["drafts", "trash", "spam", "snoozed"].includes(f);

  return {
    /** The buttons for this folder, in order; none without a selection. */
    actions: !i.someSelected
      ? []
      : getListToolbarActions(f)
          .filter((a) => OWN_ACTIONS.includes(a) || invokeAction(a, selectedRefs).kind === "bulk")
          .map((id) => ({ id, danger: isDangerAction(id), run: () => perform(id) })),
    /** Label and Move apply here; the host offers them with useBulkLabels. */
    canLabel,
    /** The rows Label and Move act on; none where they do not apply. Pass this to useBulkLabels. */
    labelRefs: canLabel ? selectedRefs : [],
    /** Null where marking does not apply. */
    important:
      i.someSelected && !["drafts", "trash", "spam", "snoozed"].includes(f)
        ? {
            all: i.selectedImportant,
            run() {
              clickTrace("toolbar.important", { surface: "list", folder, selected: selectedRefs.length });
              const all = i.selectedImportant;
              i.runRelabel(all ? "notImportant" : "important", [
                { refs: selectedRefs, add: all ? [] : ["IMPORTANT"], remove: all ? ["IMPORTANT"] : [] },
              ]);
            },
          }
        : null,
    /** Null where snoozing does not apply. */
    snooze:
      i.someSelected && getListToolbarActions(f).includes("snooze")
        ? {
            presets: SNOOZE_PRESETS.map((p) => ({
              preset: p.preset,
              run: () => i.snoozeRows(selectedRefs, p.at()),
            })),
            pickerOpen: i.listSnoozeOpen,
            openPicker: () => i.setListSnoozeOpen(true),
            closePicker: () => i.setListSnoozeOpen(false),
            at: (untilMs: number) => i.snoozeRows(selectedRefs, untilMs),
            /** Parse a picked date-time and snooze the selection, or pass why it cannot be used to `report`. */
            submitPicker(value: string, report: (message: string) => void) {
              const time = parseSnoozeTime(value);
              if ("problem" in time) report(snoozeProblem(time.problem));
              else i.snoozeRows(selectedRefs, time.at);
            },
          }
        : null,
    selection: {
      all: i.allSelected,
      some: i.someSelected,
      partial: i.someSelected && !i.allSelected,
      count: i.selectedSize,
      toggleAll() {
        clickTrace("toolbar.selectAll", { surface: "list", folder, on: !i.allSelected });
        i.toggleSelectAll();
      },
      clear() {
        clickTrace("toolbar.clearSelection", { surface: "list", folder });
        i.setSelected(new Set());
      },
    },
    refresh: {
      disabled: !!i.busy,
      run() {
        clickTrace("toolbar.refresh", { surface: "list", folder });
        i.run("sync", syncAll);
      },
    },
    unreadOnly: i.unreadOnly,
    toggleUnreadOnly: () => i.setUnreadOnly((v) => !v),
    sort: {
      value: i.searchOrder && !i.searchOrder.newest && i.sortMode === "newest" ? ("relevance" as const) : i.sortMode,
      /** Offer "relevance" among the choices. */
      ranked: !!i.searchOrder,
      /** The choices in order; "relevance" only while ranked. The host words them. */
      options: [...(i.searchOrder ? (["relevance"] as const) : []), "newest" as const, "oldest" as const],
      set(v: "relevance" | "newest" | "oldest") {
        if (v !== "oldest") i.searchOrder?.setNewest(v === "newest");
        const mode = v === "oldest" ? "oldest" : "newest";
        i.setSortMode(mode);
        setPref("sort", mode);
      },
    },
    page: {
      from: i.listLength ? 1 : 0,
      to: i.pageEnd,
      total: i.activeScopeTotal,
      more: !!i.totalMore,
      /** "from-to" of the rows on screen, or "0" when none are. */
      range: i.listLength ? `1-${i.pageEnd}` : "0",
    },
    older: { disabled: i.loadingOlder || i.noMoreOlder, load: i.loadOlderMessages },
  };
}

export function inboxCategoryTabs({
  category,
  labelById,
  setCategory,
  setOpenThread,
}: {
  category: string | null;
  labelById: Map<string, { unread?: number; total?: number }>;
  setCategory: (category: string) => void;
  setOpenThread: (threadId: null) => void;
}) {
  // Gmail leaves Forums off unless there is forum mail.
  return CATEGORY_TABS.filter(
    (tab) => tab.key !== "CATEGORY_FORUMS" || category === tab.key || (labelById.get(tab.key)?.total ?? 0) > 0,
  ).map((tab) => ({
    key: tab.key,
    name: tab.name,
    unread: labelById.get(tab.key)?.unread ?? 0,
    active: category === tab.key,
    select() {
      setCategory(tab.key);
      setOpenThread(null);
    },
  }));
}

export interface InboxEmptyStateInput {
  accountsLength: number;
  busy: string | null;
  credsSet: boolean;
  folder: string;
  query: string;
  run: (key: string, fn: () => Promise<unknown>) => void;
  setUnreadOnly: (value: boolean) => void;
  setView: (view: "settings") => void;
  threadsLength: number;
  unreadOnly: boolean;
}

export type InboxEmptyKind =
  | "no-results"
  | "no-unread"
  | "no-account"
  | "no-mail"
  | "needs-credentials"
  | "folder-empty";

export function inboxEmptyState(i: InboxEmptyStateInput) {
  const query = i.query.trim();
  const inbox = i.folder === "all" || i.folder === "inbox";
  // The unread list is filtered in the store query, so it is empty when nothing is unread.
  const filtered = i.unreadOnly && (i.accountsLength > 0 || i.threadsLength > 0);
  const kind: InboxEmptyKind = query
    ? "no-results"
    : filtered
      ? "no-unread"
      : !inbox
        ? "folder-empty"
        : !i.credsSet
          ? "needs-credentials"
          : i.accountsLength === 0
            ? "no-account"
            : "no-mail";
  const id =
    filtered && !query
      ? ("show-all" as const)
      : query || !inbox
        ? null
        : !i.credsSet
          ? ("open-settings" as const)
          : i.accountsLength === 0
            ? ("connect" as const)
            : ("sync" as const);
  const runs = id === "connect" || id === "sync";
  return {
    kind,
    query,
    folder: i.folder as Folder,
    action: id && {
      id,
      disabled: runs && !!i.busy,
      /** This action is the one running. */
      busy: runs && i.busy === id,
      run() {
        if (id === "show-all") i.setUnreadOnly(false);
        else if (id === "open-settings") i.setView("settings");
        else if (id === "connect") i.run("connect", addAccount);
        else i.run("sync", syncAll);
      },
    },
  };
}

/** How long Gmail keeps a message in Trash or Spam before it deletes it. */
const TRASH_AND_SPAM_DAYS = 30;

/** The notice over Trash and Spam. */
export function inboxFolderBanner({ folder }: { folder: string }) {
  if (folder !== "trash" && folder !== "spam") return null;
  return { folder: folder as "trash" | "spam", retentionDays: TRASH_AND_SPAM_DAYS };
}
