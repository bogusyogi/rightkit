// Cross-device sync settings: one toggle over three independent channels (transcripts, keychain credential,
// Pro resolution), each with its own status, and the one-line summary the settings row and a sidebar row share.
// The commands and every word are inputs. Imports only `react`.
import { useCallback, useEffect, useState } from "react";

export type SyncTone = "ok" | "warn" | "muted";

export type TranscriptSyncStatus =
  | { state: "disabled" }
  | { state: "unavailable"; detail?: string | null }
  | { state: "ready" };

/** The part of the credential and Pro-resolution status the summary reads. */
export interface SyncBridgeStatus {
  keychainSyncEnabled: boolean;
  keychainReady: boolean;
  keychainDetail?: string | null;
  proResolutionStatus?: string | null;
  /** Combined legacy flag, when the native side reports one. */
  syncEnabled?: boolean | null;
}

export interface SyncLabels {
  checking: string;
  off: string;
  synced: string;
  partlySynced: string;
  /** Transcript channel unavailable without a detail. */
  unavailable: string;
  /** Credential channel enabled but not ready, without a detail. */
  waitingOnKeychain: string;
}

/** The transcript channel's status word and tone. */
export function syncStatusLabel(status: TranscriptSyncStatus | null, labels: SyncLabels): { text: string; tone: SyncTone } {
  if (!status) return { text: labels.checking, tone: "muted" };
  switch (status.state) {
    case "disabled":
      return { text: labels.off, tone: "muted" };
    case "ready":
      return { text: labels.synced, tone: "ok" };
    case "unavailable":
      return { text: status.detail || labels.unavailable, tone: "warn" };
  }
}

/**
 * One line for users. The worst channel wins, so a single failing channel can never hide behind "Synced"; the
 * per-channel breakdown stays available to the host for diagnosis.
 */
export function summarizeSync(
  enabled: boolean | null,
  transcript: { text: string; tone: SyncTone },
  bridge: SyncBridgeStatus | null,
  labels: SyncLabels,
  blockedNoKeychain = "blocked_no_keychain",
): { text: string; tone: SyncTone } {
  if (enabled === null || !bridge) return { text: labels.checking, tone: "muted" };
  if (enabled === false) return { text: labels.off, tone: "muted" };
  if (transcript.tone === "warn") return transcript;
  if (bridge.keychainSyncEnabled && !bridge.keychainReady) {
    return { text: bridge.keychainDetail || labels.waitingOnKeychain, tone: "warn" };
  }
  if (bridge.proResolutionStatus === blockedNoKeychain) {
    return { text: labels.waitingOnKeychain, tone: "warn" };
  }
  if (transcript.tone === "ok" && bridge.keychainReady) return { text: labels.synced, tone: "ok" };
  return { text: labels.partlySynced, tone: "warn" };
}

export interface DeviceSyncPort<B extends SyncBridgeStatus> {
  transcriptStatus(): Promise<TranscriptSyncStatus>;
  bridgeStatus(): Promise<B>;
  setTranscripts(enabled: boolean): Promise<unknown>;
  setKeychain(enabled: boolean): Promise<unknown>;
  setProResolution(enabled: boolean): Promise<unknown>;
}

export interface UseDeviceSyncOptions {
  /** False off the platforms that have sync: nothing is read. */
  active: boolean;
  /** Names of the channels in the failure text. */
  channelNames: { transcripts: string; keychain: string; proResolution: string };
  /** Runs after a toggle, before the status is re-read (a host event for other screens). */
  onChanged?: () => void;
}

/**
 * The toggle and the two status reads. The channels are separate systems, queried and set independently: a
 * failure on one never hides or blocks the other, and a failed channel does not revert another's persisted
 * state. The toggle reflects transcript consent as the primary signal; the credential and Pro channels are
 * fanned out alongside it but reported in their own status, so a divergence between them stays visible.
 */
export function useDeviceSync<B extends SyncBridgeStatus>(port: DeviceSyncPort<B>, options: UseDeviceSyncOptions) {
  const { active, channelNames, onChanged } = options;
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [transcriptStatus, setTranscriptStatus] = useState<TranscriptSyncStatus | null>(null);
  const [bridgeStatus, setBridgeStatus] = useState<B | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const refresh = useCallback(async () => {
    const [cloudResult, bridgeResult] = await Promise.allSettled([port.transcriptStatus(), port.bridgeStatus()]);
    if (cloudResult.status === "fulfilled") {
      setTranscriptStatus(cloudResult.value);
      setEnabled((prev) => (cloudResult.value.state !== "disabled" ? true : prev ?? false));
    }
    if (bridgeResult.status === "fulfilled") {
      setBridgeStatus(bridgeResult.value);
    }
    if (cloudResult.status === "fulfilled") {
      setEnabled(cloudResult.value.state !== "disabled");
    } else if (bridgeResult.status === "fulfilled") {
      setEnabled(bridgeResult.value.syncEnabled ?? bridgeResult.value.keychainSyncEnabled);
    }
    // The port is the host's module-level binding.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!active) return;
    let alive = true;
    void (async () => {
      try {
        await refresh();
      } catch {
        if (alive) setEnabled(false);
      }
    })();
    return () => {
      alive = false;
    };
  }, [active, refresh]);

  async function toggle(next: boolean) {
    if (busy) return;
    setBusy(true);
    setError("");
    setEnabled(next);
    // Three systems, three commands, three independent results. Every one is attempted even if another
    // rejects, and any failure is reported without reverting the others' already-persisted state.
    const [cloudResult, keychainResult, proResult] = await Promise.allSettled([
      port.setTranscripts(next),
      port.setKeychain(next),
      port.setProResolution(next),
    ]);
    const failures: string[] = [];
    if (cloudResult.status === "rejected") failures.push(`${channelNames.transcripts}: ${String(cloudResult.reason)}`);
    if (keychainResult.status === "rejected") failures.push(`${channelNames.keychain}: ${String(keychainResult.reason)}`);
    if (proResult.status === "rejected") failures.push(`${channelNames.proResolution}: ${String(proResult.reason)}`);
    if (failures.length > 0) setError(failures.join(" · "));
    onChanged?.();
    await refresh();
    setBusy(false);
  }

  return { enabled, transcriptStatus, bridgeStatus, busy, error, setError, toggle, refresh };
}

/** Words for the per-channel status lines `bridgeChannelLabels` returns. */
export interface BridgeChannelLabels {
  checking: string;
  off: string;
  /** Credential channel enabled and ready. */
  synced: string;
  /** Credential channel enabled but not ready, without a detail. */
  unavailable: string;
  /** Pro resolution reported `okStatus`. */
  proOn: string;
  /** Pro resolution reported `blockedStatus`. */
  waitingOnKeychain: string;
}

/**
 * The credential channel's and the Pro-resolution channel's own status word and tone, for the rows under the summary.
 * `bridge` null reads as checking. The credential line is off, synced, or the native detail (else `unavailable`) as a
 * warning. The Pro line is on for `okStatus`, waiting for `blockedStatus`, else off.
 */
export function bridgeChannelLabels(
  bridge: SyncBridgeStatus | null,
  labels: BridgeChannelLabels,
  statuses: { okStatus?: string; blockedStatus?: string } = {},
): { keychain: { text: string; tone: SyncTone }; proDevices: { text: string; tone: SyncTone } } {
  const { okStatus = "ok", blockedStatus = "blocked_no_keychain" } = statuses;
  const keychain: { text: string; tone: SyncTone } = !bridge
    ? { text: labels.checking, tone: "muted" }
    : !bridge.keychainSyncEnabled
      ? { text: labels.off, tone: "muted" }
      : bridge.keychainReady
        ? { text: labels.synced, tone: "ok" }
        : { text: bridge.keychainDetail || labels.unavailable, tone: "warn" };
  const proDevices: { text: string; tone: SyncTone } = !bridge
    ? { text: labels.checking, tone: "muted" }
    : bridge.proResolutionStatus === okStatus
      ? { text: labels.proOn, tone: "ok" }
      : bridge.proResolutionStatus === blockedStatus
        ? { text: labels.waitingOnKeychain, tone: "warn" }
        : { text: labels.off, tone: "muted" };
  return { keychain, proDevices };
}

/** The part of the transcript channel's status the sync rows read. */
export interface SyncRowsStatus {
  /** This build can reach the sync service. */
  supported?: boolean;
  enabled?: boolean;
  /** The rows read "ready", "syncing" and "consent_needed". */
  state?: string;
  detail?: string | null;
}

/** The host's words for `deviceSyncRows`. */
export interface SyncRowsWords {
  /** Switch description when this build can sync. */
  supported: string;
  /** Switch description on the syncing platform when this build cannot sync. */
  unsupported: string;
  /** Switch description on any other platform. */
  otherPlatform: string;
  ready: string;
  syncing: string;
  /** Pro-resolution row, unless it is blocked or the credential channel gives its own detail. */
  bridge: string;
  bridgeBlocked: string;
}

export interface SyncRows {
  toggle: { description: string; checked: boolean; disabled: boolean };
  /** The host asks what to do after the signed-in account changed. */
  consent: boolean;
  /** The sync status row; null hides it. */
  activity: { description: string | undefined } | null;
  /** The Pro-resolution row; null hides it. */
  bridge: { description: string } | null;
}

/**
 * Which sync, consent and Pro-resolution rows a settings page shows, and what each says. A switch that is on stays
 * usable on a build that cannot sync, so it can be turned off. The status row prefers `error`, then the native detail,
 * then the word for the state; an empty string counts as an answer.
 */
export function deviceSyncRows(
  input: {
    status: SyncRowsStatus | null | undefined;
    error?: string | null;
    bridge: Pick<SyncBridgeStatus, "keychainDetail" | "proResolutionStatus"> | null | undefined;
    /** The host runs on the platform that has this sync. */
    syncPlatform: boolean;
  },
  words: SyncRowsWords,
  blockedStatus = "blocked_no_keychain",
): SyncRows {
  const { status, error, bridge, syncPlatform } = input;
  return {
    toggle: {
      description: status?.supported ? words.supported : syncPlatform ? words.unsupported : words.otherPlatform,
      checked: status?.enabled ?? false,
      disabled: !status?.supported && !status?.enabled,
    },
    consent: Boolean(status?.enabled && status.state === "consent_needed"),
    activity: status?.enabled
      ? { description: error ?? status.detail ?? (status.state === "ready" ? words.ready : status.state === "syncing" ? words.syncing : undefined) }
      : null,
    bridge: status?.supported
      ? { description: bridge?.proResolutionStatus === blockedStatus ? words.bridgeBlocked : (bridge?.keychainDetail ?? words.bridge) }
      : null,
  };
}
