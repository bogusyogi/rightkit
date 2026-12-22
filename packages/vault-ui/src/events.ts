/**
 * The owner's event log, as the engine serves it (`vault.events`, window-only). An event is what the owner did, its time,
 * whether it worked and an optional count. It holds no name and no content.
 */
import type { EngineCall } from "./engine.js";

/** The commands of the events client. */
export type EventsCommand = "vault.events";

/** The kinds the engine writes. A newer engine may add more: those show as "Other event". */
export type EventKind =
  | "unlocked" | "unlock_failed" | "locked" | "lock_failed"
  | "device_added" | "device_removed"
  | "recovery_started" | "recovery_done"
  | "password_changed" | "root_rotated" | "signed_in"
  | "exported" | "imported"
  | "collection_removed" | "collection_restored" | "trash_purged";

export interface VaultEvent {
  kind: EventKind | string;
  /** Unix seconds. */
  at: number;
  ok: boolean;
  /** How many items or devices it touched, where that means something. */
  count?: number;
}

export function createEventsClient(call: EngineCall<EventsCommand>) {
  return {
    /** Newest first, within the last 365 days. */
    list: async (): Promise<VaultEvent[]> => (await call<{ events: VaultEvent[] }>("vault.events")).events,
  };
}

export type EventsClient = ReturnType<typeof createEventsClient>;
