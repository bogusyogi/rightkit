// The mail sidebar over the generic sidebar model: folders and their counts, preset views, saved
// searches, the label tree with drag and drop, and which app's navigation belongs here.
import type { MouseEvent } from "react";
import { useAppStore, APP_OF } from "../store/index.js";
import type { ThreadRef } from "../lib/ipc.js";
import { FOLDERS, userLabelsOf, unreadFor, type Folder } from "../lib/mail.js";
import { setPref } from "../lib/preferences.js";
import { mailHost, mailLabels } from "../lib/host.js";
import { useLabelActions } from "../hooks/useLabelActions.js";
import { buildLabelTree, selectSidebarFolder, sidebarViewQueries, useSidebarModel } from "../views/useSidebarModel.js";
import { applyMailView } from "./mailActions.js";

export interface MailSidebarOptions {
  unreadFor?: (accountId: string) => number;
  applyView?: (query: string) => void;
  createLabelUi?: () => void;
  dropThreadOnLabel?: (ref: ThreadRef, labelId: string, labelName: string) => void;
  openLabel?: (id: string) => void;
}

export function useMailSidebar(options: MailSidebarOptions = {}) {
  const accounts = useAppStore((s) => s.accounts);
  const activeAccount = useAppStore((s) => s.activeAccount);
  const activeLabel = useAppStore((s) => s.activeLabel);
  const collapsedLabels = useAppStore((s) => s.collapsedLabels);
  const setCollapsedLabels = useAppStore((s) => s.setCollapsedLabels);
  const counts = useAppStore((s) => s.counts);
  const draftCount = useAppStore((s) => s.draftCount);
  const folder = useAppStore((s) => s.folder);
  const hiddenLabels = useAppStore((s) => s.hiddenLabels);
  const labelColors = useAppStore((s) => s.labelColors);
  const labels = useAppStore((s) => s.labels);
  const savedSearches = useAppStore((s) => s.savedSearches);
  const setSavedSearches = useAppStore((s) => s.setSavedSearches);
  const setActiveLabel = useAppStore((s) => s.setActiveLabel);
  const setCategory = useAppStore((s) => s.setCategory);
  const setCtx = useAppStore((s) => s.setCtx);
  const setFolder = useAppStore((s) => s.setFolder);
  const setOpenThread = useAppStore((s) => s.setOpenThread);
  const setQuery = useAppStore((s) => s.setQuery);
  const setErr = useAppStore((s) => s.setErr);
  const setView = useAppStore((s) => s.setView);
  const view = useAppStore((s) => s.view);
  const own = useLabelActions();
  const apply = options.applyView ?? applyMailView;
  const openLabel = options.openLabel ?? own.openLabel;
  const accountUnread = options.unreadFor ?? ((id: string) => unreadFor(counts, id));

  // User labels, minus hidden, sorted so children sit under parents.
  const { visibleLabels, parentNames, treeLabels } = buildLabelTree(userLabelsOf(labels), hiddenLabels, collapsedLabels);
  const { dropLabelId, toggleLabelCollapsed, removeSavedSearch, labelDropHandlers, openFolderItem } = useSidebarModel({
    setCollapsedLabels, setSavedSearches,
    persistCollapsedLabels: (value) => setPref("collapsedLabels", value),
    persistSavedSearches: (value) => setPref("savedSearches", value),
    transferType: mailHost().threadDragType,
    onDrop: options.dropThreadOnLabel ?? own.dropThreadOnLabel,
    onInvalidDrop: () => setErr(mailLabels().dragUnreadable),
    onSelectFolder: (id: string) => selectSidebarFolder(id as Folder, {
      setFolder, setActiveLabel, setCategory, setView, setOpenThread, setQuery,
    }),
  });

  const viewQueries = sidebarViewQueries();
  const inMailboxView = view === "inbox" && !activeLabel;
  return {
    /** Whose navigation belongs here: "mail", "drive", "calendar", "contacts", "tasks" or "settings". */
    app: APP_OF[view],
    /** Compose needs a connected account. */
    canCompose: accounts.length > 0,
    /** The active mailbox row: "all", a folder key, or "" when none is shown. */
    activeMailboxId: !inMailboxView ? "" : folder === "all" ? "all" : (FOLDERS.find((f) => f.key === folder)?.key ?? ""),
    /** The active label row's id, or "" when no label is shown. */
    activeLabelId: treeLabels.find((l) => view === "inbox" && activeLabel === l.id)?.id ?? "",
    allInboxes: {
      id: "all" as const,
      unread: counts.total,
      active: inMailboxView && folder === "all",
      open: () => openFolderItem("all"),
    },
    folders: FOLDERS.map((f) => ({
      id: f.key,
      /** Unread on the inbox, the count on drafts, 0 elsewhere. */
      count:
        f.key === "inbox" && activeAccount ? accountUnread(activeAccount) : f.key === "drafts" ? draftCount : 0,
      active: inMailboxView && folder === f.key,
      open: () => openFolderItem(f.key),
    })),
    /** Preset searches; none until an account is connected. */
    views: accounts.length > 0
      ? (["unread", "attachments", "today"] as const).map((id) => ({
          id: id as "unread" | "attachments" | "today",
          open: () => apply(viewQueries[id]),
        }))
      : [],
    savedSearches: savedSearches.map((s) => ({
      name: s.name,
      query: s.query,
      open: () => apply(s.query),
      remove: () => removeSavedSearch(s.query),
    })),
    /** True when there is a label section, even if every row in it is collapsed. */
    hasLabels: visibleLabels.length > 0,
    createLabel: options.createLabelUi ?? own.createLabelUi,
    openLabel,
    labels: treeLabels.map((l) => {
      const name = l.name.split("/").pop() || l.name;
      return {
        id: l.id,
        /** The last path part. */
        name,
        path: l.name,
        depth: l.name.split("/").length - 1,
        /** The label's own colour or the one the user picked. */
        color: l.color ?? labelColors[l.id],
        unread: l.unread,
        hasChildren: parentNames.has(l.name),
        collapsed: collapsedLabels.has(l.name),
        active: view === "inbox" && activeLabel === l.id,
        dropTarget: dropLabelId === l.id,
        open: () => openLabel(l.id),
        toggleCollapsed: () => toggleLabelCollapsed(l.name),
        /** Drag handlers for the row's button, so a thread can be dropped on the label. */
        dropProps: labelDropHandlers(l.id, name),
        openContextMenu(e: MouseEvent) {
          e.preventDefault();
          e.stopPropagation();
          setCtx({ x: e.clientX, y: e.clientY, kind: "label", labelId: l.id });
        },
      };
    }),
  };
}
