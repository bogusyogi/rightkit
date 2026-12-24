import { useState } from "react";
import { isWindows, type DiskIndexHealth, type DiskIndexStatus, type DriveCard, type HealthAlert, type HealthReading } from "./api.js";
import { useVisiblePoll } from "./visiblePoll.js";

/** Warning as the notch counts it: failed self-assessment, a critical warning, or media errors. */
export function isWarning(reading: HealthReading): boolean {
  return reading.passed === false || (reading.critical_warning ?? 0) !== 0 || (reading.media_errors ?? 0) > 0;
}

/** Windows only: the drive answered, but not one metric came with it (the unelevated paths gave nothing). */
export function lacksMetrics(reading: HealthReading): boolean {
  return (
    isWindows &&
    reading.temperature_c == null &&
    reading.wear_percent == null &&
    reading.written_bytes == null &&
    reading.power_on_hours == null &&
    reading.media_errors == null
  );
}

export function healthSeries(history: HealthReading[], pick: (r: HealthReading) => number | null) {
  return history.flatMap((r) => {
    const value = pick(r);
    return value == null ? [] : [{ at: r.at, value }];
  });
}

/** The newest alerts of one disk, in the order the host lists them. */
export const alertsOf = (alerts: readonly HealthAlert[], disk: HealthAlert["disk"] | null, limit = 10): HealthAlert[] =>
  alerts.filter((alert) => alert.disk === disk).slice(0, limit);

export type DriveLine =
  | { kind: "notRead" }
  | { kind: "notReadYet" }
  | { kind: "installTool" }
  | { kind: "unavailable"; latest: HealthReading | null }
  | { kind: "reading"; warning: boolean; latest: HealthReading; lacksMetrics: boolean };

/** The one line about a drive's health; null when there is nothing to say. `toolAvailable` is the reader the host needs. */
export function driveLine(card: DriveCard | undefined, toolAvailable: boolean): DriveLine | null {
  if (!card) return null;
  if (!card.disk) return { kind: "notRead" };
  if (card.status === "unknown") return toolAvailable ? { kind: "notReadYet" } : { kind: "installTool" };
  if (card.status === "unavailable") return { kind: "unavailable", latest: card.latest ?? null };
  if (!card.latest) return null;
  return { kind: "reading", warning: card.status === "warning", latest: card.latest, lacksMetrics: lacksMetrics(card.latest) };
}

/** Which notes a drive's health panel shows above its readings. */
export function drivePanelNotes(card: DriveCard, toolAvailable: boolean) {
  return {
    unmatched: !card.disk,
    installTool: !!card.disk && !toolAvailable,
    unavailable: card.status === "unavailable",
    lacksMetrics: !!card.latest && lacksMetrics(card.latest),
  };
}

/** What is wrong with the disk index; null while it is healthy, unknown or unreadable. */
export function useUnhealthyIndex(read: () => Promise<DiskIndexStatus>, ms: number): DiskIndexHealth | null {
  const [health, setHealth] = useState<DiskIndexHealth | null>(null);
  useVisiblePoll(read, ms, (outcome) => setHealth(outcome.ok && outcome.value.health?.state === "unhealthy" ? outcome.value.health : null));
  return health;
}
