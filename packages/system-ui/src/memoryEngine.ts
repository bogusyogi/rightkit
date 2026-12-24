// What a memory engine reports about itself: its process, how fresh its projects are, its notes, its log and what it handed to
// agents, and how those loosely typed values read. The host owns the commands, the limits, the schedule and every word.
export interface EngineStatus {
  state: string;
  running: boolean;
  pid: number | null;
  uptimeSecs: number | null;
  model: unknown;
  availability: { state: "ok" | "temporary" | "fault"; reason: string } | null;
  lastError: string | null;
  health: string;
  healthError: string | null;
}

export interface EngineProject {
  root: string;
  generationId: unknown;
  complete: unknown;
  eventSequence: unknown;
  lastEvent: unknown;
}

export interface EngineRootCondition {
  conditionId: string;
  workId: string;
  path: string | null;
  line: number | null;
  code: string | null;
  message: string | null;
}

export interface EngineSensorKey {
  language: string;
  state: string;
  tier: string;
  lastResult: string;
}

export interface EngineRoot {
  root: string;
  generationId: unknown;
  state: string;
  answerLabel: { completeness: string; coverage: string; freshness: string };
  sensors: { resident: boolean | null; compileControl: string | null; keys: EngineSensorKey[] };
  conditions: { open: number | null; items: EngineRootCondition[]; store: string; error?: string };
}

export interface EngineFreshness {
  coverageReport?: { roots?: EngineRoot[] } | null;
  projects: EngineProject[];
  watcherState: unknown;
  coverage: unknown;
  freshness: unknown;
  reason: string | null;
}

export interface EngineLogs {
  lines: string[];
  count: number;
  truncated: boolean;
  available: boolean;
}

export interface EngineNote {
  id: unknown;
  ts: number | null;
  title: string | null;
  repository: string | null;
}

export interface EngineNotes {
  available: boolean;
  reason: string | null;
  count: number;
  notes: EngineNote[];
}

export interface EngineContext {
  available: boolean;
  reason: string | null;
  receipts: number;
  byState: Record<string, number>;
  byEvent: Record<string, number>;
  sessions: number;
  last: { event: unknown; harness: unknown; state: unknown; ts: number | null } | null;
  recent?: { event: unknown; harness: unknown; session: unknown; state: unknown; ts: number | null }[];
}

export interface ValueWords {
  none: string;
  unreadable: string;
}

/** A reported value as text: `none` for nothing, JSON cut to `limit` for an object. */
export function valueText(value: unknown, words: ValueWords, limit = 240): string {
  if (value === null || value === undefined || value === "") return words.none;
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  try {
    const json = JSON.stringify(value);
    return json.length > limit ? `${json.slice(0, limit)}…` : json;
  } catch {
    return words.unreadable;
  }
}

/** A reported value for a data attribute. */
export const rawValue = (value: unknown): string =>
  value === null || value === undefined ? "" : typeof value === "string" ? value : JSON.stringify(value);

/** A `{ state, reason }` report as one text; any other value as `valueText` reads it. */
export function stateText(report: unknown, words: ValueWords): string {
  const { state, reason } = report && typeof report === "object" ? (report as { state?: unknown; reason?: unknown }) : {};
  if (state === undefined) return valueText(report, words);
  return reason ? `${valueText(state, words)}: ${valueText(reason, words)}` : valueText(state, words);
}

/** The sensors of a root's resident process; null when it has none. */
export const residentSensors = (root: EngineRoot): EngineSensorKey[] | null =>
  root.sensors?.resident === true ? root.sensors.keys ?? [] : null;

/** How many conditions of a root are open; null when they could not be read, which is not the same as none. */
export const openConditions = (root: EngineRoot): number | null =>
  typeof root.conditions?.open === "number" ? root.conditions.open : null;

export const sensorsKey =(root: EngineRoot): string =>
  residentSensors(root)?.map((k) => `${k.language}:${k.state}:${k.tier}`).join(",") ?? "no-resident";

/** How long the process has run, in whole hours, minutes and seconds; null when it is not reported. */
export const uptimeParts = (secs: number | null | undefined): { hours: number; minutes: number; seconds: number } | null =>
  secs === null || secs === undefined
    ? null
    : { hours: Math.floor(secs / 3600), minutes: Math.floor((secs % 3600) / 60), seconds: Math.floor(secs % 60) };

/** A tally as one line, `name count` for each; null when there is nothing to count. */
export const countList = (tally: Record<string, number>): string | null =>
  Object.entries(tally).map(([name, count]) => `${name} ${count}`).join(", ") || null;

/** The uptime in its two largest units: hours and minutes from one hour on, else minutes and seconds. */
export function uptimeShown(secs: number | null | undefined): { unit: "hours"; hours: number; minutes: number } | { unit: "minutes"; minutes: number; seconds: number } | null {
  const up = uptimeParts(secs);
  if (!up) return null;
  return up.hours > 0 ? { unit: "hours", hours: up.hours, minutes: up.minutes } : { unit: "minutes", minutes: up.minutes, seconds: up.seconds };
}

const WAITING_STATES = ["starting", "stopped", "not installed", "engine starting", "engine down"];

/** How a process state reads; undefined for one with no level of its own. */
export const engineLevel = (state: string): "ok" | "warn" | undefined =>
  state === "running" ? "ok" : WAITING_STATES.includes(state) || state.startsWith("latched") ? "warn" : undefined;
