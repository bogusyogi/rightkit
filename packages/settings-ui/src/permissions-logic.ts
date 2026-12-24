// The state behind a permission page: what each row's status really is once the background service's own Full Disk
// Access is counted, the system-decided list, and the reset of grants left behind by removed apps.
import { useState } from "react";

export interface Permission {
  id: string;
  title: string;
  why: string;
  status: "granted" | "needsApproval" | "off" | "unknown";
  required: boolean;
  needs?: string[];
}

export type PermissionPollOutcome<T> = { ok: true; value: T } | { ok: false; error: unknown };

/** Reads at once and then every `ms` while mounted, handing each outcome to `apply`. */
export type PermissionPoll = <T>(read: () => Promise<T>, ms: number, apply: (outcome: PermissionPollOutcome<T>) => void) => void;

export const missingRequired = (permissions: Permission[]): number =>
  permissions.filter((p) => p.required && p.status !== "granted").length;

/** What the background service itself has: `granted` or anything else; `null` until it has answered. */
export function useServiceFullDiskAccess(read: () => Promise<string>, usePoll: PermissionPoll): string | null {
  const [service, setService] = useState<string | null>(null);
  usePoll(read, 3000, (outcome) => setService(outcome.ok ? outcome.value : "unknown"));
  return service;
}

/** One row's status. `fullDiskAccessId` names the permission the background service has to hold too. */
export function permissionState(permission: Permission, fullDiskAccessId: string, service: string | null) {
  const fullDiskAccess = permission.id === fullDiskAccessId;
  const checking = fullDiskAccess && permission.status === "granted" && service === null;
  const restart = fullDiskAccess && permission.status === "granted" && service !== null && service !== "granted";
  const status: Permission["status"] = checking ? "unknown" : restart ? "needsApproval" : permission.status;
  return { fullDiskAccess, checking, restart, status, opensSettings: fullDiskAccess || status === "needsApproval" };
}

export interface SystemPermissionsClient {
  list(): Promise<Permission[]>;
  /** Open the system's own settings page for this permission. */
  open(id: string): Promise<unknown>;
}

/** Permissions the system's own settings decide. */
export function useSystemPermissions(client: SystemPermissionsClient, usePoll: PermissionPoll) {
  const [rows, setRows] = useState<Permission[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  usePoll(() => client.list(), 3000, (outcome) => {
    if (outcome.ok) { setRows(outcome.value); setError(null); }
    else setError(String(outcome.error));
  });
  const open = (id: string) => { client.open(id).catch((e) => setError(String(e))); };
  return { rows, error, open };
}

export type StaleService = { service: string; label: string };
export type StaleApp = { id: string; kind: "bundle" | "path"; services: StaleService[] };
export type ResetOutcome = { id: string; service: string; ok: boolean; message: string };

export interface StaleGrantsClient {
  scan(): Promise<StaleApp[]>;
  reset(items: { id: string; services: string[] }[]): Promise<ResetOutcome[]>;
}

export const staleGrantKey = (id: string, service: string): string => `${id}\u0000${service}`;

/** Only bundle entries are ever picked or cleared; path entries are listed for the owner to remove by hand. */
export function useStaleGrants(client: StaleGrantsClient) {
  const [apps, setApps] = useState<StaleApp[] | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [results, setResults] = useState<ResetOutcome[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const scan = () => {
    setBusy(true);
    setError(null);
    setResults(null);
    client.scan()
      .then((found) => {
        setApps(found);
        setPicked(new Set(found.filter((a) => a.kind === "bundle")
          .flatMap((a) => a.services.map((x) => staleGrantKey(a.id, x.service)))));
      })
      .catch((e) => setError(String(e)))
      .finally(() => setBusy(false));
  };

  const toggle = (k: string) => setPicked((prev) => {
    const next = new Set(prev);
    if (next.has(k)) next.delete(k); else next.add(k);
    return next;
  });

  const run = () => {
    setConfirm(false);
    if (!apps) return;
    const items = apps.filter((a) => a.kind === "bundle")
      .map((a) => ({ id: a.id, services: a.services.filter((x) => picked.has(staleGrantKey(a.id, x.service))).map((x) => x.service) }))
      .filter((i) => i.services.length > 0);
    setBusy(true);
    client.reset(items)
      .then((outcomes) => { setResults(outcomes); setApps(null); })
      .catch((e) => setError(String(e)))
      .finally(() => setBusy(false));
  };

  return {
    apps, picked, busy, confirm, setConfirm, results, error, scan, toggle, run,
    bundles: (apps ?? []).filter((a) => a.kind === "bundle"),
    paths: (apps ?? []).filter((a) => a.kind === "path"),
    cleared: results?.filter((r) => r.ok).length ?? 0,
    failed: results?.filter((r) => !r.ok) ?? [],
  };
}

/** The ways a permission is asked for; each call is the host's own command. */
export interface PermissionRequestPorts<T> {
  /** Opens that permission's Windows settings page. Absent where the page is never shown on Windows. */
  windowsSettings?(id: string): T;
  fullDiskAccess(): T;
  other(id: string): T;
}

/** Windows asks in the system's settings; Full Disk Access has its own request; the rest are asked by id. */
export function requestPermission<T>(id: string, windows: boolean, fullDiskAccessId: string, ports: PermissionRequestPorts<T>): T {
  if (windows && ports.windowsSettings) return ports.windowsSettings(id);
  return id === fullDiskAccessId ? ports.fullDiskAccess() : ports.other(id);
}
