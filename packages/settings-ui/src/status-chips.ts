// The state behind compact status rows: cross-device sync and an entitled feature switch. Words are inputs
// and the host draws the row.
import { summarizeSync, syncStatusLabel, type SyncBridgeStatus, type SyncLabels, type TranscriptSyncStatus } from "./device-sync.js";

export type SyncChipState = "pending" | "on" | "off" | "partial" | "waiting" | "issue";

/** Reads both channel statuses together; a failed read is `null`. */
export async function readSyncPair<B>(
  readTranscripts: () => Promise<TranscriptSyncStatus>,
  readBridge: () => Promise<B>,
): Promise<{ cloud: TranscriptSyncStatus | null; bridge: B | null }> {
  const [cloud, bridge] = await Promise.all([
    Promise.resolve().then(readTranscripts).catch(() => null),
    Promise.resolve().then(readBridge).catch(() => null),
  ]);
  return { cloud, bridge };
}

/**
 * The sync row's state. `waitingPrefix` marks a summary line (a label or a native detail) as waiting rather
 * than failed. `ok` is true only when the summary's tone is ok.
 */
export function syncChipState(
  cloud: TranscriptSyncStatus | null,
  bridge: SyncBridgeStatus | null,
  labels: SyncLabels,
  waitingPrefix: string,
): { state: SyncChipState; ok: boolean } {
  if (!cloud) return { state: "pending", ok: false };
  const summary = summarizeSync(cloud.state !== "disabled", syncStatusLabel(cloud, labels), bridge, labels);
  const { text } = summary;
  const state: SyncChipState =
    text === labels.checking ? "pending"
    : text === labels.synced ? "on"
    : text === labels.off ? "off"
    : text === labels.partlySynced ? "partial"
    : text.startsWith(waitingPrefix) ? "waiting"
    : "issue";
  return { state, ok: summary.tone === "ok" };
}

/**
 * A feature that needs an entitlement, a configured prerequisite and the user's switch. `entitled` and
 * `configured` are `null` while unknown.
 */
export function featureChipState(input: {
  settingsLoaded: boolean;
  entitled: boolean | null;
  configured: boolean | null;
  enabled: boolean;
}): "pending" | "on" | "off" {
  const { settingsLoaded, entitled, configured, enabled } = input;
  if (!settingsLoaded || entitled === null || configured === null) return "pending";
  return configured && entitled && enabled ? "on" : "off";
}
