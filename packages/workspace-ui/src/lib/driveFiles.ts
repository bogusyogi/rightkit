// Drive file rules: what kind a file is, what can be done with it and how much storage is used.
import { formatBytes } from "@rightkit/settings-ui/core";
import type { DriveFile, StorageQuota } from "../client.js";
import type { DriveLabels } from "../models/labels.js";
import { escapeHtml } from "./html.js";

/** A file's share link as HTML for a message body; null when the link is not an https URL. */
export function driveLinkHtml(link: string, name: string): string | null {
  let url: URL;
  try {
    url = new URL(link);
  } catch {
    return null;
  }
  if (url.protocol !== "https:") return null;
  return `<a href="${escapeHtml(url.href)}">${escapeHtml(name)}</a>`;
}

export const FOLDER_MIME = "application/vnd.google-apps.folder";

export type DriveFileKind = "folder" | "document" | "spreadsheet" | "presentation" | "pdf" | "image" | "video" | "file";

export function driveFileKind(f: DriveFile): DriveFileKind {
  if (f.is_folder) return "folder";
  const m = f.mime_type;
  if (m.includes("application/vnd.google-apps.document")) return "document";
  if (m.includes("spreadsheet")) return "spreadsheet";
  if (m.includes("presentation")) return "presentation";
  if (m === "application/pdf") return "pdf";
  if (m.startsWith("image/")) return "image";
  if (m.startsWith("video/")) return "video";
  return "file";
}

/** The line under a preview: type, size and modified time, each when known. */
export function drivePreviewMeta(f: DriveFile): string {
  return (
    f.mime_type +
    (f.size ? ` · ${formatBytes(Number(f.size))}` : "") +
    (f.modified_time ? ` · ${new Date(f.modified_time).toLocaleString()}` : "")
  );
}

/** The date a file row shows: its modified date in the host's locale, or "" when Drive gave none. */
export function driveRowDate(f: DriveFile): string {
  return f.modified_time ? new Date(f.modified_time).toLocaleDateString() : "";
}

/** The thumbnail a file row shows: the file's own thumbnail, never a folder's; null when there is none. */
export function driveThumbnailLink(f: DriveFile): string | null {
  return !f.is_folder && f.thumbnail_link ? f.thumbnail_link : null;
}

export function driveStorage(quota: StorageQuota | null, labels: DriveLabels) {
  if (!quota) return null;
  const used = Number(quota.usage);
  const limit = quota.limit ? Number(quota.limit) : 0;
  return {
    used,
    limit,
    percent: limit > 0 ? Math.min(100, Math.round((used / limit) * 100)) : 0,
    text: labels.driveStorageUsed(formatBytes(used), limit > 0 ? formatBytes(limit) : null),
  };
}

export interface DriveFileAction {
  id: "preview" | "open" | "download" | "link" | "rename" | "move" | "share" | "trash";
  label: string;
  separatorBefore?: boolean;
  danger?: boolean;
  run: () => void;
}

/** The actions that apply to `f`, in menu order. */
export function driveFileActions(
  f: DriveFile,
  o: {
    labels: DriveLabels;
    drive: {
      download(f: DriveFile): void;
      insertDriveLink(f: DriveFile): void;
      rename(f: DriveFile): void;
      trash(f: DriveFile): void;
    };
    onPreview: () => void;
    onMove: (f: DriveFile) => void;
    onShare: (f: DriveFile) => void;
    openLink: (url: string) => void;
  },
): DriveFileAction[] {
  const { labels, drive } = o;
  const list: DriveFileAction[] = [];
  if (!f.is_folder) list.push({ id: "preview", label: labels.drivePreviewAction, run: o.onPreview });
  if (f.web_view_link) list.push({ id: "open", label: labels.driveOpenExternal, run: () => o.openLink(f.web_view_link) });
  if (!f.is_folder) list.push({ id: "download", label: labels.driveDownloadAction, run: () => drive.download(f) });
  if (!f.is_folder && f.web_view_link) {
    list.push({ id: "link", label: labels.driveInsertLink, run: () => drive.insertDriveLink(f) });
  }
  list.push({ id: "rename", label: labels.driveRenameAction, separatorBefore: list.length > 0, run: () => drive.rename(f) });
  list.push({ id: "move", label: labels.driveMoveAction, run: () => o.onMove(f) });
  list.push({ id: "share", label: labels.driveShareAction, run: () => o.onShare(f) });
  list.push({ id: "trash", label: labels.driveTrashAction, danger: true, run: () => drive.trash(f) });
  return list;
}
