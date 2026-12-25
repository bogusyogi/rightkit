/** The retention value of the sample nearest `outMs` (the first of a tie); 50 when there are no samples. */
export function retentionAt(points: readonly { out_ms: number; retention: number }[], outMs: number): number {
  const nearest = points.reduce(
    (best, p) => (Math.abs(p.out_ms - outMs) < Math.abs(best.out_ms - outMs) ? p : best),
    points[0] ?? { out_ms: 0, retention: 50 },
  );
  return nearest.retention;
}

/** The plot's size and inner margins, in the host's SVG units. */
export type RetentionFrame = { width: number; height: number; left: number; right: number; top: number; bottom: number };

/**
 * A retention curve in plot coordinates: time runs to the last sample, retention is held to 0..100 (%),
 * and each drop-off is marked on the curve at its start.
 */
export function retentionChart<D extends { out_start_ms: number }>(
  points: readonly { out_ms: number; retention: number }[],
  drops: readonly D[],
  frame: RetentionFrame,
) {
  const maxMs = Math.max(...points.map((p) => p.out_ms), 1);
  const x = (ms: number) => frame.left + (ms / maxMs) * (frame.width - frame.left - frame.right);
  const y = (v: number) => frame.top + (1 - Math.max(0, Math.min(100, v)) / 100) * (frame.height - frame.top - frame.bottom);
  return {
    maxMs,
    y,
    path: points.map((p, i) => `${i === 0 ? "M" : "L"}${x(p.out_ms).toFixed(1)},${y(p.retention).toFixed(1)}`).join(" "),
    markers: drops.map((drop) => ({ drop, x: x(drop.out_start_ms), y: y(retentionAt(points, drop.out_start_ms)) })),
  };
}
