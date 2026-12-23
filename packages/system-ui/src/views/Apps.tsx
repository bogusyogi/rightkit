import { useEffect, useMemo, useRef, useState } from "react";
import { Button, Checkbox, ConfirmDialog, Notice, SegmentedControl, Input, ProgressBar } from "@rightkit/react-shell/react";
import { systemHost } from "../host.js";
import { AppWindow, ChevronLeft, Search } from "lucide-react";
import {
  ago,
  api,
  appsApi,
  bytes,
  isWindows,
  type AppEntry,
  type AppUpdate,
  type BackgroundEntry,
  type LeftoverPart,
  type RelatedItem,
  type StartupItem,
  type StartupReport,
  type UninstallResult,
  type UpdateJob,
} from "../api.js";
import { readKept, writeKept } from "../kept.js";
import { upTo } from "./storageEstimate.js";
import { dateLocale, useSystemLabels, type SystemLabels } from "../labels.js";

const DAY = 86_400;
const UNUSED_DAYS = 90;
const KEPT_APP = "apps.open";
const KEPT_PICKED = "apps.picked";
interface KeptPicked {
  app: string;
  picked: string[];
  touched: string[];
}
const KEPT_PENDING = "apps.pending";
interface PendingUninstall {
  path: string;
  name: string;
  result: UninstallResult;
}

type AppFilter = "all" | "unused" | "updates";

function lastUsedText(t: SystemLabels, epoch: number | null): string {
  if (epoch == null) return t.apps.unknown;
  const days = Math.floor((Date.now() / 1000 - epoch) / DAY);
  if (days <= 0) return t.apps.today;
  if (days === 1) return t.apps.yesterday;
  if (days < 60) return t.apps.daysAgo(days);
  return t.apps.monthsAgo(Math.floor(days / 30));
}

function byPath(apps: AppUpdate[]): Record<string, AppUpdate> {
  return Object.fromEntries(apps.map((a): [string, AppUpdate] => [a.path, a]));
}

interface Retained {
  picked: Set<string>;
  touched: Set<string>;
}

function upsertApp(list: AppEntry[], row: AppEntry): AppEntry[] {
  const index = list.findIndex((a) => a.path === row.path);
  if (index < 0) return [...list, row];
  const next = list.slice();
  next[index] = row;
  return next;
}

export function Apps() {
  const t = useSystemLabels();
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
  const retained = useRef(new Map<string, Retained>());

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
    setJob(path, { path, state: "running", message: t.apps.starting });
    appsApi
      .update(path)
      .then((outcome) => {
        if (outcome === "running") return;
        setJob(path, {
          path,
          state: "done",
          message: outcome === "store" ? t.apps.openedInAppStore : t.apps.openedUseUpdater,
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

  if (open) {
    return (
      <Detail
        key={open.path}
        app={open}
        update={updates[open.path]}
        job={jobs[open.path]}
        retained={retained.current}
        onStartUpdate={() => startUpdate(open.path)}
        onUninstalled={(r) => keepFailed(open, r)}
        onBack={() => {
          openApp(null);
          refreshList();
        }}
      />
    );
  }

  const largest = Math.max(1, ...shown.map((a) => a.size_bytes));
  const filtered = query.trim() !== "" || filter !== "all";

  return (
    <div className="view ck-apps">
      <div className="ck-apps-tools">
        <label className="ck-apps-search">
          <Search size={15} strokeWidth={1.75} aria-hidden="true" />
          <Input
            type="search"
            aria-label={t.apps.searchAria}
            placeholder={t.apps.searchPlaceholder}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </label>
        <Button size="sm" variant="secondary" disabled={refreshing} onClick={refreshList}>
          {refreshing ? t.apps.refreshing : t.apps.refresh}
        </Button>
        <Button size="sm" variant="secondary" disabled={checking} onClick={() => checkUpdates(true)}>
          {checking ? t.apps.checking : t.apps.checkUpdates}
        </Button>
      </div>
      <div className="ck-apps-filters">
        <SegmentedControl
          label={t.apps.showApps}
          value={filter}
          options={[
            { value: "all", label: t.apps.all },
            { value: "unused", label: t.apps.unusedDays(UNUSED_DAYS) },
            { value: "updates", label: updateCount > 0 ? t.apps.updatesCount(updateCount) : t.apps.updates },
          ]}
          onChange={(v) => setFilter(v as AppFilter)}
        />
        {apps.length > 0 && (
          <span className="ck-apps-summary" role="status">
            {t.apps.summary(shown.length, apps.length, bytes(shown.reduce((n, a) => n + a.size_bytes, 0)))}
            {refreshing ? t.apps.sizesUpdating : ""}
            {checking
              ? t.apps.checkingUpdates
              : updatesAt != null
                ? t.apps.updatesChecked(ago(updatesAt, t.api, dateLocale()))
                : ""}
          </span>
        )}
      </div>
      {error && (
        <div className="ck-apps-error" role="alert">
          {error}
        </div>
      )}
      {pending.map((p) => (
        <Notice key={p.path} tone="warn">
          <strong>{p.name}: {t.apps.failedAndListed(p.result.failed.length)}</strong>
          {p.result.failed.map((f) => (
            <div key={f.path} className="ck-apps-failed" title={f.path}>
              {f.path.replace(/^\/Users\/[^/]+/, "~")}: {f.error}{" "}
              <Button size="sm" variant="secondary" aria-label={t.apps.revealTarget(f.path)} onClick={() => api.reveal(f.path).catch((e) => setError(String(e)))}>
                {t.apps.reveal}
              </Button>
            </div>
          ))}
          <Button size="sm" variant="secondary" onClick={() => setPending((prev) => prev.filter((x) => x.path !== p.path))}>
            {t.apps.dismiss}
          </Button>
        </Notice>
      ))}
      <div className="ck-apps-card" tabIndex={0} aria-label={t.apps.installedAppsAria}>
        {apps.length === 0 && (refreshing || !loaded) && (
          <div className="ck-apps-state" role="status">
            <strong>{t.apps.readingApps}</strong>
            <span>{t.apps.checkingSizes}</span>
          </div>
        )}
        {apps.length === 0 && loaded && !refreshing && (
          <div className="ck-apps-state">
            <strong>{t.apps.noApplications}</strong>
            <span>{t.apps.refreshToReadAgain}</span>
          </div>
        )}
        {apps.length > 0 && shown.length === 0 && (
          <div className="ck-apps-state">
            <strong>{t.apps.noMatchingApps}</strong>
            <span>{t.apps.clearOrRefresh}</span>
            {filtered && (
              <Button
                size="sm"
                variant="secondary"
                onClick={() => {
                  setQuery("");
                  setFilter("all");
                }}
              >
                {t.apps.clearFilters}
              </Button>
            )}
          </div>
        )}
        {shown.map((a) => (
          <AppRow
            key={a.path}
            app={a}
            largest={largest}
            icon={icons[a.path]}
            update={updates[a.path]}
            job={jobs[a.path]}
            onOpen={() => openApp(a)}
            onUpdate={() => startUpdate(a.path)}
          />
        ))}
      </div>
      <details className="ck-apps-about">
        <summary>{t.apps.aboutNumbers}</summary>
        <p>
          {t.apps.aboutSizes(UNUSED_DAYS)}
          {isWindows ? t.apps.aboutRemoveWindows : t.apps.aboutRemoveMac}
        </p>
      </details>
      <StartsByItself />
    </div>
  );
}

function middle(text: string, max = 60): string {
  if (text.length <= max) return text;
  const head = Math.ceil((max - 1) / 2);
  const tail = Math.floor((max - 1) / 2);
  return `${text.slice(0, head)}…${text.slice(text.length - tail)}`;
}

function StateText({ enabled }: { enabled: boolean | null }) {
  const t = useSystemLabels();
  if (enabled === true) return <span className="ck-apps-badge ck-apps-badge--ok">{t.apps.stateOn}</span>;
  if (enabled === false) return <span className="ck-apps-badge">{t.apps.stateOff}</span>;
  return <span className="ck-apps-badge">{t.apps.unknown}</span>;
}

function StartsByItself() {
  const t = useSystemLabels();
  const [report, setReport] = useState<StartupReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const scopes: { scope: StartupItem["scope"]; label: string }[] = [
    { scope: "user", label: t.apps.scopeUser },
    { scope: "all users", label: t.apps.scopeAllUsers },
    { scope: "system", label: t.apps.scopeSystem },
  ];

  const load = () => {
    setLoading(true);
    setError(null);
    appsApi
      .startupItems()
      .then(setReport)
      .catch((e) => setError(String(e)))
      .finally(() => setLoading(false));
  };

  return (
    <details
      className="ck-apps-startup"
      onToggle={(e) => {
        if (e.currentTarget.open && report === null && !loading) load();
      }}
    >
      <summary>{t.apps.startsByItself}</summary>
      <div className="ck-apps-startup-body">
        <div className="ck-apps-startup-tools">
          <span className="ck-apps-sub" role="status">
            {loading ? t.apps.reading : report ? t.apps.itemCount(report.rows.length) : ""}
          </span>
          <Button size="sm" variant="secondary" disabled={loading} onClick={load}>
            {loading ? t.apps.reading : t.apps.refresh}
          </Button>
        </div>
        {error && (
          <div className="ck-apps-error" role="alert">
            {error}
          </div>
        )}
        {loading && !report && (
          <div className="ck-apps-state" role="status">
            <strong>{t.apps.readingStartup}</strong>
          </div>
        )}
        {report && report.rows.length === 0 && (
          <div className="ck-apps-state">
            <strong>{t.apps.nothingStarts}</strong>
            <span>{t.apps.noLaunchItems}</span>
          </div>
        )}
        {report &&
          scopes.map(({ scope, label }) => {
            const rows = report.rows.filter((r) => r.scope === scope);
            if (rows.length === 0) return null;
            return (
              <div key={scope} className="ck-apps-startup-group" role="group" aria-label={label}>
                <h3 className="ck-apps-startup-scope">{label}</h3>
                {rows.map((row, index) => (
                  <div key={`${scope}:${row.kind}:${row.name}:${index}`} className="ck-apps-startrow">
                    <span className="ck-apps-text">
                      <span className="ck-apps-name">{row.name}</span>
                      <span className="ck-apps-sub">{row.kind}</span>
                    </span>
                    <span className="ck-apps-startwhat" title={row.program ?? row.path ?? undefined}>
                      {row.program ? middle(row.program) : t.apps.notKnown}
                    </span>
                    <StateText enabled={row.enabled} />
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={!row.path}
                      title={row.path ? undefined : t.apps.noFileToReveal}
                      aria-label={t.apps.revealTarget(row.name)}
                      onClick={() => {
                        if (row.path) api.reveal(row.path).catch((e) => setError(String(e)));
                      }}
                    >
                      {t.apps.reveal}
                    </Button>
                  </div>
                ))}
              </div>
            );
          })}
        {report && report.notes.length > 0 && (
          <div className="ck-apps-note">
            {report.notes.map((note) => (
              <p key={note}>{note}</p>
            ))}
          </div>
        )}
      </div>
    </details>
  );
}

function AppIcon({ src }: { src: string | null | undefined }) {
  if (src) return <img className="ck-apps-icon" src={src} alt="" />;
  return (
    <span className="ck-apps-icon ck-apps-icon--fallback" aria-hidden="true">
      <AppWindow size={16} strokeWidth={1.75} />
    </span>
  );
}

function UpdateControl({
  update,
  job,
  onUpdate,
}: {
  update: AppUpdate | undefined;
  job: UpdateJob | undefined;
  onUpdate: () => void;
}) {
  const t = useSystemLabels();
  if (job?.state === "running") {
    return (
      <span className="ck-apps-update" role="status">
        <span className="ck-apps-status">{job.message}</span>
      </span>
    );
  }
  if (job?.state === "failed") {
    return (
      <span className="ck-apps-update" role="alert">
        <span className="ck-apps-status ck-apps-status--bad" title={job.message}>
          {t.apps.updateFailed}
        </span>
      </span>
    );
  }
  if (job?.state === "done") {
    return (
      <span className="ck-apps-update" role="status">
        <span className="ck-apps-status ck-apps-status--ok" title={job.message}>
          {job.message}
        </span>
      </span>
    );
  }
  if (update?.state === "available") {
    return (
      <span className="ck-apps-update">
        <span className="ck-apps-badge ck-apps-badge--accent">
          {update.latest_version ? t.apps.updateAvailableVersion(update.latest_version) : t.apps.updateAvailable}
        </span>
        {update.reason ? (
          <span className="ck-apps-status" title={update.reason}>
            {update.reason}
          </span>
        ) : null}
        <Button size="sm" variant="secondary" onClick={onUpdate}>
          {t.apps.update}
        </Button>
      </span>
    );
  }
  if (update?.state === "undo") {
    return (
      <span className="ck-apps-update">
        <span className="ck-apps-status" title={update.reason ?? undefined}>
          {t.apps.updatedToVersion(update.installed_version ?? "")}
        </span>
        <Button size="sm" variant="secondary" onClick={onUpdate}>
          {t.apps.undoUpdate}
        </Button>
      </span>
    );
  }
  if (update?.state === "app_store") {
    return (
      <span className="ck-apps-update">
        <Button size="sm" variant="secondary" onClick={onUpdate}>
          {t.apps.openInAppStore}
        </Button>
      </span>
    );
  }
  return null;
}

function AppRow({
  app,
  largest,
  icon,
  update,
  job,
  onOpen,
  onUpdate,
}: {
  app: AppEntry;
  largest: number;
  icon: string | null | undefined;
  update: AppUpdate | undefined;
  job: UpdateJob | undefined;
  onOpen: () => void;
  onUpdate: () => void;
}) {
  const t = useSystemLabels();
  return (
    <div className="ck-apps-row">
      <Button variant="ghost" className="ck-apps-open" onClick={onOpen} title={app.path}>
        <AppIcon src={icon} />
        <span className="ck-apps-text">
          <span className="ck-apps-name">
            {app.name}
            {app.running && <span className="ck-apps-badge ck-apps-badge--ok">{t.apps.running}</span>}
            {app.protected && <span className="ck-apps-badge">{t.apps.protected}</span>}
          </span>
          <span className="ck-apps-sub">
            {app.version ? `${app.version} · ` : ""}{t.apps.lastUsedLabel(lastUsedText(t, app.last_used))}
          </span>
        </span>
      </Button>
      <UpdateControl update={update} job={job} onUpdate={onUpdate} />
      <div className="ck-apps-size">
        {bytes(app.size_bytes)}
        <div className="ck-apps-bar" aria-hidden="true">
          <ProgressBar value={(app.size_bytes / largest) * 100} label={app.name} />
        </div>
      </div>
    </div>
  );
}

const LOCATIONS = [
  "Application",
  "User Library",
  "System Library",
  "Your app data",
  "Shared app data",
  "Installer receipt",
];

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
function Detail({
  app,
  update,
  job,
  retained,
  onStartUpdate,
  onUninstalled,
  onBack,
}: {
  app: AppEntry;
  update: AppUpdate | undefined;
  job: UpdateJob | undefined;
  retained: Map<string, Retained>;
  onStartUpdate: () => void;
  onUninstalled: (result: UninstallResult) => void;
  onBack: () => void;
}) {
  const t = useSystemLabels();
  const locationLabels: Record<string, string> = {
    Application: t.apps.locationApplication,
    "User Library": t.apps.locationUserLibrary,
    "System Library": t.apps.locationSystemLibrary,
    "Your app data": t.apps.locationYourAppData,
    "Shared app data": t.apps.locationSharedAppData,
    "Installer receipt": t.apps.locationInstallerReceipt,
  };
  const confidenceLabels: Record<string, string> = {
    exact: t.apps.confidenceExact,
    helper: t.apps.confidenceHelper,
    group: t.apps.confidenceGroup,
    prefix: t.apps.confidencePrefix,
    team: t.apps.confidenceTeam,
    name: t.apps.confidenceName,
    receipt: t.apps.confidenceReceipt,
    install: t.apps.confidenceInstall,
    publisher: t.apps.confidencePublisher,
  };
  const [items, setItems] = useState<Map<string, RelatedItem>>(() => new Map([[app.path, bundleRow(app, t.apps.bundleReason)]]));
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
  const total = pickedVisible.reduce((n, i) => n + i.size_bytes, 0);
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


  const reveal = (path: string) => {
    api.reveal(path).catch((e) => setError(String(e)));
  };

  const group = (location: string) => {
    const rows = visible.filter((i) => i.location === location);
    if (rows.length === 0) return null;
    const paths = rows.map((i) => i.path);
    const allOn = paths.every((p) => picked.has(p));
    return (
      <section key={location} className="ck-apps-group" aria-label={locationLabels[location]}>
        <div className="ck-apps-group-head">
          <span>
            {locationLabels[location]} <span className="muted">· {rows.length} · {bytes(rows.reduce((n, i) => n + i.size_bytes, 0))}</span>
          </span>
          {rows.length > 1 && (
            <Button size="sm" variant="secondary" disabled={busy} onClick={() => set(paths, !allOn)}>
              {allOn ? t.apps.deselectGroup : t.apps.selectGroup}
            </Button>
          )}
        </div>
        {rows.map((i) => (
          <div
            key={i.path}
            className="ck-apps-item"
            title={i.path}
            onClick={(e) => {
              if (busy || (e.target as HTMLElement).closest("button, .rk-check")) return;
              set([i.path], !picked.has(i.path));
            }}
          >
            <Checkbox
              checked={picked.has(i.path)}
              disabled={busy}
              onChange={(on) => set([i.path], on)}
              label={<span className="ov-vh">{t.apps.selectPath(i.path.replace(/^\/Users\/[^/]+/, "~"))}</span>}
            />
            <span className="ck-apps-item-main">
              <span className="ck-apps-path">{i.path.replace(/^\/Users\/[^/]+/, "~")}</span>
              <span className="ck-apps-sub">{i.reason}</span>
              <span className="ck-apps-tags">
                <span className="ck-apps-badge">{t.apps.match(confidenceLabels[i.confidence] ?? i.confidence)}</span>
                {i.admin && <span className="ck-apps-badge ck-apps-badge--warn">{t.apps.adminRequired}</span>}
                {!i.preselected && <span className="ck-apps-badge ck-apps-badge--warn">{t.apps.reviewBeforeMoving}</span>}
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={!i.path}
                  title={i.path ? undefined : t.apps.noFileToReveal}
                  aria-label={t.apps.revealTarget(i.path)}
                  onClick={() => reveal(i.path)}
                >
                  {t.apps.reveal}
                </Button>
              </span>
            </span>
            <span className="ck-apps-size">{bytes(i.size_bytes)}</span>
          </div>
        ))}
      </section>
    );
  };

  return (
    <div className="view ck-apps">
      <div className="ck-apps-head">
        <Button size="sm" variant="secondary" onClick={onBack}>
          <span className="ck-apps-back">
            <ChevronLeft size={14} strokeWidth={1.75} aria-hidden="true" />
            {t.apps.backToApps}
          </span>
        </Button>
        <div className="ck-apps-head-title">
          <h2>{app.name}</h2>
          <div className="ck-apps-sub">
            {[app.version, app.bundle_id, t.apps.lastUsedLabel(lastUsedText(t, app.last_used))].filter(Boolean).join(" · ")}
          </div>
        </div>
        <UpdateControl update={update} job={job} onUpdate={onStartUpdate} />
        <Button
          size="sm"
          variant="secondary"
          disabled={!app.path}
          title={app.path ? undefined : t.apps.noEntryToReveal}
          aria-label={t.apps.revealTarget(app.name)}
          onClick={() => reveal(app.path)}
        >
          {t.apps.reveal}
        </Button>
      </div>
      {app.protected && <Notice tone="warn">{t.apps.protectedNotice(app.protected)}</Notice>}
      {app.running && !app.protected && (
        <Notice tone="warn">{t.apps.runningNotice}</Notice>
      )}
      {status === "loading" && (
        <Notice>{t.apps.findingLeftovers}</Notice>
      )}
      {leftoverError && (
        <div className="ck-apps-error" role="alert">
          {leftoverError}
        </div>
      )}
      {error && (
        <div className="ck-apps-error" role="alert">
          {error}
        </div>
      )}
      {result && (
        <Notice tone={result.failed.length > 0 ? "warn" : "ok"}>
          {isWindows
            ? `${t.apps.startedUninstaller}${result.moved.length > 0 ? t.apps.recycleBinMoved(t.apps.leftoverCount(result.moved.length), upTo(t, result.bytes_moved)) : ""}`
            : t.apps.movedToTrash(result.moved.length, upTo(t, result.bytes_moved))}
          {result.failed.length > 0 && <strong> · {t.apps.failedAndListed(result.failed.length)}</strong>}
          {result.failed.map((f) => (
            <div key={f.path} className="ck-apps-failed" title={f.path}>
              {f.path.replace(/^\/Users\/[^/]+/, "~")}: {f.error}
            </div>
          ))}
        </Notice>
      )}
      <div className="ck-apps-card" tabIndex={0} aria-label={t.apps.associatedFilesAria}>
        {LOCATIONS.map(group)}
        {background.length > 0 && (
          <div className="ck-apps-extra">
            <h3>{t.apps.loginBackground}</h3>
            {background.map((b) => (
              <div key={`${b.kind}:${b.label}`} title={b.path ?? ""}>
                {b.kind} · {b.label}
              </div>
            ))}
          </div>
        )}
        {receipts.length > 0 && <div className="ck-apps-extra">{t.apps.installerPackages(receipts.join(", "))}</div>}
        <details className="ck-apps-about">
          <summary>{t.apps.aboutNumbers}</summary>
          <p>
            {t.apps.aboutMatch}
            {isWindows ? t.apps.leftoverFoldersWindows : t.apps.everythingTrash}
          </p>
        </details>
      </div>
      {!app.protected && (
        <div className="ck-apps-foot">
          <div className="ck-apps-foot-copy">
            <strong>
              {t.apps.selectedSummary(pickedVisible.length, bytes(total))}
            </strong>
            <span className="ck-apps-sub">
              {adminPicked > 0 && t.apps.needAdmin(adminPicked)}
              {app.running ? t.apps.mustQuitFirst : ""}{isWindows
                ? t.apps.footerWindows
                : t.apps.footerMac}
            </span>
          </div>
          <Button
            size="sm"
            variant="danger"
            disabled={busy || status === "loading" || pickedVisible.length === 0}
            onClick={() => setConfirm(true)}
          >
            {busy ? t.apps.working : isWindows ? t.apps.uninstall : t.apps.moveToTrash}
          </Button>
        </div>
      )}
      {confirm && (
        <ConfirmDialog
          danger
          title={isWindows ? t.apps.uninstallTitle(app.name) : t.apps.moveToTrashTitle(pickedVisible.length)}
          description={isWindows
            ? t.apps.uninstallDescription(app.name)
            : `${t.apps.moveDescription(app.name, bytes(total))}${app.running ? t.apps.quitFirstNote : ""}${adminPicked > 0 ? t.apps.rootOwnedNote : ""}`}
          confirmLabel={isWindows ? t.apps.uninstall : t.apps.moveToTrash}
          onConfirm={run}
          onCancel={() => setConfirm(false)}
        />
      )}
    </div>
  );
}
