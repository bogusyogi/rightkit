import { getAppVersion, invoke, listen } from "../host/tauriHost.js";
import {
  deriveUpdateOverlay,
  fetchReleaseStatus,
  isNewerVersion,
  type AutoUpdateClient,
  type AutoUpdateStatus,
  type StagedUpdateHandle,
} from "@rightkit/app-update";
import {
  createNativeAutoUpdateClient,
  createNativeUpdateClient,
} from "@rightkit/app-update/native";
import { hostOption } from "../appName.js";
import { beginBootProbation } from "../lib/bootProbation.js";
import { releasePlatform } from "./platform.js";

export type UpdateState =
  | "idle"
  | "checking"
  | "current"
  | "patch-available"
  | "update-available"
  | "pro-update-available"
  | "installing"
  /** An update is installed; `install` restarts the app. */
  | "restart-required"
  | "failed";

let appVersionCache: Promise<string> | null = null;
export function appVersion(): Promise<string> {
  appVersionCache ??= getAppVersion();
  return appVersionCache;
}
export function releaseStatusUrl(platform: "darwin" | "windows"): string {
  return `${hostOption("releaseStatusUrl")}?platform=${platform}`;
}

let updateStatus: AutoUpdateStatus = { kind: "idle" };
const updateStatusListeners = new Set<() => void>();

export function getUpdateStatus(): AutoUpdateStatus {
  return updateStatus;
}

export function subscribeUpdateStatus(listener: () => void): () => void {
  updateStatusListeners.add(listener);
  return () => {
    updateStatusListeners.delete(listener);
  };
}

function publishUpdateStatus(status: AutoUpdateStatus): void {
  updateStatus = status;
  for (const listener of updateStatusListeners) listener();
}

export function dismissUpdateStatus(): void {
  publishUpdateStatus({ kind: "idle" });
}

async function proUpdateVersion(): Promise<string | null> {
  try {
    const platform = releasePlatform();
    if (!platform || !hostOption("releaseStatusUrl")) return null;
    const status = await fetchReleaseStatus(releaseStatusUrl(platform));
    return status.updateVersion && isNewerVersion(status.updateVersion, await appVersion())
      ? status.updateVersion
      : null;
  } catch {
    return null;
  }
}

function updateStateFromStatus(
  status: AutoUpdateStatus,
  setLatestVersion: (version: string) => void,
  setUpdateState: (state: UpdateState) => void,
): void {
  if (status.kind === "available" || status.kind === "ready") setLatestVersion(status.version);
  const { phase } = deriveUpdateOverlay(status);
  switch (phase) {
    case "available":
      setUpdateState(status.kind === "available" && status.tier === "patch" ? "patch-available" : "update-available");
      return;
    case "available_ineligible":
      setUpdateState("pro-update-available");
      return;
    case "up_to_date":
      setUpdateState("current");
      return;
    case "ready":
      setUpdateState("restart-required");
      return;
    case "error":
      setUpdateState("failed");
      return;
    case "checking":
      setUpdateState("checking");
      return;
    default:
      return;
  }
}

export interface UpdateController {
  check(
    setLatestVersion: (version: string) => void,
    setUpdateState: (state: UpdateState) => void,
  ): Promise<void>;
  download(): Promise<void>;
  install(setUpdateState: (state: UpdateState) => void): Promise<void>;
  hasPending(): boolean;
}

export function createUpdateController(client: AutoUpdateClient): UpdateController {
  let installable = false;
  let staged: StagedUpdateHandle | null = null;

  return {
    hasPending: () => installable,

    async check(setLatestVersion, setUpdateState) {
      installable = false;
      if (staged) client.discardStaged(staged);
      staged = null;
      setUpdateState("checking");
      try {
        const status = await client.checkOnce();
        installable = status.kind === "ready" || (status.kind === "available" && status.eligible === true);
        updateStateFromStatus(status, setLatestVersion, setUpdateState);
      } catch {
        setUpdateState("failed");
      }
    },

    async download() {
      if (!installable || staged) return;
      const result = await client.downloadAvailable().catch(() => null);
      if (result?.ok) staged = result.handle;
      else installable = result?.status.kind === "ready";
    },

    async install(setUpdateState) {
      if (!installable) return;
      setUpdateState("installing");
      const handle = staged;
      staged = null;
      installable = false;
      try {
        const status = handle ? await client.installStaged(handle) : await client.installAvailable();
        if (status.kind === "error") setUpdateState("failed");
        if (status.kind === "ready") {
          // Seen only while the app keeps running: a second install restarts it.
          installable = true;
          setUpdateState("restart-required");
        }
      } catch {
        setUpdateState("failed");
      }
    },
  };
}

let controller: UpdateController | null = null;

function defaultController(): UpdateController {
  if (controller) return controller;
  const native = createNativeUpdateClient({ invoke, listen });
  controller = createUpdateController(
    createNativeAutoUpdateClient(native, {
      proUpdateVersion,
      beginBootProbation,
      relaunch: () => native.relaunch(),
      onStatus: publishUpdateStatus,
      onError: () => publishUpdateStatus({ kind: "error", message: "Update failed" }),
    }),
  );
  return controller;
}

export function hasPendingUpdate(): boolean {
  return controller?.hasPending() ?? false;
}

export function checkForUpdate(
  setLatestVersion: (version: string) => void,
  setUpdateState: (state: UpdateState) => void,
): Promise<void> {
  return defaultController().check(setLatestVersion, setUpdateState);
}

export function downloadPendingUpdate(): Promise<void> {
  return defaultController().download();
}

export function installPendingUpdate(setUpdateState: (state: UpdateState) => void): Promise<void> {
  return defaultController().install(setUpdateState);
}
