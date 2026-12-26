// Privacy and local data: remote images, trackers, app lock, the database key, the offline archive,
// meaning search and the runtime health snapshot.
import { useCallback, useEffect, useState } from "react";
import { useAppStore } from "../store/index.js";
import {
  archiveProgress,
  cancelDownloadAll,
  clearAttachmentCache,
  clearImageCache,
  getBlockTrackers,
  getImagePolicy,
  lockApp,
  rotateDbKey,
  runtimeHealth,
  semanticIndexStatus,
  semanticSwitch,
  setAppLockEnabled,
  setAutoLock,
  setBlockTrackers,
  setImagePolicy,
  setSemanticEnabled,
  startDownloadAll,
  type RuntimeHealthSnapshot,
  type SemanticIndexStatus,
} from "../lib/ipc.js";
import { getPref, setPref } from "../lib/preferences.js";
import { saveSetting } from "../lib/settingsWriteQueue.js";
import { appLockProviderName, credentialStoreName, getPlatform } from "../lib/platform.js";
import { meaningAvailable, semanticStatusText } from "../lib/semanticStatus.js";
import { reportFailure } from "../lib/reportFailure.js";
import { mailLabels } from "../lib/host.js";
import { showDialog } from "../hooks/dialog.js";

/** The auto-lock delays offered, in minutes; 0 is off. */
export const AUTO_LOCK_MINUTES = [0, 1, 5, 15, 60] as const;

/** How a status row is coloured: fine, needs attention, or not set up. */
export type StatusTone = "ok" | "warn" | "idle";

export function usePrivacySettings() {
  const [appLockChanging, setAppLockChanging] = useState(false);
  const appLock = useAppStore((s) => s.appLock);
  const blockTrackers = useAppStore((s) => s.blockTrackers);
  const domainImageTrust = useAppStore((s) => s.domainImageTrust);
  const health = useAppStore((s) => s.health);
  const imagePolicy = useAppStore((s) => s.imagePolicy);
  const senderImageTrust = useAppStore((s) => s.senderImageTrust);
  const setAppLock = useAppStore((s) => s.setAppLock);
  const setBlockTrackersState = useAppStore((s) => s.setBlockTrackersState);
  const setErr = useAppStore((s) => s.setErr);
  const setImagePolicyState = useAppStore((s) => s.setImagePolicyState);
  const setShowPro = useAppStore((s) => s.setShowPro);
  const showPro = useAppStore((s) => s.showPro);
  const showUndo = useAppStore((s) => s.showUndo);
  const provider = appLockProviderName();

  async function toggleAppLock(enabled: boolean) {
    if (appLockChanging) return;
    setAppLockChanging(true);
    try {
      const next = await setAppLockEnabled(enabled);
      setAppLock(next);
      showUndo(enabled ? mailLabels().appLockEnabled(provider) : mailLabels().appLockDisabled, [], "");
    } catch (e) {
      setErr(String(e));
    } finally {
      setAppLockChanging(false);
    }
  }

  const [autoLockMinutes, setAutoLockMinutes] = useState(() => getPref("autoLockMinutes"));
  function chooseAutoLock(minutes: number) {
    setAutoLockMinutes(minutes);
    setPref("autoLockMinutes", minutes);
    setAutoLock(minutes).catch((e) => setErr(String(e)));
  }

  async function lockNow() {
    if (appLockChanging) return;
    setAppLockChanging(true);
    try {
      setAppLock(await lockApp());
    } catch (e) {
      setErr(String(e));
    } finally {
      setAppLockChanging(false);
    }
  }

  const unavailable = appLock?.state === "unavailable";
  const lockStatus = appLock?.enabled
    ? unavailable
      ? ("unavailable" as const)
      : ("protected" as const)
    : ("off" as const);
  return {
    proFeatures: {
      on: showPro,
      set(on: boolean) {
        setShowPro(on);
        setPref("showPro", on);
      },
    },
    images: {
      show: imagePolicy,
      setShow: (show: boolean) =>
        saveSetting({
          key: "image_policy",
          optimistic: () => setImagePolicyState(show),
          write: () => setImagePolicy(show),
          read: getImagePolicy,
          apply: setImagePolicyState,
          onError: (e) => setErr(String(e)),
        }),
      senderRules: Object.keys(senderImageTrust).length,
      domainRules: Object.keys(domainImageTrust).length,
      /** Attention when remote images show by default. */
      tone: (imagePolicy ? "warn" : "ok") as StatusTone,
      clearCache: () =>
        clearImageCache()
          .then((n) => showUndo(mailLabels().imageCacheCleared(n), [], ""))
          .catch((e) => setErr(String(e))),
    },
    attachments: {
      /** What scans an attachment as it is saved: Windows Defender on Windows, nothing elsewhere. */
      scanner: getPlatform() === "windows" ? ("windows-defender" as const) : null,
      clearCache: () =>
        clearAttachmentCache()
          .then((n) => showUndo(mailLabels().attachmentCacheCleared(n), [], ""))
          .catch((e) => setErr(String(e))),
    },
    trackers: {
      blocked: blockTrackers,
      tone: (blockTrackers ? "ok" : "warn") as StatusTone,
      setBlocked: (on: boolean) =>
        saveSetting({
          key: "block_trackers",
          optimistic: () => setBlockTrackersState(on),
          write: () => setBlockTrackers(on),
          read: getBlockTrackers,
          apply: setBlockTrackersState,
          onError: (e) => setErr(String(e)),
        }),
    },
    appLock: {
      /** The platform's unlock prompt, by name. */
      provider,
      enabled: !!appLock?.enabled,
      changing: appLockChanging,
      /** Why it cannot be used, when the platform says. */
      unavailableReason: unavailable && appLock?.reason ? appLock.reason : null,
      status: lockStatus,
      /** Protected is ok, unavailable is a warning, and off is idle. */
      tone: (lockStatus === "protected" ? "ok" : unavailable ? "warn" : "idle") as StatusTone,
      /** The platform cannot prompt, whether or not the lock is on. */
      unavailable,
      canLockNow: !!appLock?.enabled && appLock.state === "unlocked",
      toggle: toggleAppLock,
      lockNow,
      /** Lock after this long without input, and on sleep or screen lock; 0 is off. */
      autoLockMinutes,
      autoLockChoices: AUTO_LOCK_MINUTES,
      setAutoLockMinutes: chooseAutoLock,
    },
    database: !health ? ("checking" as const) : health.encrypted ? ("encrypted" as const) : ("not-encrypted" as const),
    /** Checking is idle, encrypted is ok, and not encrypted is a warning. */
    databaseTone: (!health ? "idle" : health.encrypted ? "ok" : "warn") as StatusTone,
    /** Where tokens and keys are kept, by platform name. */
    credentialStore: credentialStoreName(),
  };
}

/** `complete`: every message has its body. `downloading`: the background download runs. `paused`: it is stopped. */
export type ArchiveState = "complete" | "downloading" | "paused";
/** The one toggle that applies to the archive; null once it is complete. */
export type ArchiveAction = "pause" | "resume" | null;

/** Null until the database path is known. */
export function useLocalDataSettings() {
  const [archiveBusy, setArchiveBusy] = useState(false);
  const activeAccount = useAppStore((s) => s.activeAccount);
  const archiveProg = useAppStore((s) => s.archiveProg);
  const health = useAppStore((s) => s.health);
  const rotatingKey = useAppStore((s) => s.rotatingKey);
  const setArchiveProg = useAppStore((s) => s.setArchiveProg);
  const setErr = useAppStore((s) => s.setErr);
  const setRotatingKey = useAppStore((s) => s.setRotatingKey);
  const showUndo = useAppStore((s) => s.showUndo);

  if (!health?.db_path) return null;
  const path = health.db_path;

  // Pause or resume the background download of all mail. The fetch arms itself and runs in the sync
  // loop; this flips the active flag, then re-reads progress so the active-gated poll follows.
  async function toggleArchive() {
    if (!activeAccount || !archiveProg || archiveBusy) return;
    setArchiveBusy(true);
    try {
      await (archiveProg.active ? cancelDownloadAll : startDownloadAll)(activeAccount);
      setArchiveProg(await archiveProgress(activeAccount));
    } catch (e) {
      setErr(String(e));
    } finally {
      setArchiveBusy(false);
    }
  }

  async function rotate() {
    if (rotatingKey) return;
    if ((await showDialog({ kind: "confirm", message: mailLabels().keyRotateConfirm })) !== "ok") return;
    setRotatingKey(true);
    rotateDbKey()
      .then(() => showUndo(mailLabels().keyRotated, [], ""))
      .catch((e) => setErr(String(e)))
      .finally(() => setRotatingKey(false));
  }

  function copyPath() {
    if (!navigator.clipboard) {
      showUndo(mailLabels().pathNotCopied, [], "");
      return;
    }
    navigator.clipboard
      .writeText(path)
      .then(() => showUndo(mailLabels().pathCopied, [], ""))
      .catch((e) => {
        reportFailure("local.copy-path", e);
        showUndo(mailLabels().pathNotCopied, [], "");
      });
  }

  const archivePercent = !archiveProg
    ? 0
    : archiveProg.full_archive
      ? 100
      : archiveProg.total > 0
        ? Math.round((archiveProg.with_body / archiveProg.total) * 100)
        : 0;

  return {
    path,
    copyPath,
    credentialStore: credentialStoreName(),
    key: { rotating: rotatingKey, rotate },
    archive:
      activeAccount && archiveProg
        ? {
            withBody: archiveProg.with_body,
            total: archiveProg.total,
            percent: archivePercent,
            /** The same share as a 0 to 1 fraction, as a progress bar takes it. */
            fraction: archivePercent / 100,
            complete: archiveProg.full_archive,
            downloading: archiveProg.active,
            state: (archiveProg.full_archive
              ? "complete"
              : archiveProg.active
                ? "downloading"
                : "paused") as ArchiveState,
            action: (archiveProg.full_archive ? null : archiveProg.active ? "pause" : "resume") as ArchiveAction,
            busy: archiveBusy,
            /** Pauses or resumes; there is nothing to toggle once complete. */
            toggle: toggleArchive,
          }
        : null,
  };
}

const SEMANTIC_POLL_MS = 4000;
const HEALTH_POLL_MS = 5000;

function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** Meaning search switch and index status. Polls only while `active`; by default while the
 *  settings tab is "privacy". */
export function useSemanticSettings(options: { active?: boolean } = {}) {
  const onTab = useAppStore((s) => s.settingsTab === "privacy");
  const active = options.active ?? onTab;
  const setMeaningReady = useAppStore((s) => s.setMeaningReady);
  const [status, setStatus] = useState<SemanticIndexStatus | null>(null);
  const [enabled, setEnabled] = useState(false);
  const [busy, setBusy] = useState(false);
  // Poll and toggle failures are kept apart: a successful poll clears only its own failure.
  const [pollProblem, setPollProblem] = useState("");
  const [toggleProblem, setToggleProblem] = useState("");

  // A successful reload clears the poll failure. A toggle failure stays until the next toggle, so
  // the reason the switch did not move can be read.
  const reload = useCallback(
    async () => {
      try {
        const [sw, st] = await Promise.all([semanticSwitch(), semanticIndexStatus()]);
        setEnabled(sw.enabled);
        setStatus(st);
        setMeaningReady(meaningAvailable(st));
        setPollProblem("");
      } catch (e) {
        setPollProblem(errorText(e));
      }
    },
    [setMeaningReady],
  );

  useEffect(() => {
    if (!active) return;
    void reload();
    const id = window.setInterval(() => void reload(), SEMANTIC_POLL_MS);
    return () => window.clearInterval(id);
  }, [active, reload]);

  return {
    enabled,
    busy,
    status,
    statusText: semanticStatusText(status),
    problem: toggleProblem || pollProblem,
    async toggle(next: boolean) {
      setToggleProblem("");
      setBusy(true);
      try {
        await setSemanticEnabled(next);
      } catch (e) {
        setToggleProblem(errorText(e));
      } finally {
        setBusy(false);
      }
      await reload();
    },
  };
}

/** Polls only while `active`; by default while the settings tab is "advanced". */
export function useRuntimeHealth(options: { active?: boolean } = {}) {
  const onTab = useAppStore((s) => s.settingsTab === "advanced");
  const active = options.active ?? onTab;
  const [health, setHealth] = useState<RuntimeHealthSnapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!active) return;
    let cancelled = false;
    const tick = () => {
      void runtimeHealth()
        .then((h) => {
          if (cancelled) return;
          setHealth(h);
          setError(null);
        })
        .catch((e) => {
          if (!cancelled) setError(String(e));
        });
    };
    tick();
    const id = window.setInterval(tick, HEALTH_POLL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [active]);
  const services = (health?.services ?? []).map((s) => ({
    name: s.name,
    phase: s.phase,
    /** Local time of the last success; null when there has been none. */
    lastSuccessText: s.last_success_ms ? new Date(s.last_success_ms).toLocaleTimeString() : null,
    /** The last error text; null when there is none. */
    lastError: s.last_error ?? null,
  }));
  return {
    health,
    error,
    /** A snapshot is shown while the newest refresh has failed. */
    stale: !!health && !!error,
    services,
    /** The status of each part of the runtime; empty until the first snapshot. */
    statuses: health
      ? (["db", "sync", "outbox", "webview", "oauth"] as const).map((id) => ({ id, status: health[id].status }))
      : [],
    /** Seconds between refreshes. */
    pollSeconds: HEALTH_POLL_MS / 1000,
  };
}
