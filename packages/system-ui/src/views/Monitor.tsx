import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Badge, Button, ConfirmDialog, Input, SegmentedControl, useShortcuts } from "@rightkit/react-shell/react";
import { ArrowDown, ArrowUp, ChevronDown, ChevronRight } from "lucide-react";
import { api, bytes, isWindows, type ProcessInspection, type ProcessRow, type Status } from "../api.js";
import { AreaChart, levelColor, type Series } from "../components/Chart.js";
import { memPercent, useMetrics, type Sample } from "../metrics.js";
import { clearVisibleInterval, visibleInterval } from "../visible.js";
import { useActivityLease } from "../activityLease.js";
import { processHistoryKey, recordProcessHistory, type ProcessSample } from "../processHistory.js";
import { dateLocale, useSystemLabels, type SystemLabels } from "../labels.js";

type Level = "ok" | "warn" | "bad";
type SortKey = "memory" | "cpu" | "gpu" | "name" | "threads" | "started";
type SortDir = "asc" | "desc";

const SORTS: { key: SortKey; defaultDir: SortDir }[] = [
  { key: "memory", defaultDir: "desc" },
  { key: "cpu", defaultDir: "desc" },
  { key: "gpu", defaultDir: "desc" },
  { key: "name", defaultDir: "asc" },
  { key: "threads", defaultDir: "desc" },
  { key: "started", defaultDir: "desc" },
];

const PROTECTED_NAMES = new Set([
  "kernel_task", "windowserver", "launchd", "loginwindow",
  "secure system", "system", "system idle process", "system interrupts", "registry", "memory compression",
]);

interface InspectState {
  row: ProcessRow;
  result: ProcessInspection | null;
  error: string | null;
  loading: boolean;
}

function middleTruncate(text: string, max = 72): string {
  if (text.length <= max) return text;
  const keep = max - 1;
  const head = Math.ceil(keep / 2);
  const tail = Math.floor(keep / 2);
  return `${text.slice(0, head)}…${text.slice(text.length - tail)}`;
}

export interface SystemReadings {
  network?: { interface: string; kind: string; down: number; up: number };
  battery?: {
    percent: number;
    charging: boolean;
    cycles?: number;
    health?: number;
    celsius?: number;
    watts?: number;
    minutes?: number;
    toFull?: boolean;
  };
  fans?: { name: string; rpm?: number; percent?: number }[];
  temperatures?: { name: string; celsius: number }[];
}

function pressureLevel(pressure: string): Level {
  const s = pressure.toLowerCase();
  if (/critical|urgent/.test(s)) return "bad";
  if (/warn|elevated/.test(s)) return "warn";
  return "ok";
}

function isSystem(p: ProcessRow, ownProcessNames: readonly string[]): boolean {
  const n = p.name.toLowerCase();
  return !p.can_act || p.refusal != null || PROTECTED_NAMES.has(n) || ownProcessNames.includes(n);
}

function matchesQuery(p: ProcessRow, q: string): boolean {
  if (p.name.toLowerCase().includes(q)) return true;
  if ((p.bundle_id ?? "").toLowerCase().includes(q)) return true;
  return p.members.some((m) => m.name.toLowerCase().includes(q));
}

function sortValue(p: ProcessRow, sort: SortKey): number | string | null {
  switch (sort) {
    case "cpu":
      return p.cpu_usage_percent;
    case "gpu":
      return p.gpu_percent ?? null;
    case "name":
      return p.name;
    case "threads":
      return p.threads;
    case "started":
      return p.started_at;
    default:
      return p.memory_bytes;
  }
}

function comparator(sort: SortKey, dir: SortDir): (a: ProcessRow, b: ProcessRow) => number {
  return (a, b) => {
    const x = sortValue(a, sort);
    const y = sortValue(b, sort);
    if (x == null || y == null) return x == null && y == null ? 0 : x == null ? 1 : -1;
    const order =
      typeof x === "string" && typeof y === "string"
        ? x.localeCompare(y, undefined, { sensitivity: "base" })
        : Number(x) - Number(y);
    return dir === "asc" ? order : -order;
  };
}

function ageText(t: SystemLabels, startedAt: number | null, nowSeconds: number): string {
  if (startedAt == null) return t.monitor.unknownLower;
  const seconds = Math.max(0, nowSeconds - startedAt);
  if (seconds < 60) return t.monitor.justNow;
  if (seconds < 3600) return t.monitor.ageMinutes(Math.floor(seconds / 60));
  if (seconds < 86400) return t.monitor.ageHours(Math.floor(seconds / 3600));
  return t.monitor.ageDays(Math.floor(seconds / 86400));
}

function startedTitle(t: SystemLabels, startedAt: number | null): string {
  return startedAt == null ? t.monitor.startTimeUnknown : new Date(startedAt * 1000).toLocaleString(dateLocale());
}

function SortHead({
  label,
  column,
  sort,
  dir,
  end,
  title,
  onPick,
}: {
  label: string;
  column: SortKey;
  sort: SortKey;
  dir: SortDir;
  end?: boolean;
  title?: string;
  onPick: (key: SortKey) => void;
}) {
  const active = sort === column;
  return (
    <span
      role="columnheader"
      aria-sort={active ? (dir === "asc" ? "ascending" : "descending") : "none"}
      className={end ? "mon-num" : undefined}
      title={title}
    >
      <Button variant="ghost" className="mon-sort" aria-current={active ? "true" : undefined} onClick={() => onPick(column)}>
        {label}
        {active && (dir === "asc" ? <ArrowUp size={11} aria-hidden="true" /> : <ArrowDown size={11} aria-hidden="true" />)}
      </Button>
    </span>
  );
}

export interface MonitorViewProps {
  /** Network, fan, temperature and battery readings, when the host has a source for them. */
  system: SystemReadings | null;
  /** True when that source cannot be reached. */
  sourceDown: boolean;
  /** Windows only: called every few seconds while the view is open so the host keeps reading sensors. */
  onWatchSensors?: () => void;
  /** Lower-case names of the host's own processes; they are listed as system processes. */
  ownProcessNames?: readonly string[];
}

export function MonitorView({ system, sourceDown, onWatchSensors, ownProcessNames = [] }: MonitorViewProps) {
  const t = useSystemLabels();
  useActivityLease();
  const [status, setStatus] = useState<Status | null>(null);
  const [procs, setProcs] = useState<ProcessRow[]>([]);
  const [open, setOpen] = useState<string | null>(null);
  const [notes, setNotes] = useState<Record<string, string>>({});
  const [stuck, setStuck] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState<string | null>(null);
  const [forcing, setForcing] = useState<ProcessRow | null>(null);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<SortKey>("memory");
  const [dir, setDir] = useState<SortDir>("desc");
  const [sensorsOpen, setSensorsOpen] = useState(false);
  const [inspect, setInspect] = useState<InspectState | null>(null);
  const procHistory = useRef(new Map<string, ProcessSample[]>());
  const memoryTitle = isWindows ? t.monitor.memoryTitleWindows : t.monitor.memoryTitleMac;

  const note = (key: string, text: string) => setNotes((n) => ({ ...n, [key]: text }));

  const chooseSort = (key: SortKey, fromHeader: boolean) => {
    if (fromHeader && key === sort) {
      setDir(dir === "asc" ? "desc" : "asc");
      return;
    }
    setSort(key);
    setDir(SORTS.find((s) => s.key === key)?.defaultDir ?? "desc");
  };

  const reveal = async (r: ProcessRow) => {
    if (!r.executable) return;
    try {
      await api.reveal(r.executable);
    } catch (e) {
      note(r.key, String(e));
    }
  };

  const quit = async (r: ProcessRow) => {
    setBusy(r.key);
    note(r.key, t.monitor.askingToQuit);
    try {
      const outcome = await api.quit(r);
      if (outcome === "quit") note(r.key, t.monitor.quitDone);
      else {
        note(r.key, t.monitor.stillRunningForce);
        setStuck((s) => new Set(s).add(r.key));
      }
    } catch (e) {
      note(r.key, String(e));
    } finally {
      setBusy(null);
    }
  };

  const force = async (r: ProcessRow) => {
    setForcing(null);
    setBusy(r.key);
    try {
      note(r.key, (await api.forceQuit(r)) === "quit" ? t.monitor.forceQuitDone : t.monitor.stillRunning);
    } catch (e) {
      note(r.key, String(e));
    } finally {
      setBusy(null);
    }
  };

  const readInspect = async (r: ProcessRow) => {
    try {
      const result = await api.inspectProcess(r);
      setInspect((cur) => (cur?.row.key === r.key ? { ...cur, result, error: null, loading: false } : cur));
    } catch (e) {
      setInspect((cur) => (cur?.row.key === r.key ? { ...cur, error: String(e), loading: false } : cur));
    }
  };

  const openInspect = (r: ProcessRow) => {
    setInspect({ row: r, result: null, error: null, loading: true });
    void readInspect(r);
  };

  const refreshInspect = () => {
    if (!inspect) return;
    setInspect({ ...inspect, error: null, loading: true });
    void readInspect(inspect.row);
  };

  useEffect(() => {
    if (!isWindows || !onWatchSensors) return;
    const say = () => onWatchSensors();
    say();
    const handle = visibleInterval(say, 8000);
    return () => clearVisibleInterval(handle);
  }, []);

  useEffect(() => {
    let alive = true;
    let reading = false;
    const tick = async () => {
      if (reading) return;
      reading = true;
      try {
        const [s, p] = await Promise.all([api.status(), api.processRows()]).catch(() => [null, null]);
        if (!alive) return;
        if (s) setStatus(s as Status);
        if (p) {
          setProcs(p as ProcessRow[]);
          recordProcessHistory(procHistory.current, p as ProcessRow[], Date.now());
        }
      } finally {
        reading = false;
      }
    };
    tick();
    const handle = visibleInterval(tick, 3000);
    return () => {
      alive = false;
      clearVisibleInterval(handle);
    };
  }, []);

  useShortcuts([
    {
      id: "monitor.closeInspect",
      chord: "esc",
      label: t.monitor.closeInspectLabel,
      hidden: true,
      allowInInput: true,
      allowComposing: true,
      ignoreExtraModifiers: true,
      preventDefault: false,
      when: () => inspect !== null && !forcing,
      run: () => setInspect(null),
    },
  ]);

  const topMemory = useMemo(
    () => new Set([...procs].sort((a, b) => b.memory_bytes - a.memory_bytes).slice(0, 3).map((p) => p.key)),
    [procs],
  );

  const gpuShown = useMemo(() => procs.some((p) => p.gpu_percent != null), [procs]);
  const trimmed = query.trim();
  const visible = useMemo(() => {
    const q = trimmed.toLowerCase();
    const rows = q ? procs.filter((p) => matchesQuery(p, q)) : [...procs];
    return rows.sort(comparator(sort, dir));
  }, [procs, trimmed, sort, dir]);

  if (!status) return <div className="view muted">{t.monitor.reading}</div>;

  const cpuRaw = status.cpu_usage_percent.value;
  const swapUsed = status.swap_used_bytes.value;
  const swapTotal = status.swap_total_bytes.value;
  const pressure = status.memory_pressure.value ? capitalize(status.memory_pressure.value) : null;
  const calm = !pressure || pressureLevel(pressure) === "ok";
  const leader = [...procs].sort(comparator(sort === "cpu" ? "cpu" : "memory", "desc"))[0];
  const orderText =
    sort === "name"
      ? dir === "asc" ? t.monitor.atoZ : t.monitor.zToA
      : sort === "started"
        ? dir === "desc" ? t.monitor.newestFirst : t.monitor.oldestFirst
        : dir === "desc" ? t.monitor.highestFirst : t.monitor.lowestFirst;
  const nowSeconds = Date.now() / 1000;

  const network = system?.network;
  const fanCount = (system?.fans ?? []).filter((f) => f.rpm != null || f.percent != null).length;
  const sensorCount = fanCount + (system?.temperatures?.length ?? 0) + (system?.battery ? 1 : 0);

  return (
    <div className="view monitor-view">
      <div className={`monitor-notice ${calm ? "calm" : pressureLevel(pressure ?? "")}`} role="status">
        <h2>
          {t.monitor.memoryPressure}{" "}
          {pressure ? <span className={pressureLevel(pressure)}>{pressure}</span> : t.monitor.notReported}
        </h2>
        <p>
          {leader
            ? `${leader.name} · ${sort === "cpu" ? t.monitor.cpuShare(Math.round(leader.cpu_usage_percent)) : t.monitor.memoryShare(bytes(leader.memory_bytes))}`
            : t.monitor.noProcessRows}
        </p>
      </div>

      <MonitorCharts
        cpu={cpuRaw}
        swapText={swapTotal == null ? t.monitor.swapUnknown : swapTotal === 0 ? t.monitor.noSwap : t.monitor.swapUsage(bytes(swapUsed), bytes(swapTotal))}
        network={network ? { down: network.down, up: network.up, kind: network.kind } : null}
        sourceDown={sourceDown}
      />

      {(sensorCount > 0 || isWindows) && (
        <div className="mon-sensors">
          <Button variant="ghost"
            className="mon-disclosure"
            aria-expanded={sensorsOpen}
            aria-controls="mon-sensors-list"
            onClick={() => setSensorsOpen((open) => !open)}
          >
            {sensorsOpen ? <ChevronDown size={12} aria-hidden="true" /> : <ChevronRight size={12} aria-hidden="true" />}
            <span className="mon-label">{t.monitor.sensors}</span>
            <span className="muted small">
              {sensorCount === 0
                ? t.monitor.sensorsUnavailable
                : [
                    fanCount ? t.monitor.fanCount(fanCount) : null,
                    system?.temperatures?.length ? t.monitor.temperatureCount(system.temperatures.length) : null,
                    system?.battery ? t.monitor.batteryWord : null,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
            </span>
          </Button>
          {sensorsOpen && (
            <div id="mon-sensors-list" className="mon-sensors-list">
              {sensorCount === 0 && <SensorRow label={t.monitor.sensors} value={t.monitor.sensorUnavailable} />}
              {system?.battery && (
                <SensorRow label={t.monitor.sensorBattery} value={batteryText(t, system.battery)} />
              )}
              {isWindows && sensorCount > 0 && !(system?.temperatures ?? []).some((r) => /cpu|core|package/i.test(r.name)) && (
                <SensorRow label={t.monitor.cpuTemperature} value={t.monitor.sensorUnavailable} />
              )}
              {system?.fans?.map((f, i) =>
                f.rpm != null ? (
                  <SensorRow key={`fan-${i}`} label={f.name} value={t.monitor.rpm(Math.round(f.rpm).toLocaleString())} />
                ) : f.percent != null ? (
                  <SensorRow key={`fan-${i}`} label={f.name} value={`${Math.round(f.percent)}%`} />
                ) : null
              )}
              {[...(system?.temperatures ?? [])]
                .sort((a, b) => a.name.localeCompare(b.name))
                .map((r, i) => (
                  <SensorRow key={`temp-${i}`} label={r.name} value={`${r.celsius.toFixed(1)} °C`} />
                ))}
            </div>
          )}
        </div>
      )}

      <div className="mon-toolbar">
        <Input
          type="search"
          className="mon-search"
          value={query}
          placeholder={t.monitor.searchPlaceholder}
          aria-label={t.monitor.searchPlaceholder}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape" && query) {
              e.preventDefault();
              setQuery("");
            }
          }}
        />
        <SegmentedControl
          label={t.monitor.sortBy}
          value={sort}
          options={SORTS.filter((s) => s.key !== "gpu" || gpuShown).map((s) => ({ value: s.key, label: t.monitor.sortLabels[s.key] }))}
          onChange={(key) => chooseSort(key, false)}
        />
      </div>

      <div className="mon-section">
        <h2 className="monitor-h2">{t.monitor.topConsumers}</h2>
        <span>
          {trimmed
            ? t.monitor.matching(visible.length, trimmed)
            : t.monitor.sortedBy(t.monitor.sortWords[sort], orderText)}
        </span>
        <span className="mon-legend">
          <span className="mon-dot" aria-hidden="true" />
          {t.monitor.legend}
        </span>
      </div>

      <div className="mon-list">
        <div className="mon-cols mon-head">
          <SortHead label={t.monitor.sortLabels.name} column="name" sort={sort} dir={dir} onPick={(k) => chooseSort(k, true)} />
          <SortHead label={t.monitor.cpuPercent} column="cpu" sort={sort} dir={dir} end onPick={(k) => chooseSort(k, true)} />
          <SortHead
            label={t.monitor.sortLabels.memory}
            column="memory"
            sort={sort}
            dir={dir}
            end
            title={memoryTitle}
            onPick={(k) => chooseSort(k, true)}
          />
          <SortHead label={t.monitor.sortLabels.threads} column="threads" sort={sort} dir={dir} end onPick={(k) => chooseSort(k, true)} />
          <SortHead label={t.monitor.sortLabels.started} column="started" sort={sort} dir={dir} end onPick={(k) => chooseSort(k, true)} />
          <span className="mon-num">{t.monitor.actions}</span>
        </div>

        {visible.length === 0 && (
          <div className="mon-empty muted">
            {trimmed ? t.monitor.noMatch(trimmed) : t.monitor.noProcessesYet}
          </div>
        )}

        {visible.map((p) => {
          const system = isSystem(p, ownProcessNames);
          const expanded = open === p.key;
          const hasMembers = p.members.length > 1;
          const reasons: string[] = [];
          if (p.cpu_usage_percent > 90) reasons.push(t.monitor.reasonAboveCpu);
          if (topMemory.has(p.key)) reasons.push(t.monitor.reasonTopMemory);
          const reasonText = reasons.join(", ");
          const isStuck = stuck.has(p.key);
          const title = p.refusal ?? p.app_path ?? p.name;

          return (
            <div key={p.key} className="mon-group">
              <div className="mon-cols mon-row">
                <div className="mon-name">
                  {reasons.length > 0 && (
                    <span className="mon-dot" role="img" aria-label={reasonText} title={reasonText} />
                  )}
                  {hasMembers ? (
                    <Button variant="ghost"
                      className="mon-disclosure"
                      aria-expanded={expanded}
                      aria-controls={`mon-members-${p.key}`}
                      title={title}
                      onClick={() => setOpen(expanded ? null : p.key)}
                    >
                      {expanded ? <ChevronDown size={12} aria-hidden="true" /> : <ChevronRight size={12} aria-hidden="true" />}
                      <span className="mon-label">{p.name}</span>
                    </Button>
                  ) : (
                    <span className="mon-label" title={title}>
                      {p.name}
                    </span>
                  )}
                  {system && <Badge>{t.monitor.system}</Badge>}
                  <span className="muted small monitor-meta">
                    {t.monitor.processCount(p.members.length)} · {system ? t.monitor.protectedSystemProcess : t.monitor.running}
                  </span>
                </div>
                <span className="mon-num">
                  {Math.round(p.cpu_usage_percent)}%
                  {p.gpu_percent != null && (
                    <span className="muted small" title={t.monitor.gpuShareTitle}>
                      {t.monitor.gpuShare(Math.round(p.gpu_percent))}
                    </span>
                  )}
                </span>
                <span className="mon-num">{bytes(p.memory_bytes)}</span>
                <span className={p.threads == null ? "mon-num muted" : "mon-num"}>{p.threads ?? t.monitor.unknownLower}</span>
                <span className={p.started_at == null ? "mon-num muted" : "mon-num"} title={startedTitle(t, p.started_at)}>
                  {ageText(t, p.started_at, nowSeconds)}
                </span>
                <span className="mon-actions">
                  <span
                    title={
                      p.executable == null
                        ? t.monitor.executableUnknown
                        : isWindows
                          ? t.monitor.showInExplorer
                          : t.monitor.showInFinder
                    }
                  >
                    <Button size="sm" variant="ghost" disabled={p.executable == null} onClick={() => reveal(p)}>
                      {t.monitor.reveal}
                    </Button>
                  </span>
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-label={t.monitor.inspectAria(p.name)}
                    aria-expanded={inspect?.row.key === p.key}
                    onClick={() => (inspect?.row.key === p.key ? setInspect(null) : openInspect(p))}
                  >
                    {t.monitor.inspect}
                  </Button>
                  {!system && p.can_act && (
                    <>
                      <Button size="sm" variant="secondary" disabled={busy === p.key} onClick={() => quit(p)}>
                        {t.monitor.quit}
                      </Button>
                      <span className={isStuck ? undefined : "mon-danger"}>
                        <Button
                          size="sm"
                          variant={isStuck ? "danger" : "ghost"}
                          disabled={busy === p.key}
                          onClick={() => setForcing(p)}
                        >
                          {t.monitor.forceQuit}
                        </Button>
                      </span>
                    </>
                  )}
                </span>
              </div>
              {notes[p.key] && <div className="mon-note muted small">{notes[p.key]}</div>}
              {inspect?.row.key === p.key && (
                <InspectPanel
                  state={inspect}
                  samples={procHistory.current.get(processHistoryKey(inspect.row)) ?? []}
                  onRefresh={refreshInspect}
                  onClose={() => setInspect(null)}
                />
              )}
              {expanded && hasMembers && (
                <div id={`mon-members-${p.key}`}>
                  {p.members.map((m) => (
                    <div key={`${m.identity.pid}-${m.identity.start_time}`} className="mon-cols mon-member">
                      <span className="mon-label muted">{m.name}</span>
                      <span className="mon-num muted small">{Math.round(m.cpu_usage_percent)}%</span>
                      <span className="mon-num">{bytes(m.memory_bytes)}</span>
                      <span className="mon-num muted small">{m.threads ?? t.monitor.unknownLower}</span>
                      <span className="mon-num muted small" title={startedTitle(t, m.started_at)}>
                        {ageText(t, m.started_at, nowSeconds)}
                      </span>
                      <span />
                    </div>
                  ))}
                </div>
              )}
            </div>
          );
        })}
      </div>

      <p className="caption muted small">{t.monitor.cpuCaption}</p>

      {forcing && (
        <ConfirmDialog
          danger
          title={t.monitor.forceQuitTitle(forcing.name)}
          description={t.monitor.forceQuitDescription}
          confirmLabel={t.monitor.forceQuit}
          onConfirm={() => force(forcing)}
          onCancel={() => setForcing(null)}
        />
      )}
    </div>
  );
}

function InspectPanel({
  state,
  samples,
  onRefresh,
  onClose,
}: {
  state: InspectState;
  samples: ProcessSample[];
  onRefresh: () => void;
  onClose: () => void;
}) {
  const t = useSystemLabels();
  const { row, result, error, loading } = state;
  const ports = result?.listening ?? null;
  const files = result?.open_files ?? null;
  const connections = result?.connections ?? null;
  const unknownText = result == null ? (loading ? t.monitor.reading : t.monitor.unknown) : t.monitor.unknownNoteBelow;

  return (
    <section className="mon-inspect" aria-label={t.monitor.inspectAria(row.name)}>
      <div className="mon-inspect-head">
        <div>
          <h3 className="mon-inspect-title">{row.name}</h3>
          <span className="muted small">{t.monitor.readWhenAsked}</span>
          {row.resident_bytes != null && (
            <span className="muted small">{t.monitor.inRamNow(bytes(row.resident_bytes))}</span>
          )}
        </div>
        <span className="mon-inspect-actions">
          <Button size="sm" variant="secondary" disabled={loading} onClick={onRefresh}>
            {t.monitor.refresh}
          </Button>
          <Button size="sm" variant="ghost" onClick={onClose}>
            {t.monitor.close}
          </Button>
        </span>
      </div>
      {error && (
        <div className="mon-note small" role="alert">
          {error}
        </div>
      )}
      <div className="mon-inspect-grid">
        <div>
          <h4 className="mon-inspect-h">{t.monitor.listeningPorts}</h4>
          {ports == null ? (
            <p className="muted small">{unknownText}</p>
          ) : ports.length === 0 ? (
            <p className="muted small">{t.monitor.noListeningPorts}</p>
          ) : (
            <ul className="mon-inspect-list" aria-label={t.monitor.listeningPorts}>
              {ports.map((p) => (
                <li key={`${p.protocol}-${p.family}-${p.address}-${p.port}`} className="mon-inspect-port">
                  <span className="mon-num">{p.port}</span>
                  <span>{p.protocol.toUpperCase()}</span>
                  <span className="muted" title={p.address}>
                    {p.family}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </div>
        <div>
          <h4 className="mon-inspect-h">{t.monitor.openFiles}</h4>
          {files == null ? (
            <p className="muted small">{unknownText}</p>
          ) : files.length === 0 ? (
            <p className="muted small">{t.monitor.noOpenFiles}</p>
          ) : (
            <ul className="mon-inspect-list" aria-label={t.monitor.openFiles}>
              {files.map((path) => (
                <li key={path} className="mon-inspect-path" title={path}>
                  {middleTruncate(path)}
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>
      <div>
        <h4 className="mon-inspect-h">{t.monitor.networkHosts}</h4>
        {connections == null ? (
          <p className="muted small">{unknownText}</p>
        ) : connections.length === 0 ? (
          <p className="muted small">{t.monitor.noConnections}</p>
        ) : (
          <ul className="mon-inspect-list" aria-label={t.monitor.networkHosts}>
            {connections.map((c) => (
              <li key={`${c.protocol}-${c.remote_address}-${c.remote_port}`} className="mon-inspect-port">
                <span className="mon-num" title={t.monitor.addressTitle}>
                  {c.remote_address}
                </span>
                <span>{c.remote_port}</span>
                <span className="muted">{c.protocol.toUpperCase()}</span>
              </li>
            ))}
          </ul>
        )}
      </div>
      {isWindows ? (
        <p className="muted small">
          {row.gpu_percent == null
            ? t.monitor.gpuUnavailableWindows
            : t.monitor.gpuBusiest(Math.round(row.gpu_percent))}
        </p>
      ) : (
        <p className="muted small">
          {t.monitor.gpuUnavailableMac}
        </p>
      )}
      <ProcessHistory samples={samples} />
      {result && result.notes.length > 0 && (
        <ul className="mon-inspect-notes muted small">
          {result.notes.map((text) => (
            <li key={text}>{text}</li>
          ))}
        </ul>
      )}
    </section>
  );
}

function ProcessHistory({ samples }: { samples: ProcessSample[] }) {
  const t = useSystemLabels();
  const diskSamples = samples.flatMap((s) => (s.disk == null ? [] : [s.disk]));
  return (
    <div className="mon-history">
      <div className="mon-inspect-head">
        <h4 className="mon-inspect-h">{t.monitor.history}</h4>
        <span className="muted small">{t.monitor.historySince}</span>
      </div>
      {samples.length < 2 ? (
        <p className="muted small">{t.monitor.collecting}</p>
      ) : (
        <div className="mon-spark-grid">
          <HistoryLine title={t.monitor.metricCpu} values={samples.map((s) => s.cpu)} format={(v) => `${Math.round(v)}%`} />
          <HistoryLine title={t.monitor.metricMemory} values={samples.map((s) => s.memory)} format={bytes} />
          {diskSamples.length >= 2 && (
            <HistoryLine
              title={isWindows ? t.monitor.metricIo : t.monitor.metricDiskIo}
              values={diskSamples}
              format={(v) => `${bytes(v)}/s`}
            />
          )}
        </div>
      )}
    </div>
  );
}

function HistoryLine({ title, values, format }: { title: string; values: number[]; format: (v: number) => string }) {
  const t = useSystemLabels();
  return (
    <div className="mon-spark-cell">
      <div className="mon-spark-head">
        <span>{title}</span>
        <span className="mon-spark-now">{format(values[values.length - 1])}</span>
      </div>
      <Sparkline values={values} label={t.monitor.historyLabel(title, values.length)} />
      <div className="mon-spark-range muted small">
        {t.monitor.minMax(format(Math.min(...values)), format(Math.max(...values)))}
      </div>
    </div>
  );
}

function Sparkline({ values, label }: { values: number[]; label: string }) {
  const width = 160;
  const height = 32;
  const top = Math.max(...values);
  const step = values.length > 1 ? width / (values.length - 1) : width;
  const points = values
    .map((v, i) => {
      const y = top > 0 ? height - 1 - (v / top) * (height - 2) : height - 1;
      return `${(i * step).toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
  return (
    <svg className="chart-spark mon-spark" viewBox={`0 0 ${width} ${height}`} preserveAspectRatio="none" role="img" aria-label={label}>
      <polyline className="chart-line" points={points} />
    </svg>
  );
}

function SensorRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="mon-sensor">
      <span className="mon-label">{label}</span>
      <span>{value}</span>
    </div>
  );
}

function batteryText(t: SystemLabels, b: NonNullable<SystemReadings["battery"]>): string {
  const parts = [`${b.percent}%`, b.charging ? t.monitor.charging : null];
  if (b.cycles != null) parts.push(t.monitor.cycles(b.cycles));
  if (b.health != null) parts.push(t.monitor.health(Math.round(b.health * 100)));
  if (b.watts != null) parts.push(`${b.watts < 0 ? "-" : "+"}${Math.abs(b.watts).toFixed(1)} W`);
  if (b.celsius != null) parts.push(`${b.celsius.toFixed(1)} °C`);
  if (b.minutes != null) {
    const h = Math.floor(b.minutes / 60);
    const m = b.minutes % 60;
    const span = h > 0 ? t.monitor.durationHours(h, m) : t.monitor.durationMinutes(m);
    parts.push(b.toFull ? t.monitor.timeToFull(span) : t.monitor.timeToEmpty(span));
  }
  return parts.filter(Boolean).join(" · ");
}

const capitalize = (s: string) => s.charAt(0).toUpperCase() + s.slice(1).toLowerCase();

const RANGES = [5, 15, 30];

function MonitorCharts({
  cpu: cpuNow,
  swapText,
  network: net,
  sourceDown,
}: {
  cpu: number | null;
  swapText: string;
  network: { down: number; up: number; kind: string } | null;
  sourceDown: boolean;
}) {
  const t = useSystemLabels();
  const { samples, latest } = useMetrics();
  const [minutes, setMinutes] = useState(15);
  const times = useMemo(() => samples.map((s) => s.ts), [samples]);
  const column = (pick: (s: Sample) => number | null): (number | null)[] => samples.map(pick);

  const cpu: Series[] = [{ label: t.monitor.metricCpu, color: levelColor(latest?.cpu ?? 0), values: column((s) => s.cpu) }];
  const memory: Series[] = [
    { label: t.monitor.metricMemory, color: levelColor(latest ? memPercent(latest) : 0), values: column((s) => s.memUsed) },
    { label: t.monitor.metricSwap, color: "var(--rk-ink-2)", values: column((s) => s.swapUsed), dashed: true },
  ];
  const network: Series[] = [
    { label: t.monitor.down, color: "var(--rk-accent)", values: column((s) => s.netDown) },
    { label: t.monitor.up, color: "var(--rk-ink-2)", values: column((s) => s.netUp), dashed: true },
  ];
  const rate = (v: number) => `${bytes(v)}/s`;
  const memTop = latest?.memTotal ?? 0;

  return (
    <section className="monitor-charts" aria-label={t.monitor.history}>
      <div className="monitor-charts-head">
        <h2 className="monitor-h2">{t.monitor.historyHeading(minutes)}</h2>
        <SegmentedControl
          label={t.monitor.timeRange}
          value={String(minutes)}
          options={RANGES.map((m) => ({ value: String(m), label: t.monitor.minutesOption(m) }))}
          onChange={(v) => setMinutes(Number(v))}
        />
      </div>
      {samples.length < 2 ? (
        <div className="monitor-waiting muted">{t.monitor.collectingReadings}</div>
      ) : (
        <div className="monitor-charts-grid">
          <ChartCard title={t.monitor.systemCpu} now={cpuNow != null ? `${Math.round(cpuNow)}%` : latest ? `${Math.round(latest.cpu)}%` : "—"} extra={t.monitor.allCores}>
            <AreaChart label={t.monitor.metricCpu} times={times} series={cpu} rangeMs={minutes * 60_000} max={100} format={(v) => `${Math.round(v)}%`} height={36} />
          </ChartCard>
          <ChartCard
            title={t.monitor.memoryUsed}
            now={latest ? `${bytes(latest.memUsed)} / ${bytes(latest.memTotal)}` : "—"}
            legend={memory}
            extra={swapText}
          >
            <AreaChart label={t.monitor.metricMemory} times={times} series={memory} rangeMs={minutes * 60_000} max={memTop || undefined} format={(v) => bytes(v)} height={36} />
          </ChartCard>
          <ChartCard
            title={t.monitor.network}
            now={latest?.netDown != null ? `↓ ${rate(latest.netDown)}` : net ? `↓ ${rate(net.down)}` : "—"}
            legend={network}
            extra={latest?.netUp != null ? `↑ ${rate(latest.netUp)}` : net ? `↑ ${rate(net.up)} · ${net.kind}` : sourceDown ? t.monitor.sourceNotRunning : t.monitor.noActiveInterface}
          >
            <AreaChart label={t.monitor.network} times={times} series={network} rangeMs={minutes * 60_000} minTop={100_000} format={rate} height={36} />
          </ChartCard>
        </div>
      )}
    </section>
  );
}

function ChartCard({
  title,
  now,
  extra,
  legend,
  children,
}: {
  title: string;
  now: string;
  extra?: string;
  legend?: Series[];
  children: ReactNode;
}) {
  return (
    <div className="monitor-chart-card">
      <div className="monitor-chart-head">
        <span>{title}</span>
        <span className="monitor-chart-now">{now}</span>
        {extra && <span>{extra}</span>}
      </div>
      {children}
      {legend && (
        <div className="monitor-legend" aria-hidden="true">
          {legend.map((s) => (
            <span key={s.label}>
              <i className={s.dashed ? "dashed" : undefined} style={{ borderTopColor: s.color }} />
              {s.label}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}
