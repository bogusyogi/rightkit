// The rules behind the host's service rows: how a background process status is read, the list of devices a paste can go to,
// and how a stored history is counted and sized. The host owns the rows, the commands and every word.
import { useEffect, useState } from "react";

export type ProcessStatus = {
  /** Retry is offered: the status is latched, stalled or paused. */
  retry: boolean;
  /** The engine restart is offered rather than a plain retry: the status is stalled or paused. */
  restart: boolean;
  kind: "latched" | "stalled" | "paused" | "word";
  /** The detail after the `latched:`, `stalled:` or `paused:` prefix, or the raw status for a plain word. */
  detail: string;
};

/** Reads a background process status. A `latched:`, `stalled:` or `paused:` prefix plus a detail offers the retry. */
export function processStatus(status: string): ProcessStatus {
  const prefix = (["latched", "stalled", "paused"] as const).find((p) => status.startsWith(`${p}:`));
  if (!prefix) return { retry: false, restart: false, kind: "word", detail: status };
  return { retry: true, restart: prefix !== "latched", kind: prefix, detail: status.slice(prefix.length + 1) };
}

/** The status itself when it is in one of `phases`, else undefined. */
export const phaseProblem = (status: string, phases: readonly Exclude<ProcessStatus["kind"], "word">[]): string | undefined =>
  phases.some((phase) => status.startsWith(`${phase}:`)) ? status : undefined;

export interface DeviceChoice {
  deviceId: string;
  name?: string;
}

/** The paste target choices: the automatic choice, every known device, and the stored id when it is no longer known. */
export function deviceOptions(devices: readonly DeviceChoice[], value: string, automatic: string) {
  const known = devices.some((d) => d.deviceId === value);
  return [
    { value: "", label: automatic },
    ...devices.map((d) => ({ value: d.deviceId, label: d.name || d.deviceId })),
    ...(value && !known ? [{ value, label: value }] : []),
  ];
}

/** The list of devices, loaded once when the row opens; a failed load leaves the list empty. */
export function useDeviceList(read: () => Promise<DeviceChoice[]>): DeviceChoice[] {
  const [devices, setDevices] = useState<DeviceChoice[]>([]);
  useEffect(() => {
    let live = true;
    read().then((found) => { if (live) setDevices(found); }).catch(() => {});
    return () => { live = false; };
  }, []);
  return devices;
}

/** The count and the size of a stored history, as the words the row shows. */
export function historySummary(count: number, bytes: number, labels: {
  itemSingular: string;
  itemPlural: string;
  sizeMB: (amount: string) => string;
  sizeUnderOne: string;
}) {
  const items = `${count} ${count === 1 ? labels.itemSingular : labels.itemPlural}`;
  const size = labels.sizeMB(bytes < 1024 * 1024 && bytes > 0 ? labels.sizeUnderOne : (bytes / (1024 * 1024)).toFixed(bytes < 10 * 1024 * 1024 ? 1 : 0));
  return { items, size };
}

/** How a privileged helper is registered with the system. */
export type HelperRegistration = "notRegistered" | "requiresApproval" | "enabled" | "notFound";

/** `on` also while the system waits for the approval. */
export const helperState = (helper: HelperRegistration | undefined): { on: boolean; level: "ok" | "warn" | "off" } =>
  helper === "enabled" ? { on: true, level: "ok" } : helper === "requiresApproval" ? { on: true, level: "warn" } : { on: false, level: "off" };
