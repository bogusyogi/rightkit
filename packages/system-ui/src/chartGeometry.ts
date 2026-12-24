import { useState, type PointerEvent } from "react";

export type Pt = [number, number] | null;

/** Contiguous runs of known points, so a gap in the data is a gap in the line. */
export function runs(points: Pt[]): [number, number][][] {
  const out: [number, number][][] = [];
  let run: [number, number][] = [];
  for (const p of points) {
    if (p) run.push(p);
    else if (run.length) {
      out.push(run);
      run = [];
    }
  }
  if (run.length) out.push(run);
  return out;
}

const fmt = (n: number) => n.toFixed(1);
export const line = (run: [number, number][]) => run.map(([x, y], i) => `${i ? "L" : "M"}${fmt(x)} ${fmt(y)}`).join("");
export const area = (run: [number, number][], h: number) =>
  `${line(run)}L${fmt(run[run.length - 1][0])} ${h}L${fmt(run[0][0])} ${h}Z`;

export function niceMax(v: number): number {
  if (v <= 0) return 1;
  const pow = 10 ** Math.floor(Math.log10(v));
  const f = v / pow;
  return (f <= 1 ? 1 : f <= 2 ? 2 : f <= 5 ? 5 : 10) * pow;
}

export function known(series: { values: (number | null)[] }[]): number[] {
  return series.flatMap((s) => s.values.filter((v): v is number => v != null));
}

export function chartWindow<T extends { values: (number | null)[] }>(times: number[], series: T[], rangeMs: number) {
  const end = times.length ? times[times.length - 1] : 0;
  const from = Math.max(0, times.findIndex((t) => t >= end - rangeMs));
  const visible = times.slice(from);
  // With less history than the range, the samples we have fill the whole width.
  const short = times.length > 0 && times[0] > end - rangeMs;
  const start = short ? times[0] : end - rangeMs;
  const span = Math.max(end - start, 1);
  const shown = series.map((s) => ({ ...s, values: s.values.slice(from) }));
  return { start, span, short, shown, visible };
}

export function nearestChartPoint(visible: number[], t: number): number | null {
  if (!visible.length) return null;
  let best = 0;
  for (let i = 1; i < visible.length; i++) {
    if (Math.abs(visible[i] - t) < Math.abs(visible[best] - t)) best = i;
  }
  return best;
}

/** A small line of evenly spaced values: zero sits on the base and the largest value at the top. */
export function evenPoints(values: readonly number[], width: number, height: number): [number, number][] {
  const top = Math.max(...values);
  const step = values.length > 1 ? width / (values.length - 1) : width;
  return values.map((v, i) => [i * step, top > 0 ? height - 1 - (v / top) * (height - 2) : height - 1]);
}

/**
 * A small line placed by time and scaled between its lowest and highest value; readings of one moment sit in the middle.
 * Null without a reading.
 */
export function timedPoints(readings: readonly { at: number; value: number }[], width: number, height: number) {
  if (readings.length === 0) return null;
  const values = readings.map((r) => r.value);
  const low = Math.min(...values);
  const high = Math.max(...values);
  const first = readings[0].at;
  const range = readings[readings.length - 1].at - first;
  const points = readings.map(({ at, value }): [number, number] => [
    range === 0 ? width / 2 : 2 + ((at - first) / range) * (width - 4),
    height - 4 - ((value - low) / (high - low || 1)) * (height - 8),
  ]);
  return { points, low, high };
}

type Readings = { values: (number | null)[] };

export interface PlotSize {
  width: number;
  height: number;
  /** The value at the top; without it a round number above the largest value and `minTop`. */
  max?: number;
  minTop?: number;
}

const topOf = (series: Readings[], { max, minTop = 0 }: PlotSize): number => max ?? niceMax(Math.max(minTop, ...known(series)));

/** Where a value sits, held inside the plot with room for the line's own width. */
const yScale = (top: number, height: number) => (v: number): number => 1.5 + (1 - Math.min(Math.max(v / top, 0), 1)) * (height - 3);

const plot = (values: (number | null)[], x: (i: number) => number, y: (v: number) => number) =>
  runs(values.map((v, i): Pt => (v == null ? null : [x(i), y(v)])));

/** The latest reading of each series, and the lowest and highest of all; null without a reading. */
export function seriesSummary(series: (Readings & { label: string })[], format: (v: number) => string): { latest: string; low: string; high: string } | null {
  const all = known(series);
  if (all.length === 0) return null;
  const parts = series.map((s) => {
    const v = [...s.values].reverse().find((x) => x != null);
    return v == null ? null : `${series.length > 1 ? `${s.label} ` : ""}${format(v)}`;
  });
  return { latest: parts.filter(Boolean).join(", "), low: format(Math.min(...all)), high: format(Math.max(...all)) };
}

/** The line runs of each series of evenly spaced readings, across the whole width. */
export function sparkRuns(series: Readings[], size: PlotSize): [number, number][][][] {
  const n = Math.max(0, ...series.map((s) => s.values.length));
  const y = yScale(topOf(series, size), size.height);
  return series.map((s) => plot(s.values, (i) => (n <= 1 ? size.width : (i / (n - 1)) * size.width), y));
}

/** A graph over time: its window, scales and line runs, and the reading nearest the pointer. */
export function useTimeChart<T extends Readings>(times: number[], series: T[], rangeMs: number, size: PlotSize) {
  const [hover, setHover] = useState<number | null>(null);
  const { start, span, short, shown, visible } = chartWindow(times, series, rangeMs);
  const top = topOf(shown, size);
  const y = yScale(top, size.height);
  const x = (t: number) => ((t - start) / span) * size.width;
  const index = hover != null && hover < visible.length ? hover : null;
  const fraction = index == null ? 0 : (visible[index] - start) / span;
  return {
    top,
    y,
    /** True while the readings cover less than the range. */
    short,
    shown,
    lines: shown.map((s) => plot(s.values, (i) => x(visible[i]), y)),
    /** The reading under the pointer; `flip` puts its tip on the left so it stays inside. */
    at: index == null ? null : { index, time: visible[index], fraction, flip: fraction > 0.6 },
    move: (event: PointerEvent<HTMLElement>) => {
      if (visible.length === 0) return;
      const rect = event.currentTarget.getBoundingClientRect();
      if (rect.width <= 0) return;
      setHover(nearestChartPoint(visible, start + ((event.clientX - rect.left) / rect.width) * span));
    },
    leave: () => setHover(null),
  };
}
