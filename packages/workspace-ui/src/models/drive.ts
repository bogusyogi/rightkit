// Drive behaviour. `useDriveActions` is the part the file grid and the sidebar share through the host state;
// `useDriveModel` is the grid (loading, move and share pickers); `useDriveNavModel` is the sidebar.
import { useEffect, useState } from "react";
import type { DriveFile, DrivePermission, DriveShelf } from "../client.js";
import { useWorkspaceClient, useWorkspaceHost, useWorkspaceState } from "../host.js";
import { FOLDER_MIME, driveFileActions, driveLinkHtml, drivePreviewMeta, driveStorage } from "../lib/driveFiles.js";
import { isSubmitKey, type SubmitKeyEvent } from "../lib/keys.js";
import { createLatest, latestFor } from "../lib/latest.js";
import { useWorkspaceLabels, type DriveLabels, type WorkspaceModelOptions } from "./labels.js";

/** The shell refuses more than this; its base64 form must fit one engine message. */
const MAX_DRIVE_UPLOAD_BYTES = 45 * 1024 * 1024;

/** A file's bytes as base64, encoded by the browser rather than sent as a JSON number array. */
function base64Of(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result);
      resolve(url.slice(url.indexOf(",") + 1));
    };
    reader.onerror = () => reject(reader.error ?? new Error(`${file.name} could not be read.`));
    reader.readAsDataURL(file);
  });
}

export function useDriveActions(o: WorkspaceModelOptions = {}) {
  const labels = useWorkspaceLabels(o.labels);
  const { listDriveFiles, driveDownload, driveUpload, driveCreateFolder, driveRename, driveTrash } = useWorkspaceClient();
  const showDialog = useWorkspaceHost().dialog;
  const saveAndScan = useWorkspaceHost().saveDownload;
  const linkIntoCompose = useWorkspaceHost().linkIntoCompose;
  const activeAccount = useWorkspaceState((s) => s.activeAccount);
  const setErr = useWorkspaceHost().reportError;
  const showUndo = useWorkspaceHost().notify;
  const driveType = useWorkspaceState((s) => s.driveType);
  const setDriveType = useWorkspaceState((s) => s.setDriveType);
  const driveQuery = useWorkspaceState((s) => s.driveQuery);
  const setDriveQuery = useWorkspaceState((s) => s.setDriveQuery);
  const driveShelf = useWorkspaceState((s) => s.driveShelf);
  const setDriveShelf = useWorkspaceState((s) => s.setDriveShelf);
  const drivePath = useWorkspaceState((s) => s.drivePath);
  const setDrivePath = useWorkspaceState((s) => s.setDrivePath);
  const setDriveToken = useWorkspaceState((s) => s.setDriveToken);
  const setDriveFiles = useWorkspaceState((s) => s.setDriveFiles);
  const setDriveBusy = useWorkspaceState((s) => s.setDriveBusy);

  /** Current Drive folder id for write ops + reload (undefined = the root). */
  function currentFolderId(): string | undefined {
    return driveShelf === "my" && drivePath.length ? drivePath[drivePath.length - 1].id : undefined;
  }

  const store = useWorkspaceHost().useState;
  const listings = latestFor(store, "driveFiles");
  const busyLoads = latestFor(store, "driveBusy");

  async function load(account: string, folderId: string | undefined, query: string, shelf: DriveShelf, typeFilter: string) {
    const isLatest = listings.take();
    const ownsBusy = busyLoads.take();
    setDriveBusy(true);
    // The token on hand pages the previous listing.
    setDriveToken("");
    try {
      const listing = await listDriveFiles(
        account,
        folderId,
        query || undefined,
        undefined,
        shelf === "my" ? undefined : shelf,
        typeFilter || undefined
      );
      if (!isLatest()) return;
      setDriveFiles(listing.files);
      setDriveToken(listing.next_page_token);
    } catch (e) {
      if (isLatest()) setErr(String(e));
    } finally {
      if (ownsBusy()) setDriveBusy(false);
    }
  }

  async function reload(
    folderId: string | undefined,
    query: string,
    shelf: DriveShelf = driveShelf,
    typeFilter = driveType
  ) {
    if (!activeAccount) {
      listings.take();
      listings.again = undefined;
      busyLoads.take();
      setDriveBusy(false);
      return;
    }
    listings.again = () => load(activeAccount, folderId, query, shelf, typeFilter);
    await listings.again();
  }
  /** After a change: the listing and account on screen now, which may no longer be this render's. */
  function reloadAfterChange() {
    void listings.again?.();
  }
  /** Switch shelf (own files / recent / shared / starred / trash) — clears folder nav. */
  function selectShelf(shelf: DriveShelf) {
    setDriveShelf(shelf);
    setDrivePath([]);
    setDriveQuery("");
    reload(undefined, "", shelf, driveType);
  }
  function setTypeFilter(t: string) {
    setDriveType(t);
    reload(currentFolderId(), driveQuery, driveShelf, t);
  }
  function openFolder(f: DriveFile) {
    setDriveShelf("my");
    setDrivePath((p) => [...p, { id: f.id, name: f.name }]);
    setDriveQuery("");
    reload(f.id, "", "my", driveType);
  }
  function breadcrumbTo(idx: number) {
    const next = idx < 0 ? [] : drivePath.slice(0, idx + 1);
    setDrivePath(next);
    setDriveQuery("");
    reload(next.length ? next[next.length - 1].id : undefined, "", "my", driveType);
  }
  function refresh() {
    reload(currentFolderId(), driveQuery, driveShelf, driveType);
  }
  function download(f: DriveFile) {
    if (!activeAccount) return;
    saveAndScan(f.name, () => driveDownload(activeAccount, f.id, f.mime_type, f.name));
  }
  async function newFolder() {
    if (!activeAccount) return;
    const name = await showDialog({ kind: "prompt", message: labels.driveNewFolderPrompt });
    if (!name || !name.trim()) return;
    driveCreateFolder(activeAccount, name.trim(), currentFolderId())
      .then(() => {
        showUndo(labels.driveFolderCreated);
        reloadAfterChange();
      })
      .catch((e) => setErr(String(e)));
  }
  /** Upload one or more files into the current folder, then refresh. */
  async function upload(files: FileList | File[]) {
    if (!activeAccount) return;
    const list = Array.from(files);
    if (list.length === 0) return;
    const parent = currentFolderId();
    const ownsBusy = busyLoads.take();
    setDriveBusy(true);
    let ok = 0;
    for (const file of list) {
      try {
        // Refused before the file is read into memory.
        if (file.size > MAX_DRIVE_UPLOAD_BYTES) throw new Error(`${file.name} is too large to upload (max 45 MB).`);
        await driveUpload(activeAccount, file.name, file.type, await base64Of(file), parent);
        ok++;
      } catch (e) {
        setErr(String(e));
        break;
      }
    }
    if (ownsBusy()) setDriveBusy(false);
    if (ok > 0) {
      showUndo(labels.driveUploaded(ok));
      reloadAfterChange();
    }
  }
  async function rename(f: DriveFile) {
    if (!activeAccount) return;
    const name = await showDialog({ kind: "prompt", message: labels.driveRenamePrompt, initial: f.name });
    if (!name || !name.trim() || name.trim() === f.name) return;
    driveRename(activeAccount, f.id, name.trim())
      .then(() => {
        showUndo(labels.driveRenamed);
        reloadAfterChange();
      })
      .catch((e) => setErr(String(e)));
  }
  async function trash(f: DriveFile) {
    if (!activeAccount) return;
    if ((await showDialog({ kind: "confirm", message: labels.driveConfirmTrash(f.name) })) !== "ok")
      return;
    driveTrash(activeAccount, f.id)
      .then(() => {
        showUndo(labels.driveTrashed);
        reloadAfterChange();
      })
      .catch((e) => setErr(String(e)));
  }
  /** Insert a file's share link into the compose body (open compose if needed). */
  function insertDriveLink(f: DriveFile) {
    const link = f.web_view_link;
    if (!link) {
      setErr(labels.driveNoShareLink);
      return;
    }
    const html = driveLinkHtml(link, f.name);
    if (!html) {
      setErr(labels.driveUnsafeShareLink);
      return;
    }
    showUndo(labels.driveLinked(f.name, linkIntoCompose(html) === "inserted"));
  }

  return {
    activeAccount, driveShelf, drivePath, driveQuery, driveType,
    setDriveQuery,
    currentFolderId, reload, reloadAfterChange, selectShelf, setTypeFilter, openFolder,
    breadcrumbTo, refresh, download, upload, newFolder, rename, trash, insertDriveLink,
  };
}

function shelfLabel(shelf: DriveShelf, labels: DriveLabels): string {
  return {
    my: labels.driveRootName,
    shared: labels.driveShelfShared,
    recent: labels.driveShelfRecent,
    starred: labels.driveShelfStarred,
    trash: labels.driveShelfTrash,
  }[shelf];
}

/** Opens a link in the default browser; a failure is reported to the host. */
export function useOpenLink(): (url: string) => void {
  const { openExternal } = useWorkspaceClient();
  const setErr = useWorkspaceHost().reportError;
  return (url: string) => {
    openExternal(url).catch((e) => setErr(String(e)));
  };
}

/** The file grid. Call it once per grid; it loads the root on mount and on account change. */
export function useDriveModel(o: WorkspaceModelOptions = {}) {
  const labels = useWorkspaceLabels(o.labels);
  const drive = useDriveActions(o);
  const { listDriveFiles, driveStorageQuota, driveMove, driveShare, driveListPermissions, driveRevokePermission } = useWorkspaceClient();
  const openLink = useOpenLink();
  const setPref = useWorkspaceHost().savePreference;
  const setErr = useWorkspaceHost().reportError;
  const showUndo = useWorkspaceHost().notify;
  const setDrivePath = useWorkspaceState((s) => s.setDrivePath);
  const setDriveQuery = useWorkspaceState((s) => s.setDriveQuery);
  const driveFiles = useWorkspaceState((s) => s.driveFiles);
  const setDriveFiles = useWorkspaceState((s) => s.setDriveFiles);
  const driveToken = useWorkspaceState((s) => s.driveToken);
  const setDriveToken = useWorkspaceState((s) => s.setDriveToken);
  const drivePreview = useWorkspaceState((s) => s.drivePreview);
  const setDrivePreview = useWorkspaceState((s) => s.setDrivePreview);
  const driveViewMode = useWorkspaceState((s) => s.driveViewMode);
  const setDriveViewMode = useWorkspaceState((s) => s.setDriveViewMode);
  const setDriveQuota = useWorkspaceState((s) => s.setDriveQuota);
  const driveBusy = useWorkspaceState((s) => s.driveBusy);
  const { activeAccount, driveShelf, drivePath, driveQuery, driveType } = drive;
  const [moveFile, setMoveFile] = useState<DriveFile | null>(null);
  const [moveFolders, setMoveFolders] = useState<DriveFile[]>([]);
  const [shareFile, setShareFile] = useState<DriveFile | null>(null);
  const [perms, setPerms] = useState<DrivePermission[]>([]);
  const [shareEmail, setShareEmail] = useState("");
  const [shareRole, setShareRole] = useState("reader");
  const [asks] = useState(() => ({ move: createLatest(), share: createLatest(), perms: createLatest() }));
  const store = useWorkspaceHost().useState;
  const listings = latestFor(store, "driveFiles");
  const pages = latestFor(store, "drivePage");
  const quotas = latestFor(store, "driveQuota");
  // Load the root + storage quota on mount / account change.
  useEffect(() => {
    if (quotas.switched(activeAccount)) {
      setDriveFiles([]);
      setDriveToken("");
      setDriveQuota(null);
      setDrivePreview(null);
      setMoveFile(null);
      setMoveFolders([]);
      setShareFile(null);
      setPerms([]);
      asks.move.take();
      asks.share.take();
      asks.perms.take();
      asks.perms.again = undefined;
    }
    setDrivePath([]);
    setDriveQuery("");
    drive.reload(undefined, "");
    const isLatest = quotas.take();
    if (activeAccount) {
      driveStorageQuota(activeAccount)
        .then((quota) => {
          if (isLatest()) setDriveQuota(quota);
        })
        .catch(() => {});
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- setDrivePath/setDriveQuery/drive.reload/setDriveQuota are store setters or a method on the `drive` object recreated every render; tracking them would reload the root on every render instead of only on account change.
  }, [activeAccount]);
  function openMove(f: DriveFile) {
    if (!activeAccount) return;
    setMoveFile(f);
    setMoveFolders([]);
    const isLatest = asks.move.take();
    listDriveFiles(activeAccount, undefined, undefined, undefined, undefined, FOLDER_MIME)
      .then((l) => {
        if (isLatest()) setMoveFolders(l.files.filter((x) => x.id !== f.id));
      })
      .catch((e) => {
        if (isLatest()) setErr(String(e));
      });
  }
  function doMove(targetId: string, targetName: string) {
    if (!activeAccount || !moveFile) return;
    const oldParent = driveShelf === "my" ? drive.currentFolderId() ?? "root" : undefined;
    const sameDialog = asks.move.current();
    driveMove(activeAccount, moveFile.id, targetId, oldParent)
      .then(() => {
        showUndo(labels.driveMoved(targetName));
        // Another file's picker may be open by now.
        if (sameDialog()) setMoveFile(null);
        drive.reloadAfterChange();
      })
      .catch((e) => setErr(String(e)));
  }
  /** Reads who the file in the sharing dialog is shared with; only the newest answer for that dialog counts. */
  function loadPerms(account: string, fileId: string, report?: (e: unknown) => void) {
    const sameDialog = asks.share.current();
    const load = (onError?: (e: unknown) => void) => {
      const isLatest = asks.perms.take();
      asks.perms
        .wait(driveListPermissions(account, fileId))
        .then((list) => {
          if (sameDialog() && isLatest()) setPerms(list);
        })
        .catch((e) => {
          if (sameDialog() && isLatest()) onError?.(e);
        });
    };
    asks.perms.again = () => load();
    load(report);
  }
  function openShare(f: DriveFile) {
    if (!activeAccount) return;
    setShareFile(f);
    setPerms([]);
    setShareEmail("");
    setShareRole("reader");
    asks.share.take();
    loadPerms(activeAccount, f.id, (e) => setErr(String(e)));
  }
  function addShare() {
    if (!activeAccount || !shareFile || !shareEmail.trim()) return;
    const sameDialog = asks.share.current();
    driveShare(activeAccount, shareFile.id, shareEmail.trim(), shareRole)
      .then(() => {
        showUndo(labels.driveShared(shareEmail.trim(), shareRole));
        // Another file's sharing dialog may be open by now.
        if (!sameDialog()) return;
        setShareEmail("");
        loadPerms(activeAccount, shareFile.id);
      })
      .catch((e) => setErr(String(e)));
  }
  function revokeShare(permId: string) {
    if (!activeAccount || !shareFile) return;
    const sameDialog = asks.share.current();
    driveRevokePermission(activeAccount, shareFile.id, permId)
      .then(() => {
        // Permission ids repeat across files, so only the dialog that asked may drop the row.
        if (sameDialog()) {
          setPerms((prev) => prev.filter((p) => p.id !== permId));
          asks.perms.edit()();
        }
        showUndo(labels.driveAccessRemoved);
      })
      .catch((e) => setErr(String(e)));
  }
  function openItem(f: DriveFile) {
    if (f.is_folder) drive.openFolder(f);
    else setDrivePreview(f);
  }
  function loadMore() {
    if (!activeAccount) return;
    const sameListing = listings.current();
    const isLatestPage = pages.take();
    listDriveFiles(
      activeAccount,
      drive.currentFolderId(),
      driveQuery || undefined,
      driveToken,
      driveShelf === "my" ? undefined : driveShelf,
      driveType || undefined
    )
      .then((l) => {
        if (!sameListing() || !isLatestPage()) return;
        setDriveFiles((prev) => [...prev, ...l.files]);
        setDriveToken(l.next_page_token);
      })
      .catch((e) => {
        if (sameListing()) setErr(String(e));
      });
  }
  const preview = drivePreview && {
    file: drivePreview,
    title: drivePreview.name,
    meta: drivePreviewMeta(drivePreview),
    canOpen: !!drivePreview.web_view_link,
    open: () => openLink(drivePreview.web_view_link),
    download: () => drive.download(drivePreview),
    insertLink: () => {
      drive.insertDriveLink(drivePreview);
      setDrivePreview(null);
    },
    close: () => setDrivePreview(null),
  };

  const move = moveFile && {
    file: moveFile,
    title: labels.driveMoveTitle(moveFile.name),
    rootLabel: labels.driveRootChoice,
    toRoot: () => doMove("root", labels.driveRootName),
    folders: moveFolders,
    to: (folder: DriveFile) => doMove(folder.id, folder.name),
    close: () => setMoveFile(null),
  };

  const share = shareFile && {
    file: shareFile,
    title: labels.driveShareTitle(shareFile.name),
    email: shareEmail,
    setEmail: setShareEmail,
    role: shareRole,
    setRole: setShareRole,
    roleOptions: [
      { value: "reader", label: labels.driveRoleReader },
      { value: "commenter", label: labels.driveRoleCommenter },
      { value: "writer", label: labels.driveRoleWriter },
    ],
    canAdd: !!shareEmail.trim(),
    add: addShare,
    /** For the address field: Enter shares. */
    emailKeyDown: (event: SubmitKeyEvent) => {
      if (isSubmitKey(event)) addShare();
    },
    people: perms.map((p) => ({
      id: p.id,
      name: p.email || p.display_name || p.kind || labels.drivePersonUnknown,
      role: p.role,
      canRemove: p.role !== "owner",
      remove: () => revokeShare(p.id),
    })),
    close: () => setShareFile(null),
  };

  return {
    /** The shared actions, in the shape this package's Drive dialogs take as `drive`. */
    drive,
    activeAccount,
    /** The shelf's name, or null on the user's own files, where the breadcrumbs stand in its place. */
    title: driveShelf === "my" ? null : shelfLabel(driveShelf, labels),
    /** The root (index -1) and each folder below it. */
    breadcrumbs: [{ id: "root", name: labels.driveRootName }, ...drivePath].map((p, i) => ({
      id: p.id,
      name: p.name,
      open: () => drive.breadcrumbTo(i - 1),
    })),
    query: driveQuery,
    setQuery: drive.setDriveQuery,
    search: () => drive.reload(undefined, driveQuery),
    /** For the search field: Enter searches. */
    queryKeyDown: (event: SubmitKeyEvent) => {
      if (isSubmitKey(event)) drive.reload(undefined, driveQuery);
    },
    typeFilter: driveType,
    typeOptions: [
      { value: "", label: labels.driveTypeAll },
      { value: FOLDER_MIME, label: labels.driveTypeFolders },
      { value: "document", label: labels.driveTypeDocuments },
      { value: "spreadsheet", label: labels.driveTypeSpreadsheets },
      { value: "presentation", label: labels.driveTypePresentations },
      { value: "application/pdf", label: labels.driveTypePdfs },
      { value: "image/", label: labels.driveTypeImages },
      { value: "video/", label: labels.driveTypeVideos },
    ],
    setTypeFilter: drive.setTypeFilter,
    viewMode: driveViewMode,
    viewModeOptions: [
      { value: "list" as const, title: labels.driveViewList },
      { value: "grid" as const, title: labels.driveViewGrid },
    ],
    setViewMode: (m: "grid" | "list") => {
      setDriveViewMode(m);
      setPref("driveViewMode", m);
    },
    dropHint: labels.driveDropHint(driveShelf === "my" && drivePath.length ? drivePath[drivePath.length - 1].name : labels.driveRootName),
    upload: drive.upload,
    busy: driveBusy,
    files: driveFiles,
    emptyText: driveShelf === "trash" ? labels.driveEmptyTrash : driveQuery ? labels.driveEmptySearch : labels.driveEmpty,
    openItem,
    /** The menu of one file, in order. */
    fileActions: (f: DriveFile, on: { onPreview?: () => void; onMove?: (f: DriveFile) => void; onShare?: (f: DriveFile) => void } = {}) =>
      driveFileActions(f, {
        labels,
        drive,
        onPreview: on.onPreview ?? (() => setDrivePreview(f)),
        onMove: on.onMove ?? openMove,
        onShare: on.onShare ?? openShare,
        openLink,
      }),
    openMove,
    openShare,
    canLoadMore: !!driveToken && !driveBusy,
    loadMore,
    setPreview: setDrivePreview,
    /** The preview dialog, or null. */
    preview,
    /** The "move to" picker, or null. */
    move,
    /** The sharing dialog, or null. */
    share,
  };
}

/** The sidebar: shelves, the "new" actions and the storage meter. */
export function useDriveNavModel(o: WorkspaceModelOptions = {}) {
  const labels = useWorkspaceLabels(o.labels);
  const drive = useDriveActions(o);
  const quota = useWorkspaceState((s) => s.driveQuota);
  const shelves: DriveShelf[] = ["my", "shared", "recent", "starred", "trash"];
  return {
    shelves: shelves.map((id) => ({ id, label: shelfLabel(id, labels) })),
    activeShelf: drive.driveShelf,
    selectShelf: drive.selectShelf,
    newFolder: drive.newFolder,
    upload: drive.upload,
    storage: driveStorage(quota, labels),
  };
}
