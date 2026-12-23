import { useState, type CSSProperties, type PointerEvent } from "react";

import { area, chartWindow, known, line, nearestChartPoint, niceMax, runs, type Pt } from "../chartGeometry.js";
import { dateLocale, useSystemLabels, type SystemLabels } from "../labels.js";

export interface Series {
  label: string;
  /** A CSS colour, normally a `var(--rk-…)`. */
  color: string;
  /** One value per time; null leaves a gap. */
  values: (number | null)[];
  dashed?: boolean;
}

/** Usage colour: below 70% ok, 70–90% warn, 90% and up bad. */
export function levelColor(percent: number): string {
  if (percent >= 90) return "var(--rk-bad)";
  if (percent >= 70) return "var(--rk-warn)";
  return "var(--rk-ok)";
}

function summary(copy: SystemLabels["systemCharts"], label: string, series: Series[], format: (v: number) => string, minutes: number): string {
  const first = series[0];
  if (!first) return copy.noData(label);
  const all = known(series);
  if (all.length === 0) return copy.noData(label);
  const parts = series.map((s) => {
    const v = [...s.values].reverse().find((x) => x != null);
    return v == null ? null : `${series.length > 1 ? `${s.label} ` : ""}${format(v)}`;
  });
  return copy.summary(label, parts.filter(Boolean).join(", "), minutes, format(Math.min(...all)), format(Math.max(...all)));
}

export function Sparkline({
  label,
  series,
  max,
  minTop = 0,
  height = 28,
  format = (v) => `${Math.round(v)}`,
  minutes = 10,
}: {
  label: string;
  series: Series[];
  max?: number;
  minTop?: number;
  height?: number;
  format?: (v: number) => string;
  minutes?: number;
}) {
  const t = useSystemLabels();
  const W = 200;
  const top = max ?? niceMax(Math.max(minTop, ...known(series)));
  const n = Math.max(0, ...series.map((s) => s.values.length));
  const x = (i: number) => (n <= 1 ? W : (i / (n - 1)) * W);
  const y = (v: number) => 1.5 + (1 - Math.min(Math.max(v / top, 0), 1)) * (height - 3);
  return (
    <svg
      className="chart-spark"
      role="img"
      aria-label={summary(t.systemCharts, label, series, format, minutes)}
      viewBox={`0 0 ${W} ${height}`}
      preserveAspectRatio="none"
      style={{ height }}
    >
      {series.map((s, si) => {
        const pts: Pt[] = s.values.map((v, i) => (v == null ? null : [x(i), y(v)]));
        return runs(pts).map((r, ri) => (
          <g key={`${si}-${ri}`} style={{ color: s.color }}>
            {si === 0 && r.length > 1 && <path className="chart-fill" d={area(r, height)} />}
            <path className={`chart-line${s.dashed ? " chart-dashed" : ""}`} d={line(r)} />
          </g>
        ));
      })}
    </svg>
  );
}

const timeText = (t: number, seconds = true) =>
  new Date(t).toLocaleTimeString(dateLocale(), { hour: "numeric", minute: "2-digit", ...(seconds ? { second: "2-digit" } : {}) });

export function AreaChart({
  label,
  times,
  series,
  rangeMs,
  max,
  minTop = 0,
  format,
  height = 120,
}: {
  label: string;
  times: number[];
  series: Series[];
  rangeMs: number;
  max?: number;
  minTop?: number;
  format: (v: number) => string;
  height?: number;
}) {
  const t = useSystemLabels();
  const [hover, setHover] = useState<number | null>(null);
  const W = 600;
  const { start, span, short, shown, visible } = chartWindow(times, series, rangeMs);
  const top = max ?? niceMax(Math.max(minTop, ...known(shown)));
  const x = (t: number) => ((t - start) / span) * W;
  const y = (v: number) => 1.5 + (1 - Math.min(Math.max(v / top, 0), 1)) * (height - 3);
  const minutes = Math.round(rangeMs / 60_000);

  const move = (e: PointerEvent<HTMLDivElement>) => {
    if (visible.length === 0) return;
    const rect = e.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    const t = start + ((e.clientX - rect.left) / rect.width) * span;
    setHover(nearestChartPoint(visible, t));
  };

  const at = hover != null && hover < visible.length ? hover : null;
  const frac = at == null ? 0 : (visible[at] - start) / span;
  const tipStyle: CSSProperties = { left: `${frac * 100}%`, transform: frac > 0.6 ? "translateX(calc(-100% - 8px))" : "translateX(8px)" };

  return (
    <div className="chart">
      <div className="chart-row">
        <div className="chart-yaxis" style={{ height }} aria-hidden="true">
          <span>{format(top)}</span>
          <span>{format(0)}</span>
        </div>
      <div className="chart-plot" style={{ height }} onPointerMove={move} onPointerLeave={() => setHover(null)} onPointerCancel={() => setHover(null)}>
        <svg
          className="chart-svg"
          role="img"
          aria-label={summary(t.systemCharts, label, shown, format, minutes)}
          viewBox={`0 0 ${W} ${height}`}
          preserveAspectRatio="none"
        >
          <line className="chart-grid" x1="0" x2={W} y1={y(top)} y2={y(top)} />
          <line className="chart-grid" x1="0" x2={W} y1={y(top / 2)} y2={y(top / 2)} />
          <line className="chart-grid chart-base" x1="0" x2={W} y1={height - 0.5} y2={height - 0.5} />
          {shown.map((s, si) => {
            const pts: Pt[] = s.values.map((v, i) => (v == null ? null : [x(visible[i]), y(v)]));
            return runs(pts).map((r, ri) => (
              <g key={`${si}-${ri}`} style={{ color: s.color }}>
                {si === 0 && r.length > 1 && <path className="chart-fill" d={area(r, height)} />}
                <path className={`chart-line${s.dashed ? " chart-dashed" : ""}`} d={line(r)} />
              </g>
            ));
          })}
        </svg>
        {at != null && (
          <>
            <div className="chart-rule" style={{ left: `${frac * 100}%` }} aria-hidden="true" />
            <div className="chart-tip" style={tipStyle} aria-hidden="true">
              <span className="chart-tip-time">{timeText(visible[at])}</span>
              {shown.map((s) => {
                const v = s.values[at];
                return (
                  <span key={s.label} className="chart-tip-row">
                    <i style={{ background: s.color }} />
                    {s.label}: {v == null ? t.systemCharts.noReading : format(v)}
                  </span>
                );
              })}
            </div>
          </>
        )}
      </div>
      </div>
      <div className="chart-axis" aria-hidden="true">
        <span>{short ? t.systemCharts.since(timeText(times[0], false)) : t.systemCharts.minutesAgo(minutes)}</span>
        <span>{t.systemCharts.now}</span>
      </div>
    </div>
  );
}
