// The updates rows for a host whose background service checks, downloads and restores updates itself.
import type { AutoUpdateStatus } from "@rightkit/app-update";
import { Button } from "@rightkit/react-shell/react";
import { SettingRow } from "./primitives.js";
import { UpdatesControls, type UpdatesController } from "./sections.js";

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

function updateLine(u: ServiceUpdateState, t: ServiceUpdateLabels): string | undefined {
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

function updatesStatus(u: ServiceUpdateState, t: ServiceUpdateLabels): AutoUpdateStatus {
  switch (u.status) {
    case "checking": return { kind: "checking" };
    case "upToDate": return { kind: "up_to_date" };
    case "available": return u.available ? { kind: "available", version: u.available, tier: null, eligible: true } : { kind: "idle" };
    case "downloading": return { kind: "downloading", version: u.available ?? "", tier: null, pct: (u.progress ?? 0) * 100 };
    case "failed": return { kind: "error", message: u.message ?? t.unknownReason };
    default: return { kind: "idle" };
  }
}

export function ServiceUpdatesRows({ u, onCheck, onInstall, onRestore, labels: t, className }: {
  u: ServiceUpdateState;
  onCheck: () => void;
  onInstall: () => void;
  onRestore: () => void;
  labels: ServiceUpdateLabels;
  className?: string;
}) {
  const installing = ["downloading", "installing"].includes(u.status);
  const controller: UpdatesController = {
    status: updatesStatus(u, t),
    busy: ["checking", "downloading", "installing"].includes(u.status),
    pending: null,
    check: async () => onCheck(),
    install: async () => onInstall(),
  };
  const note = [updateLine(u, t), u.available && !installing ? t.updateNoteDownloads : undefined];
  return (
    <>
      <SettingRow className={className} label={t.versionLabel(u.current, u.build ? t.versionBuild(u.build) : "")} description={note.filter(Boolean).join(" ")}>
        <UpdatesControls controller={controller} showStatus={false} labels={{ checkNow: t.checkNow, installUpdate: t.updateInstall }} />
      </SettingRow>
      {u.previous && !installing ? (
        <SettingRow className={className} label={t.updateRestore(u.previous)} description={t.updateRestoreNote}>
          <Button size="sm" variant="secondary" onClick={onRestore}>{t.buttonRestore}</Button>
        </SettingRow>
      ) : null}
    </>
  );
}
