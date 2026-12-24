import { useEffect, useMemo, useRef, useState } from "react";
import { useShortcuts } from "@rightkit/react-shell/react";
import { api, isWindows, type ProcessInspection, type ProcessRow, type Status } from "./api.js";
import { useActivityLease } from "./activityLease.js";
import { pressureLevel, type Level } from "./levels.js";
import { processHistoryKey, recordProcessHistory, type ProcessSample } from "./processHistory.js";
import { clearVisibleInterval, visibleInterval } from "./visible.js";

export type SortKey = "memory" | "cpu" | "gpu" | "name" | "threads" | "started";
export type SortDir = "asc" | "desc";

export const SORTS: { key: SortKey; defaultDir: SortDir }[] = [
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

export interface InspectState {
  row: ProcessRow;
  result: ProcessInspection | null;
  error: string | null;
  loading: boolean;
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

/** The words the hook writes into a row's note; the host supplies them in its own language. */
export interface MonitorMessages {
  askingToQuit: string;
  quitDone: string;
  stillRunningForce: string;
  forceQuitDone: string;
  stillRunning: string;
  closeInspectLabel: string;
}

export interface MonitorModelOptions {
  /** Windows only: called every few seconds while the view is open so the host keeps reading sensors. */
  onWatchSensors?: () => void;
  messages: MonitorMessages;
}

/** A process is a system process when it cannot be acted on, is refused, is protected, or is one of the host's own. */
export function isSystem(p: ProcessRow, ownProcessNames: readonly string[]): boolean {
  const n = p.name.toLowerCase();
  return !p.can_act || p.refusal != null || PROTECTED_NAMES.has(n) || ownProcessNames.includes(n);
}

export function matchesQuery(p: ProcessRow, q: string): boolean {
  if (p.name.toLowerCase().includes(q)) return true;
  if ((p.bundle_id ?? "").toLowerCase().includes(q)) return true;
  return p.members.some((m) => m.name.toLowerCase().includes(q));
}

export function sortValue(p: ProcessRow, sort: SortKey): number | string | null {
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

export function comparator(sort: SortKey, dir: SortDir): (a: ProcessRow, b: ProcessRow) => number {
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

/** The rows the table shows: the query filters by name, bundle id or member name, then the sort orders them. */
export function visibleRows(procs: ProcessRow[], query: string, sort: SortKey, dir: SortDir): ProcessRow[] {
  const q = query.trim().toLowerCase();
  const rows = q ? procs.filter((p) => matchesQuery(p, q)) : [...procs];
  return rows.sort(comparator(sort, dir));
}

/** The three processes that use the most memory. */
export function topMemoryKeys(procs: ProcessRow[]): Set<string> {
  return new Set([...procs].sort((a, b) => b.memory_bytes - a.memory_bytes).slice(0, 3).map((p) => p.key));
}

/** The process that leads the list for the sort: by CPU when the table sorts by CPU, otherwise by memory. */
export function leaderOf(procs: ProcessRow[], sort: SortKey): ProcessRow | undefined {
  return [...procs].sort(comparator(sort === "cpu" ? "cpu" : "memory", "desc"))[0];
}

/** Why a row is flagged: CPU above 90%, or one of the three largest memory users. */
export function processFlags(p: ProcessRow, topMemory: ReadonlySet<string>): { highCpu: boolean; topMemory: boolean } {
  return { highCpu: p.cpu_usage_percent > 90, topMemory: topMemory.has(p.key) };
}

const capitalize = (s: string) => s.charAt(0).toUpperCase() + s.slice(1).toLowerCase();

/** The memory pressure to show. `calm` is true when there is none or it is ok. */
export function memoryPressureReading(status: Status): { pressure: string | null; level: Level; calm: boolean } {
  const pressure = status.memory_pressure.value ? capitalize(status.memory_pressure.value) : null;
  const level: Level = pressure ? pressureLevel(pressure) : "ok";
  return { pressure, level, calm: !pressure || level === "ok" };
}

/** The fans that report a reading: revolutions where known, else a percentage. */
export function fanReadings(system: SystemReadings | null): { name: string; unit: "rpm" | "percent"; value: number }[] {
  return (system?.fans ?? []).flatMap<{ name: string; unit: "rpm" | "percent"; value: number }>((f) =>
    f.rpm != null ? [{ name: f.name, unit: "rpm" as const, value: f.rpm }]
    : f.percent != null ? [{ name: f.name, unit: "percent" as const, value: f.percent }]
    : []);
}

export const temperaturesByName = (system: SystemReadings | null): NonNullable<SystemReadings["temperatures"]> =>
  [...(system?.temperatures ?? [])].sort((a, b) => a.name.localeCompare(b.name));

/** Swap as the chart words it: not reported, none configured, or in use. */
export function swapReading(status: Status): { kind: "unknown" | "none" } | { kind: "used"; used: number | null; total: number } {
  const total = status.swap_total_bytes.value;
  if (total == null) return { kind: "unknown" };
  return total === 0 ? { kind: "none" } : { kind: "used", used: status.swap_used_bytes.value, total };
}

/** A row can be revealed when its file is known, and ended only when it is not a system process and can be acted on. */
export const processActions = (p: ProcessRow, system: boolean) => ({ canReveal: p.executable != null, canEnd: !system && p.can_act });

/** The processor load to show: the status reading, else the latest sample, else null. */
export const currentCpu = (reported: number | null, latest: { cpu: number } | null | undefined): number | null =>
  reported ?? latest?.cpu ?? null;

/** The network rates to show, the latest sample before the host's reading. `kind` names the interface only for the latter. */
export function currentNetwork(
  latest: { netDown?: number | null; netUp?: number | null } | null | undefined,
  reported: { down: number; up: number; kind: string } | null,
): { down: number | null; up: { rate: number; kind: string | null } | null } {
  return {
    down: latest?.netDown ?? reported?.down ?? null,
    up: latest?.netUp != null ? { rate: latest.netUp, kind: null } : reported ? { rate: reported.up, kind: reported.kind } : null,
  };
}

/** How many sensors the host reports: fans with a reading, temperatures and the battery. */
export function sensorCounts(system: SystemReadings | null): { fanCount: number; sensorCount: number } {
  const fanCount = (system?.fans ?? []).filter((f) => f.rpm != null || f.percent != null).length;
  return { fanCount, sensorCount: fanCount + (system?.temperatures?.length ?? 0) + (system?.battery ? 1 : 0) };
}

/** True when no temperature reading names the processor. */
export const lacksCpuTemperature = (system: SystemReadings | null): boolean =>
  !(system?.temperatures ?? []).some((r) => /cpu|core|package/i.test(r.name));

/** What a battery reading has to show; null for a part it did not report. Health is a whole percentage. */
export function batteryParts(b: NonNullable<SystemReadings["battery"]>) {
  return {
    percent: b.percent,
    charging: b.charging,
    cycles: b.cycles ?? null,
    healthPercent: b.health == null ? null : Math.round(b.health * 100),
    watts: b.watts ?? null,
    celsius: b.celsius ?? null,
    /** The time to full while `toFull`, else to empty. */
    remaining: b.minutes == null ? null : { hours: Math.floor(b.minutes / 60), minutes: b.minutes % 60, toFull: b.toFull === true },
  };
}

/** What the order of the list means for the column it is sorted by. */
export function sortOrder(sort: SortKey, dir: SortDir): "aToZ" | "zToA" | "newest" | "oldest" | "highest" | "lowest" {
  if (sort === "name") return dir === "asc" ? "aToZ" : "zToA";
  if (sort === "started") return dir === "desc" ? "newest" : "oldest";
  return dir === "desc" ? "highest" : "lowest";
}

/** State, polling and process actions for the process monitor. The host's view renders them. */
export function useMonitorModel({ onWatchSensors, messages }: MonitorModelOptions) {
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
    note(r.key, messages.askingToQuit);
    try {
      const outcome = await api.quit(r);
      if (outcome === "quit") note(r.key, messages.quitDone);
      else {
        note(r.key, messages.stillRunningForce);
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
      note(r.key, (await api.forceQuit(r)) === "quit" ? messages.forceQuitDone : messages.stillRunning);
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
      label: messages.closeInspectLabel,
      hidden: true,
      allowInInput: true,
      allowComposing: true,
      ignoreExtraModifiers: true,
      preventDefault: false,
      when: () => inspect !== null && !forcing,
      run: () => setInspect(null),
    },
  ]);

  const topMemory = useMemo(() => topMemoryKeys(procs), [procs]);
  const gpuShown = useMemo(() => procs.some((p) => p.gpu_percent != null), [procs]);
  const trimmed = query.trim();
  const visible = useMemo(() => visibleRows(procs, trimmed, sort, dir), [procs, trimmed, sort, dir]);
  const samplesFor = (r: ProcessRow): ProcessSample[] => procHistory.current.get(processHistoryKey(r)) ?? [];

  return {
    status,
    procs,
    open,
    setOpen,
    notes,
    stuck,
    busy,
    forcing,
    setForcing,
    query,
    setQuery,
    sort,
    dir,
    chooseSort,
    sensorsOpen,
    setSensorsOpen,
    inspect,
    setInspect,
    reveal,
    quit,
    force,
    openInspect,
    refreshInspect,
    samplesFor,
    topMemory,
    gpuShown,
    trimmed,
    visible,
  };
}
