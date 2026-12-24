/** The retention value of the sample nearest `outMs` (the first of a tie); 50 when there are no samples. */
export function retentionAt(points: readonly { out_ms: number; retention: number }[], outMs: number): number {
  const nearest = points.reduce(
    (best, p) => (Math.abs(p.out_ms - outMs) < Math.abs(best.out_ms - outMs) ? p : best),
    points[0] ?? { out_ms: 0, retention: 50 },
  );
  return nearest.retention;
}
