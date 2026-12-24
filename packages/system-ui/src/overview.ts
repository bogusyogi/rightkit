import { useEffect, useState } from "react";
import type { AppsClient, CachedApps, CleanupReport, Status, SystemClient, UpdateReport, Volume } from "./api.js";
import { levelFor, levelRank, maxLevel, pressureLevel, type Level } from "./levels.js";
import { memPercent, type Sample } from "./metrics.js";
import { usedFraction as knownUsedFraction } from "./storageScreen.js";
import { useVisiblePoll } from "./visiblePoll.js";

export interface OverviewClient {
  system: Pick<SystemClient, "status" | "volumes" | "cleanupCached">;
  apps: Pick<AppsClient, "cached" | "updatesCached">;
}

export interface OverviewReadings {
  status: Status | null;
  volumes: Volume[] | null;
  /** `undefined` while reading; `null` when nothing is saved or the read failed. The same for the two below. */
  cleanup: CleanupReport | null | undefined;
  apps: CachedApps | null | undefined;
  updates: UpdateReport | null | undefined;
  rolling: { cpu: number[]; mem: number[] };
}

const ROLLING_POINTS = 40;

export function appendRolling(
  previous: { cpu: number[]; mem: number[] },
  status: Status,
  points: number = ROLLING_POINTS,
): { cpu: number[]; mem: number[] } {
  const cpu = status.cpu_usage_percent.value;
  const used = status.memory_used_bytes.value;
  const total = status.memory_total_bytes.value;
  return {
    cpu: cpu == null ? previous.cpu : [...previous.cpu, cpu].slice(-points),
    mem: used == null || !total ? previous.mem : [...previous.mem, (used / total) * 100].slice(-points),
  };
}

/** What a home page reads: live status, drives, and the saved cleanup, app and update reports. */
export function useOverviewReadings({ system, apps: appsClient }: OverviewClient): OverviewReadings {
  const [status, setStatus] = useState<Status | null>(null);
  const [volumes, setVolumes] = useState<Volume[] | null>(null);
  const [cleanup, setCleanup] = useState<CleanupReport | null | undefined>(undefined);
  const [apps, setApps] = useState<CachedApps | null | undefined>(undefined);
  const [updates, setUpdates] = useState<UpdateReport | null | undefined>(undefined);
  const [rolling, setRolling] = useState<{ cpu: number[]; mem: number[] }>({ cpu: [], mem: [] });

  useVisiblePoll(
    () => system.status(),
    3000,
    (outcome) => {
      if (outcome.ok) setStatus(outcome.value);
    },
  );
  useVisiblePoll(
    () => system.volumes(),
    30_000,
    (outcome) => setVolumes(outcome.ok ? outcome.value : []),
  );

  useEffect(() => {
    let alive = true;
    const once = <T,>(read: Promise<T>, set: (value: NoInfer<T> | null) => void) =>
      read.then(
        (value) => {
          if (alive) set(value);
        },
        () => {
          if (alive) set(null);
        },
      );
    void once(system.cleanupCached(), setCleanup);
    void once(appsClient.cached(), setApps);
    void once(appsClient.updatesCached(), setUpdates);
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    if (status) setRolling((previous) => appendRolling(previous, status));
  }, [status]);

  return { status, volumes, cleanup, apps, updates, rolling };
}

/** A drive of unknown size counts as empty here, so that it never ranks as the fullest. */
export const usedFraction = (volume: Volume): number => knownUsedFraction(volume) ?? 0;

/** Drives whose space is worth reporting: no disk images, no network volumes, both sizes known. */
export const measuredDrives = (volumes: Volume[]): Volume[] =>
  volumes.filter((v) => !v.disk_image && v.kind !== "network" && v.total_bytes != null && v.available_bytes != null);

export const fullestDrive = (drives: Volume[]): Volume | null =>
  drives.reduce<Volume | null>((worst, v) => (usedFraction(v) > (worst ? usedFraction(worst) : -1) ? v : worst), null);

export const swapIsBusy = (swapUsed: number | null, memoryTotal: number | null): boolean =>
  swapUsed != null && memoryTotal ? swapUsed / memoryTotal >= 0.5 : false;

/** The newest sample that has both network rates. */
export function latestNetworkRate(
  samples: ReadonlyArray<{ netDown: number | null; netUp: number | null }>,
): { down: number; up: number } | null {
  for (let i = samples.length - 1; i >= 0; i--) {
    const { netDown, netUp } = samples[i];
    if (netDown != null && netUp != null) return { down: netDown, up: netUp };
  }
  return null;
}

/** The accounts a home page shows usage for. */
export const connectedAccounts = <A extends { connected: boolean }>(accounts: readonly A[] | undefined): A[] =>
  accounts?.filter((account) => account.connected) ?? [];

/** The network rates a home page shows: what the host reports, else the newest sample with both. `kind` names the interface. */
export const shownNetwork = (
  reported: { down: number; up: number; kind?: string } | undefined,
  samples: ReadonlyArray<{ netDown: number | null; netUp: number | null }>,
): { down: number; up: number; kind?: string } | null => reported ?? latestNetworkRate(samples);

/** The first of the items at the highest level above "ok", or null when all are fine. */
export function worstByLevel<T extends { level: Level }>(items: readonly T[]): T | null {
  let worst: T | null = null;
  for (const item of items) {
    if (item.level !== "ok" && (!worst || levelRank(item.level) > levelRank(worst.level))) worst = item;
  }
  return worst;
}

export interface UsageLimit {
  label: string;
  usedFraction: number;
  seconds?: number | null;
}

const HOUR = 3600;
const DAY = 86_400;

/** The five-hour and weekly windows of an account, or its first two limits when it has neither. */
export function usageRows(
  limits: readonly UsageLimit[],
  words: { fiveHour: string; weekly: string },
): { label: string; fraction: number }[] {
  const five = limits.find((l) => l.seconds != null && Math.abs(l.seconds - 5 * HOUR) < 60);
  const week = limits.find((l) => l.seconds != null && l.seconds >= 6 * DAY && l.seconds <= 8 * DAY);
  const rows: { label: string; fraction: number }[] = [];
  if (five) rows.push({ label: words.fiveHour, fraction: five.usedFraction });
  if (week) rows.push({ label: words.weekly, fraction: week.usedFraction });
  if (rows.length > 0) return rows;
  return limits.slice(0, 2).map((l) => ({ label: l.label, fraction: l.usedFraction }));
}

/** Splits a formatted size such as "1.2 GB" into number and unit. */
export function splitUnit(formatted: string): [string, string] {
  const i = formatted.indexOf(" ");
  return i < 0 ? [formatted, ""] : [formatted.slice(0, i), formatted.slice(i + 1)];
}

export type OverviewIssue = "memory" | "cpu" | "drive" | "swap";
export type OverviewAction = "openMonitor" | "openStorage" | "clear" | "scan" | "review" | "updateApps";

export interface OverviewHeadline {
  kind: "reading" | "well" | OverviewIssue;
  level: Level;
  /** At most two, the first one leads. */
  actions: OverviewAction[];
}

/** The figures, levels and headline of a home page. `drive` holds the used fractions at which a drive warns and turns bad. */
export function overviewFacts(readings: OverviewReadings, recent: Sample[], drive: { warn: number; bad: number }) {
  const { status, volumes, cleanup, apps, updates, rolling } = readings;
  const cpu = status?.cpu_usage_percent.value ?? null;
  const memUsed = status?.memory_used_bytes.value ?? null;
  const memTotal = status?.memory_total_bytes.value ?? null;
  const memFraction = memUsed != null && memTotal ? memUsed / memTotal : 0;
  const swapUsed = status?.swap_used_bytes.value ?? null;
  const pressure = status?.memory_pressure.value ?? null;
  const drives = measuredDrives(volumes ?? []);
  const fullest = fullestDrive(drives);
  const canGo = cleanup ? cleanup.safe_bytes + cleanup.review_bytes : 0;
  const installed = apps?.apps ?? [];
  const available = updates?.apps.filter((a) => a.state === "available").length ?? 0;
  const diskLevel: Level = fullest ? levelFor(usedFraction(fullest), drive.warn, drive.bad) : "ok";

  const headline = (): OverviewHeadline => {
    if (!status) return { kind: "reading", level: "ok", actions: [] };
    const clear: OverviewAction[] = canGo > 0 ? ["clear"] : [];
    const issues: OverviewHeadline[] = [
      { kind: "memory", level: maxLevel(levelFor(memFraction), pressure ? pressureLevel(pressure) : "ok"), actions: ["openMonitor", ...clear] },
      { kind: "cpu", level: levelFor((cpu ?? 0) / 100), actions: ["openMonitor", ...clear] },
      { kind: "drive", level: diskLevel, actions: ["openStorage", ...clear] },
      { kind: "swap", level: swapIsBusy(swapUsed, memTotal) ? "warn" : "ok", actions: ["openMonitor", ...clear] },
    ];
    const worst = worstByLevel(issues);
    if (worst) return worst;
    const actions: OverviewAction[] = cleanup == null ? ["scan"] : canGo > 0 ? ["review"] : [];
    if (available > 0) actions.push("updateApps");
    return { kind: "well", level: "ok", actions };
  };

  return {
    cpu, memUsed, memTotal, memFraction, swapUsed,
    swapTotal: status?.swap_total_bytes.value ?? null,
    pressure, drives, fullest, diskLevel, canGo, available,
    installedCount: installed.length,
    installedBytes: installed.reduce((n, a) => n + a.size_bytes, 0),
    cpuSeries: recent.length > 1 ? recent.map((r) => r.cpu) : rolling.cpu,
    memSeries: recent.length > 1 ? recent.map(memPercent) : rolling.mem,
    headline: headline(),
  };
}

/** The leading usage window of each account that has one, for at most `count` accounts. */
export const leadingUsage = <A extends { limits?: readonly UsageLimit[] | null }>(
  accounts: readonly A[],
  words: { fiveHour: string; weekly: string },
  count: number,
): { account: A; limit: { label: string; fraction: number } }[] =>
  accounts.flatMap((account) => usageRows(account.limits ?? [], words).slice(0, 1).map((limit) => ({ account, limit }))).slice(0, count);
