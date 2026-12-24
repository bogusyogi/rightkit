// The logic of the Apps screen: the app list with its icons and update jobs, the uninstall of one app and the startup report.
// An app renders these hooks with its own markup and wording; the wording comes in as AppsCopy.
import { useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  appsApi,
  type AppEntry,
  type AppUpdate,
  type BackgroundEntry,
  type LeftoverPart,
  type RelatedItem,
  type StartupItem,
  type StartupReport,
  type UninstallResult,
  type UpdateJob,
} from "./api.js";
import { systemHost } from "./host.js";
import { readKept, writeKept } from "./kept.js";

const DAY = 86_400;
/** An app not used for this many days is listed under "unused". */
export const UNUSED_DAYS = 90;
const KEPT_APP = "apps.open";
const KEPT_PICKED = "apps.picked";
const KEPT_PENDING = "apps.pending";

interface KeptPicked {
  app: string;
  picked: string[];
  touched: string[];
}

/** An uninstall that left files behind, kept until the user dismisses it. */
export interface PendingUninstall {
  path: string;
  name: string;
  result: UninstallResult;
}

/** The picked and touched leftovers of one app, kept while the app is open. */
export interface RetainedSelection {
  picked: Set<string>;
  touched: Set<string>;
}

export type AppFilter = "all" | "unused" | "updates";

/** The wording the logic puts into update jobs and the bundle row. The app supplies it. */
export interface AppsCopy {
  starting: string;
  openedInAppStore: string;
  openedUseUpdater: string;
  bundleReason: string;
}

/** The places a leftover can sit, in the order the screen lists them. */
export const LOCATIONS = [
  "Application",
  "User Library",
  "System Library",
  "Your app data",
  "Shared app data",
  "Installer receipt",
];

/** Whole days since the app was last used (epoch seconds). */
export function daysSinceUse(epoch: number): number {
  return Math.floor((Date.now() / 1000 - epoch) / DAY);
}

/** How long ago an app was last used, in the unit to show; "unknown" without a date. */
export function lastUsedAge(epoch: number | null): { unit: "unknown" | "today" | "yesterday" } | { unit: "days" | "months"; count: number } {
  if (epoch == null) return { unit: "unknown" };
  const days = daysSinceUse(epoch);
  if (days <= 0) return { unit: "today" };
  if (days === 1) return { unit: "yesterday" };
  return days < 60 ? { unit: "days", count: days } : { unit: "months", count: Math.floor(days / 30) };
}

export type UpdateControlState =
  | { show: "running" | "failed" | "done"; job: UpdateJob }
  | { show: "available" | "undo" | "app_store"; update: AppUpdate }
  | null;

/** What an app's update control shows: its job while there is one, else what the update check found. */
export function updateControl(update: AppUpdate | undefined, job: UpdateJob | undefined): UpdateControlState {
  if (job?.state === "running" || job?.state === "failed" || job?.state === "done") return { show: job.state, job };
  if (update?.state === "available" || update?.state === "undo" || update?.state === "app_store") return { show: update.state, update };
  return null;
}

/** The startup rows by who they start for, in list order; a scope with no rows is left out. */
export const startupGroups = (rows: readonly StartupItem[]) =>
  (["user", "all users", "system"] as const)
    .map((scope) => ({ scope, rows: rows.filter((row) => row.scope === scope) }))
    .filter((group) => group.rows.length > 0);

/** The leftovers of each location in list order, with their total and whether all of them are picked. */
const leftoverGroups = (items: readonly RelatedItem[], picked: ReadonlySet<string>) =>
  LOCATIONS.map((location) => ({ location, rows: items.filter((i) => i.location === location) }))
    .filter((group) => group.rows.length > 0)
    .map((group) => ({
      ...group,
      paths: group.rows.map((i) => i.path),
      bytes: group.rows.reduce((n, i) => n + i.size_bytes, 0),
      allPicked: group.rows.every((i) => picked.has(i.path)),
    }));

function byPath(apps: AppUpdate[]): Record<string, AppUpdate> {
  return Object.fromEntries(apps.map((a): [string, AppUpdate] => [a.path, a]));
}

function upsertApp(list: AppEntry[], row: AppEntry): AppEntry[] {
  const index = list.findIndex((a) => a.path === row.path);
  if (index < 0) return [...list, row];
  const next = list.slice();
  next[index] = row;
  return next;
}

function bundleRow(app: AppEntry, reason: string): RelatedItem {
  return {
    path: app.path,
    label: "Application",
    location: "Application",
    exact: true,
    confidence: "exact",
    reason,
    admin: false,
    size_bytes: app.size_bytes,
    preselected: app.protected == null,
  };
}

function mergeBackground(prev: BackgroundEntry[], more: BackgroundEntry[]): BackgroundEntry[] {
  const seen = new Set(prev.map((b) => `${b.kind}:${b.label}`));
  const out = [...prev];
  for (const b of more) {
    const key = `${b.kind}:${b.label}`;
    if (!seen.has(key)) {
      seen.add(key);
      out.push(b);
    }
  }
  return out;
}

/** The list of apps: loading, search and filters, icons, update checks and update jobs, and the uninstalls that left files behind. */
export function useAppsList(copy: AppsCopy) {
  const [apps, setApps] = useState<AppEntry[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [updates, setUpdates] = useState<Record<string, AppUpdate>>({});
  const [updatesAt, setUpdatesAt] = useState<number | null>(null);
  const [checking, setChecking] = useState(false);
  const [icons, setIcons] = useState<Record<string, string | null>>({});
  const [jobs, setJobs] = useState<Record<string, UpdateJob>>({});
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<AppFilter>("all");
  const [open, setOpen] = useState<AppEntry | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<PendingUninstall[]>(() => readKept<PendingUninstall[]>(KEPT_PENDING) ?? []);
  const iconsAsked = useRef(new Set<string>());
  const retained = useRef(new Map<string, RetainedSelection>());

  const openApp = (entry: AppEntry | null) => {
    setOpen(entry);
    writeKept(KEPT_APP, entry?.path ?? null);
  };

  const refreshList = () => {
    setRefreshing(true);
    setError(null);
    appsApi.refresh().catch((e) => {
      setRefreshing(false);
      setError(String(e));
    });
  };

  const checkUpdates = (force: boolean) => {
    setChecking(true);
    appsApi.updatesRefresh(force).catch((e) => {
      setChecking(false);
      setError(String(e));
    });
  };

  const setJob = (path: string, job: UpdateJob) => setJobs((prev) => ({ ...prev, [path]: job }));

  useEffect(() => {
    writeKept(KEPT_PENDING, pending.length ? pending : null);
  }, [pending]);

  const keepFailed = (entry: AppEntry, result: UninstallResult) => {
    if (result.failed.length === 0) return;
    setPending((prev) => [
      ...prev.filter((p) => p.path !== entry.path),
      { path: entry.path, name: entry.name, result },
    ]);
  };

  const startUpdate = (path: string) => {
    setJob(path, { path, state: "running", message: copy.starting });
    appsApi
      .update(path)
      .then((outcome) => {
        if (outcome === "running") return;
        setJob(path, {
          path,
          state: "done",
          message: outcome === "store" ? copy.openedInAppStore : copy.openedUseUpdater,
        });
      })
      .catch((e) => setJob(path, { path, state: "failed", message: String(e) }));
  };

  useEffect(() => {
    const subs: Promise<() => void>[] = [
      systemHost().subscribe("apps-row", (e) => setApps((prev) => upsertApp(prev, e.payload))),
      systemHost().subscribe("apps-inventory", (e) => {
        setApps(e.payload);
        setRefreshing(false);
        setLoaded(true);
      }),
      systemHost().subscribe("apps-update-row", (e) =>
        setUpdates((prev) => ({ ...prev, [e.payload.path]: e.payload })),
      ),
      systemHost().subscribe("apps-updates-done", (e) => {
        setUpdates(byPath(e.payload.apps));
        setUpdatesAt(e.payload.checked_at);
        setChecking(false);
      }),
      systemHost().subscribe("apps-icon", (e) =>
        setIcons((prev) => ({ ...prev, [e.payload.path]: e.payload.data_url })),
      ),
      systemHost().subscribe("apps-update-job", (e) => {
        setJob(e.payload.path, e.payload);
        if (e.payload.state === "done") checkUpdates(false);
      }),
    ];
    let alive = true;
    Promise.all(subs).then(async () => {
      const saved = await appsApi.cached().catch(() => null);
      if (alive && saved && saved.apps.length > 0) setApps(saved.apps);
      if (alive) refreshList();
      if (alive) setLoaded(true);
      const savedUpdates = await appsApi.updatesCached().catch(() => null);
      if (alive && savedUpdates) {
        setUpdates(byPath(savedUpdates.apps));
        setUpdatesAt(savedUpdates.checked_at);
      }
      if (alive) checkUpdates(false);
      const first = await appsApi.initialApp();
      const target = first ?? readKept<string>(KEPT_APP);
      if (alive && target) {
        const entry = await appsApi.summary(target).catch((e) => {
          if (first) setError(String(e));
          else writeKept(KEPT_APP, null);
          return null;
        });
        if (alive && entry) openApp(entry);
      }
    });
    return () => {
      alive = false;
      subs.forEach((p) => p.then((off) => off()));
    };
  }, []);

  useEffect(() => {
    const wanted = apps.map((a) => a.path).filter((p) => !iconsAsked.current.has(p));
    if (wanted.length === 0) return;
    wanted.forEach((p) => iconsAsked.current.add(p));
    appsApi
      .icons(wanted)
      .then((ready) => setIcons((prev) => ({ ...prev, ...ready })))
      .catch(() => {});
  }, [apps]);

  const shown = useMemo(() => {
    const now = Date.now() / 1000;
    const q = query.trim().toLowerCase();
    return apps
      .filter(
        (a) =>
          (!q || a.name.toLowerCase().includes(q) || (a.bundle_id ?? "").toLowerCase().includes(q)) &&
          (filter !== "unused" || (a.last_used != null && now - a.last_used >= UNUSED_DAYS * DAY)) &&
          (filter !== "updates" || updates[a.path]?.state === "available"),
      )
      .sort((a, b) => b.size_bytes - a.size_bytes);
  }, [apps, query, filter, updates]);

  const updateCount = useMemo(
    () => apps.filter((a) => updates[a.path]?.state === "available").length,
    [apps, updates],
  );

  const largest = Math.max(1, ...shown.map((a) => a.size_bytes));
  const shownBytes = shown.reduce((n, a) => n + a.size_bytes, 0);
  const filtered = query.trim() !== "" || filter !== "all";

  return {
    apps,
    loaded,
    refreshing,
    updates,
    updatesAt,
    checking,
    icons,
    jobs,
    query,
    setQuery,
    filter,
    setFilter,
    open,
    openApp,
    error,
    setError,
    pending,
    setPending,
    shown,
    shownBytes,
    updateCount,
    largest,
    filtered,
    retained: retained.current,
    refreshList,
    checkUpdates,
    startUpdate,
    keepFailed,
  };
}

/** The leftovers of one app and what the user picks of them, with the uninstall. */
export function useAppDetail({
  app,
  retained,
  bundleReason,
  onUninstalled,
}: {
  app: AppEntry;
  retained: Map<string, RetainedSelection>;
  bundleReason: string;
  onUninstalled: (result: UninstallResult) => void;
}) {
  const [items, setItems] = useState<Map<string, RelatedItem>>(() => new Map([[app.path, bundleRow(app, bundleReason)]]));
  const [background, setBackground] = useState<BackgroundEntry[]>([]);
  const [receipts, setReceipts] = useState<string[]>([]);
  const keptPicked = useRef<KeptPicked | null>(
    (() => {
      const k = readKept<KeptPicked>(KEPT_PICKED);
      return k && k.app === app.path ? k : null;
    })(),
  );
  const [picked, setPicked] = useState<Set<string>>(
    () =>
      new Set(
        retained.get(app.path)?.picked ?? keptPicked.current?.picked ?? (app.protected == null ? [app.path] : []),
      ),
  );
  const touched = useRef(
    new Set<string>(retained.get(app.path)?.touched ?? keptPicked.current?.touched),
  );
  const [status, setStatus] = useState<"loading" | "done" | "error">("loading");
  const [leftoverError, setLeftoverError] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<UninstallResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  const mergePart = (part: LeftoverPart) => {
    setItems((prev) => {
      const next = new Map(prev);
      for (const item of part.items) {
        const old = next.get(item.path);
        if (!old || part.source === "bundle" || (item.preselected && !old.preselected)) {
          next.set(item.path, item);
        }
      }
      return next;
    });
    const auto = part.items
      .filter((i) => i.preselected && !touched.current.has(i.path))
      .map((i) => i.path);
    if (auto.length > 0) setPicked((prev) => new Set([...prev, ...auto]));
    if (part.background.length > 0) setBackground((prev) => mergeBackground(prev, part.background));
    if (part.receipts.length > 0) setReceipts((prev) => [...new Set([...prev, ...part.receipts])]);
  };

  useEffect(() => {
    const sub = systemHost().subscribe("apps-leftovers", (e) => {
      const event = e.payload;
      if (event.path !== app.path) return;
      if (event.kind === "part") {
        mergePart(event.part);
        return;
      }
      setLeftoverError(event.error);
      setStatus(event.error ? "error" : "done");
    });
    sub
      .then(() => appsApi.leftovers(app.path))
      .catch((err) => {
        setLeftoverError(String(err));
        setStatus("error");
      });
    return () => {
      sub.then((off) => off());
    };
  }, [app.path]);

  const all = [...items.values()];
  const taken = [
    app.path,
    ...all.filter((i) => i.location === "User Library" || i.location === "System Library").map((i) => i.path),
  ];
  const visible = all.filter(
    (i) => i.location !== "Installer receipt" || !taken.some((root) => i.path === root || i.path.startsWith(`${root}/`)),
  );
  const pickedVisible = visible.filter((i) => picked.has(i.path));
  const pickedBytes = pickedVisible.reduce((n, i) => n + i.size_bytes, 0);
  const adminPicked = pickedVisible.filter((i) => i.admin).length;

  const set = (paths: string[], on: boolean) => {
    for (const p of paths) touched.current.add(p);
    setPicked((prev) => {
      const next = new Set(prev);
      for (const p of paths) {
        if (on) next.add(p);
        else next.delete(p);
      }
      return next;
    });
  };

  const run = async () => {
    setConfirm(false);
    setBusy(true);
    setError(null);
    try {
      const r = await api.uninstall(app.path, app.bundle_id, pickedVisible.map((i) => i.path));
      setResult(r);
      onUninstalled(r);
      const gone = new Set(r.moved.map((m) => m.path));
      setItems((prev) => {
        const next = new Map(prev);
        for (const p of gone) next.delete(p);
        return next;
      });
      setPicked(new Set());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    retained.set(app.path, { picked, touched: touched.current });
    writeKept(KEPT_PICKED, { app: app.path, picked: [...picked], touched: [...touched.current] });
  }, [picked]);

  useEffect(() => {
    if (status !== "done") return;
    setPicked((prev) => {
      const next = new Set([...prev].filter((p) => items.has(p)));
      return next.size === prev.size ? prev : next;
    });
  }, [status]);

  return {
    background,
    receipts,
    picked,
    status,
    leftoverError,
    confirm,
    setConfirm,
    busy,
    result,
    error,
    setError,
    visible,
    groups: leftoverGroups(visible, picked),
    pickedVisible,
    pickedBytes,
    adminPicked,
    set,
    run,
  };
}

/** The startup items report, read when the section is first opened. */
export function useStartsByItself() {
  const [report, setReport] = useState<StartupReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = () => {
    setLoading(true);
    setError(null);
    appsApi
      .startupItems()
      .then(setReport)
      .catch((e) => setError(String(e)))
      .finally(() => setLoading(false));
  };

  return { report, loading, error, setError, load };
}
