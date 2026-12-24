// The state of the updates rows for a host whose background service checks, downloads and restores updates itself: the
// line that says where the update stands, the status the controls show, and whether the controls are busy. The host owns
// the commands and every word; the rows that draw these live in the host.
import type { AutoUpdateStatus } from "@rightkit/app-update";

export interface ServiceUpdateState {
  current: string;
  build?: string | null;
  available: string | null;
  previous?: string | null;
  lastChecked: string | null;
  status: "idle" | "checking" | "upToDate" | "available" | "downloading" | "installing" | "failed";
  message?: string;
  progress?: number;
}

export interface ServiceUpdateLabels {
  updateChecking: string;
  updateUpToDate: string;
  updateAvailable: (version: string | null) => string;
  updateDownloading: string;
  updateDownloadingPercent: (percent: number) => string;
  updateInstalling: string;
  updateFailed: (reason: string) => string;
  unknownReason: string;
  updateNotCheckedSinceLaunch: string;
  updateNotChecked: string;
  updateNoteDownloads: string;
  versionLabel: (version: string, build: string) => string;
  versionBuild: (build: string) => string;
  checkNow: string;
  updateInstall: string;
  updateRestore: (version: string) => string;
  updateRestoreNote: string;
  buttonRestore: string;
}

/** The line that says where the update stands, or nothing when the status is not known. */
export function updateLine(u: ServiceUpdateState, t: ServiceUpdateLabels): string | undefined {
  if (!u.status) return undefined;
  switch (u.status) {
    case "checking": return t.updateChecking;
    case "upToDate": return u.message ?? t.updateUpToDate;
    case "available": return t.updateAvailable(u.available);
    case "downloading":
      return u.progress === undefined ? t.updateDownloading : t.updateDownloadingPercent(Math.round(u.progress * 100));
    case "installing": return t.updateInstalling;
    case "failed": return t.updateFailed(u.message ?? t.unknownReason);
    default: return u.lastChecked ? t.updateNotCheckedSinceLaunch : t.updateNotChecked;
  }
}

/** The status the update controls show. */
export function updatesStatus(u: ServiceUpdateState, t: ServiceUpdateLabels): AutoUpdateStatus {
  switch (u.status) {
    case "checking": return { kind: "checking" };
    case "upToDate": return { kind: "up_to_date" };
    case "available": return u.available ? { kind: "available", version: u.available, tier: null, eligible: true } : { kind: "idle" };
    case "downloading": return { kind: "downloading", version: u.available ?? "", tier: null, pct: (u.progress ?? 0) * 100 };
    case "failed": return { kind: "error", message: u.message ?? t.unknownReason };
    default: return { kind: "idle" };
  }
}

/** What the updates rows show for the state: the status, whether the controls are busy, whether an install is running, the note, and the version that can be restored (not while one installs). */
export function updatesView(u: ServiceUpdateState, t: ServiceUpdateLabels) {
  const installing = ["downloading", "installing"].includes(u.status);
  return {
    status: updatesStatus(u, t),
    busy: ["checking", "downloading", "installing"].includes(u.status),
    installing,
    restore: installing ? null : u.previous || null,
    note: [updateLine(u, t), u.available && !installing ? t.updateNoteDownloads : undefined].filter(Boolean).join(" "),
  };
}
