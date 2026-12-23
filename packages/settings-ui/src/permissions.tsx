// The permission page of a desktop host: the required-permission lead line, one row per permission with its request
// button, the background service's own Full Disk Access check, the Windows list, and the reset of grants left behind by
// removed apps (bundle entries only, after a confirmation). The host owns the commands, the polling clock and every word.
import { useState, type ReactNode } from "react";
import { Button, Checkbox, ConfirmDialog } from "@rightkit/react-shell/react";
import { SettingRow, SettingsGroup } from "./primitives.js";
import { SettingsItem } from "./search.js";

export interface Permission {
  id: string;
  title: string;
  why: string;
  status: "granted" | "needsApproval" | "off" | "unknown";
  required: boolean;
  needs?: string[];
}

export interface PermissionClassNames {
  group?: string;
  rows?: string;
  row?: string;
  item?: string;
  controls?: string;
  /** The status chip; `-<status>` is added as a second class. */
  status?: string;
  /** The lead line; `toneOk` or `toneWarn` is added. */
  lead?: string;
  toneOk?: string;
  toneWarn?: string;
  sub?: string;
  foot?: string;
  line?: string;
  indent?: string;
  stale?: string;
  staleCheck?: string;
  error?: string;
}

const join = (...parts: Array<string | undefined>) => parts.filter(Boolean).join(" ");

export type PermissionPollOutcome<T> = { ok: true; value: T } | { ok: false; error: unknown };

/** Reads at once and then every `ms` while mounted, handing each outcome to `apply`. */
export type PermissionPoll = <T>(read: () => Promise<T>, ms: number, apply: (outcome: PermissionPollOutcome<T>) => void) => void;

export function PermissionLead({ permissions, labels, classNames: c = {} }: {
  permissions: Permission[];
  labels: { requiredMissing: (count: number) => string; allRequiredGranted: string };
  classNames?: PermissionClassNames;
}) {
  const missing = permissions.filter((p) => p.required && p.status !== "granted").length;
  return (
    <div className={join(c.lead, missing > 0 ? c.toneWarn : c.toneOk)} role="status">
      {missing > 0 ? labels.requiredMissing(missing) : labels.allRequiredGranted}
    </div>
  );
}

export type StaleService = { service: string; label: string };
export type StaleApp = { id: string; kind: "bundle" | "path"; services: StaleService[] };
export type ResetOutcome = { id: string; service: string; ok: boolean; message: string };

export interface StaleGrantsClient {
  scan(): Promise<StaleApp[]>;
  reset(items: { id: string; services: string[] }[]): Promise<ResetOutcome[]>;
}

export interface StaleGrantsLabels {
  searchCleanupOldApps: string;
  labelCleanupOldApps: string;
  noteCleanupOldApps: string;
  buttonWorking: string;
  buttonFindOldPermissions: string;
  noPermissionsFromRemoved: string;
  clearSelected: (count: number) => string;
  pathPermissionsNote: string;
  resultsSummary: (cleared: number, failed: number) => string;
  dialogClearOldTitle: (count: number) => string;
  dialogClearOldDescription: string;
  buttonClear: string;
}

export function StaleGrants({ client, labels: s, classNames: c = {} }: { client: StaleGrantsClient; labels: StaleGrantsLabels; classNames?: PermissionClassNames }) {
  const [apps, setApps] = useState<StaleApp[] | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [results, setResults] = useState<ResetOutcome[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const key = (id: string, service: string) => `${id}\u0000${service}`;

  const scan = () => {
    setBusy(true);
    setError(null);
    setResults(null);
    client.scan()
      .then((found) => {
        setApps(found);
        setPicked(new Set(found.filter((a) => a.kind === "bundle")
          .flatMap((a) => a.services.map((x) => key(a.id, x.service)))));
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
      .map((a) => ({ id: a.id, services: a.services.filter((x) => picked.has(key(a.id, x.service))).map((x) => x.service) }))
      .filter((i) => i.services.length > 0);
    setBusy(true);
    client.reset(items)
      .then((outcomes) => { setResults(outcomes); setApps(null); })
      .catch((e) => setError(String(e)))
      .finally(() => setBusy(false));
  };

  const bundles = (apps ?? []).filter((a) => a.kind === "bundle");
  const paths = (apps ?? []).filter((a) => a.kind === "path");
  const count = picked.size;
  const cleared = results?.filter((r) => r.ok).length ?? 0;
  const failed = results?.filter((r) => !r.ok) ?? [];

  return (
    <SettingsItem className={c.item} text={s.searchCleanupOldApps}>
      <SettingRow className={c.row} label={s.labelCleanupOldApps} description={s.noteCleanupOldApps}>
        <Button size="sm" variant="secondary" disabled={busy} onClick={scan}>
          {busy ? s.buttonWorking : s.buttonFindOldPermissions}
        </Button>
      </SettingRow>
      {error && <div className={join(c.error, c.foot)} role="alert">{error}</div>}
      {apps && apps.length === 0 && <div className={join(c.sub, c.foot)} role="status">{s.noPermissionsFromRemoved}</div>}
      {bundles.map((a) => (
        <div key={a.id} className={c.stale}>
          <strong>{a.id}</strong>
          {a.services.map((x) => (
            <Checkbox key={x.service} className={c.staleCheck} checked={picked.has(key(a.id, x.service))}
              onChange={() => toggle(key(a.id, x.service))} label={x.label} />
          ))}
        </div>
      ))}
      {bundles.length > 0 && (
        <div className={join(c.line, c.foot)}>
          <Button size="sm" variant="secondary" disabled={busy || count === 0} onClick={() => setConfirm(true)}>
            {s.clearSelected(count)}
          </Button>
        </div>
      )}
      {paths.length > 0 && (
        <div className={join(c.sub, c.foot)}>
          <div>{s.pathPermissionsNote}</div>
          {paths.map((a) => (
            <div key={a.id} className={c.indent}>{a.id}: {a.services.map((x) => x.label).join(", ")}</div>
          ))}
        </div>
      )}
      {results && (
        <div className={c.foot} role="status">
          <div>{s.resultsSummary(cleared, failed.length)}</div>
          {failed.map((r) => (
            <div key={key(r.id, r.service)} className={c.error}>{r.id} ({r.service}): {r.message}</div>
          ))}
        </div>
      )}
      {confirm && (
        <ConfirmDialog
          title={s.dialogClearOldTitle(count)}
          description={s.dialogClearOldDescription}
          confirmLabel={s.buttonClear}
          onConfirm={run}
          onCancel={() => setConfirm(false)}
        />
      )}
    </SettingsItem>
  );
}

export interface PermissionRowsClient {
  /** What the background service itself has: `granted` or anything else. */
  serviceFullDiskAccess(): Promise<string>;
  requestFullDiskAccess(): unknown;
  request(id: string): void;
}

export interface PermissionRowsLabels {
  statusChecking: string;
  statusRestartApply: string;
  statusGranted: string;
  statusNeedsApproval: string;
  statusOff: string;
  statusUnknown: string;
}

export function PermissionRows({ permissions, errors, client, usePoll, fullDiskAccessId, buttonText, needs, labels: s, classNames: c = {} }: {
  permissions: Permission[];
  errors?: Record<string, string>;
  client: PermissionRowsClient;
  usePoll: PermissionPoll;
  /** The permission the background service has to hold too; a grant it has not picked up asks for a restart. */
  fullDiskAccessId: string;
  buttonText: (permission: Permission, opensSettings: boolean) => string;
  needs?: (permission: Permission) => ReactNode;
  labels: PermissionRowsLabels;
  classNames?: PermissionClassNames;
}) {
  const [hub, setHub] = useState<string | null>(null);
  usePoll(() => client.serviceFullDiskAccess(), 3000, (outcome) => setHub(outcome.ok ? outcome.value : "unknown"));
  return (
    <>
      {permissions.map((permission) => {
        const fda = permission.id === fullDiskAccessId;
        const awaitingHub = fda && permission.status === "granted" && hub === null;
        const restart = fda && permission.status === "granted" && hub !== null && hub !== "granted";
        const status = awaitingHub ? "unknown" : restart ? "needsApproval" : permission.status;
        const text = awaitingHub ? s.statusChecking
          : restart ? s.statusRestartApply
          : status === "granted" ? s.statusGranted
          : status === "needsApproval" ? s.statusNeedsApproval
          : status === "off" ? s.statusOff : s.statusUnknown;
        const opensSettings = fda || status === "needsApproval";
        return (
          <SettingsItem key={permission.id} className={c.item} text={`${permission.title} ${permission.why}`}>
            <SettingRow className={c.row} label={permission.title} description={permission.why}>
              <span className={c.controls}>
                <span className={join(c.status, c.status && `${c.status}-${status}`)}>{text}</span>
                <Button size="sm" variant="secondary" disabled={status === "granted"}
                  onClick={() => { if (fda) void client.requestFullDiskAccess(); else client.request(permission.id); }}>
                  {buttonText(permission, opensSettings)}
                </Button>
              </span>
            </SettingRow>
            {needs?.(permission)}
            {errors?.[permission.id] && <div className={join(c.error, c.foot)} role="alert">{errors[permission.id]}</div>}
          </SettingsItem>
        );
      })}
    </>
  );
}

export interface SystemPermissionsClient {
  list(): Promise<Permission[]>;
  /** Open the system's own settings page for this permission. */
  open(id: string): Promise<unknown>;
}

/** Permissions the system's own settings decide; each row only opens that page. */
export function SystemPermissions({ client, usePoll, title, statusText, needs, footer, labels, classNames: c = {} }: {
  client: SystemPermissionsClient;
  usePoll: PermissionPoll;
  title: string;
  statusText: (permission: Permission) => string;
  needs?: (permission: Permission) => ReactNode;
  footer?: ReactNode;
  labels: { requiredMissing: (count: number) => string; allRequiredGranted: string; buttonOpenSettings: string };
  classNames?: PermissionClassNames;
}) {
  const [rows, setRows] = useState<Permission[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  usePoll(() => client.list(), 3000, (outcome) => {
    if (outcome.ok) { setRows(outcome.value); setError(null); }
    else setError(String(outcome.error));
  });
  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={title}>
      {error && <div className={join(c.error, c.foot)} role="alert">{error}</div>}
      {rows && <PermissionLead permissions={rows} labels={labels} classNames={c} />}
      {rows?.map((permission) => (
        <SettingsItem key={permission.id} className={c.item} text={`${permission.title} ${permission.why}`}>
          <SettingRow className={c.row} label={permission.title} description={permission.why}>
            <span className={c.controls}>
              <span className={join(c.status, c.status && `${c.status}-${permission.status}`)}>{statusText(permission)}</span>
              <Button size="sm" variant="secondary"
                onClick={() => { client.open(permission.id).catch((e) => setError(String(e))); }}>
                {labels.buttonOpenSettings}
              </Button>
            </span>
          </SettingRow>
          {needs?.(permission)}
        </SettingsItem>
      ))}
      {footer}
    </SettingsGroup>
  );
}
