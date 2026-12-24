/**
 * Colour grade editing maths over the `colour.get` / `colour.set` shapes: limits, wheel, curve and HSL
 * edits, and the saved-table update. Pure: every edit returns a new grade. The host draws the controls.
 */
import type {
  ColourCurveChannel,
  ColourGetResult,
  ColourGrade,
  ColourHsl,
  ColourPt,
  ColourRange,
  ColourRgb,
  ColourSetResult,
  ColourWheel,
} from "../lib/media.js";

export const MAX_CURVE_POINTS = 16;
export const MAX_HSL_SECONDARIES = 6;
/** Minimum x gap kept between neighbouring curve points. */
export const CURVE_MIN_GAP = 0.001;
/** One arrow-key nudge of a curve point. */
export const CURVE_KEY_STEP = 0.01;

export const NEUTRAL_GRADE: ColourGrade = {};
export const NEUTRAL_WHEELS: Record<ColourWheel, ColourRgb> = { lift: [0, 0, 0], gamma: [1, 1, 1], gain: [1, 1, 1] };

export type ColourControlLimits = { min: number; max: number; step: number };
export const COLOUR_WHEEL_LIMITS: Record<ColourWheel, ColourControlLimits> = {
  lift: { min: -0.5, max: 0.5, step: 0.01 },
  gamma: { min: 0.2, max: 5, step: 0.01 },
  gain: { min: 0, max: 4, step: 0.01 },
};
export const COLOUR_HSL_LIMITS: Record<"hue_shift" | "saturation" | "lightness" | "strength", ColourControlLimits> = {
  hue_shift: { min: -180, max: 180, step: 1 },
  saturation: { min: -1, max: 1, step: 0.01 },
  lightness: { min: -1, max: 1, step: 0.01 },
  strength: { min: 0, max: 1, step: 0.01 },
};
export const COLOUR_SATURATION_LIMITS: ColourControlLimits = { min: 0, max: 2, step: 0.01 };
/** Secondary ranges in the order a new secondary takes them. */
export const COLOUR_RANGES: readonly ColourRange[] = ["reds", "yellows", "greens", "cyans", "blues", "magentas"];

const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);

export const wheelsOf = (g: ColourGrade) => g.wheels ?? NEUTRAL_WHEELS;
export const saturationOf = (g: ColourGrade) => g.saturation ?? 1;
/** The value of a wheel's master control: the mean of its channels. */
export const wheelMean = (rgb: ColourRgb) => (rgb[0] + rgb[1] + rgb[2]) / 3;

export function writeWheel(g: ColourGrade, k: ColourWheel, rgb: ColourRgb): ColourGrade {
  const wheels = { ...wheelsOf(g) };
  wheels[k] = rgb;
  return { ...g, wheels };
}

export function setWheelChannel(g: ColourGrade, k: ColourWheel, channel: number, v: number): ColourGrade {
  const rgb = wheelsOf(g)[k];
  return writeWheel(g, k, [channel === 0 ? v : rgb[0], channel === 1 ? v : rgb[1], channel === 2 ? v : rgb[2]]);
}

/** The master moves all three channels by the same delta, each kept inside the wheel's limits. */
export function setWheelMaster(g: ColourGrade, k: ColourWheel, v: number): ColourGrade {
  const rgb = wheelsOf(g)[k];
  const { min, max } = COLOUR_WHEEL_LIMITS[k];
  const d = v - wheelMean(rgb);
  return writeWheel(g, k, [clamp(rgb[0] + d, min, max), clamp(rgb[1] + d, min, max), clamp(rgb[2] + d, min, max)]);
}

export function curveOf(g: ColourGrade, ch: ColourCurveChannel): ColourPt[] {
  return g.curves?.[ch] ?? [];
}

export function withCurve(g: ColourGrade, ch: ColourCurveChannel, pts: ColourPt[]): ColourGrade {
  const curves = { ...g.curves };
  if (pts.length === 0) delete curves[ch];
  else curves[ch] = pts;
  return { ...g, curves };
}

/** Allowed x range for point `i`, keeping it strictly between its neighbours. */
export function curveBounds(pts: ColourPt[], i: number): [number, number] {
  const prev = pts[i - 1];
  const next = pts[i + 1];
  return [prev ? prev.x + CURVE_MIN_GAP : 0, next ? next.x - CURVE_MIN_GAP : 1];
}

/** Client coordinates to curve space: x 0..1 left to right, y 0..1 bottom to top. */
export function curvePointAt(
  box: { left: number; top: number; width: number; height: number },
  clientX: number,
  clientY: number,
): ColourPt {
  if (box.width <= 0 || box.height <= 0) return { x: 0, y: 0 };
  return {
    x: clamp((clientX - box.left) / box.width, 0, 1),
    y: clamp(1 - (clientY - box.top) / box.height, 0, 1),
  };
}

/** Adds `p` in x order; null when the curve is full. */
export function insertCurvePoint(g: ColourGrade, ch: ColourCurveChannel, p: ColourPt): { grade: ColourGrade; index: number } | null {
  const pts = curveOf(g, ch);
  if (pts.length >= MAX_CURVE_POINTS) return null;
  const next = [...pts, p].sort((a, b) => a.x - b.x);
  return { grade: withCurve(g, ch, next), index: next.indexOf(p) };
}

/** Drags point `i` to `p`, x held between its neighbours. */
export function moveCurvePoint(g: ColourGrade, ch: ColourCurveChannel, i: number, p: ColourPt): ColourGrade {
  const pts = curveOf(g, ch);
  const [lo, hi] = curveBounds(pts, i);
  return withCurve(g, ch, pts.map((q, j) => (j === i ? { x: clamp(p.x, lo, hi), y: p.y } : q)));
}

/** The nudge an arrow key asks for; null for any other key. */
export function curveKeyDelta(key: string): { dx: number; dy: number } | null {
  const dx = key === "ArrowLeft" ? -CURVE_KEY_STEP : key === "ArrowRight" ? CURVE_KEY_STEP : 0;
  const dy = key === "ArrowDown" ? -CURVE_KEY_STEP : key === "ArrowUp" ? CURVE_KEY_STEP : 0;
  return dx === 0 && dy === 0 ? null : { dx, dy };
}

export function nudgeCurvePoint(g: ColourGrade, ch: ColourCurveChannel, i: number, dx: number, dy: number): ColourGrade | null {
  const pts = curveOf(g, ch);
  const at = pts[i];
  if (!at) return null;
  const [lo, hi] = curveBounds(pts, i);
  return withCurve(g, ch, pts.map((p, j) => (j === i ? { x: clamp(at.x + dx, lo, hi), y: clamp(at.y + dy, 0, 1) } : p)));
}

export function removeCurvePoint(g: ColourGrade, ch: ColourCurveChannel, i: number): ColourGrade {
  return withCurve(g, ch, curveOf(g, ch).filter((_, j) => j !== i));
}

/** A new point on the identity diagonal at the middle of the widest gap; null when the curve is full. */
export function addCurvePointInWidestGap(g: ColourGrade, ch: ColourCurveChannel): ColourGrade | null {
  const pts = curveOf(g, ch);
  if (pts.length >= MAX_CURVE_POINTS) return null;
  const xs = [0, ...pts.map((p) => p.x), 1];
  let x = 0.5;
  let widest = -1;
  xs.forEach((a, k) => {
    const b = xs[k + 1];
    if (b === undefined || b - a <= widest) return;
    widest = b - a;
    x = (a + b) / 2;
  });
  return withCurve(g, ch, [...pts, { x, y: x }].sort((a, b) => a.x - b.x));
}

export function patchHsl(g: ColourGrade, i: number, patch: Partial<ColourHsl>): ColourGrade {
  return { ...g, hsl: (g.hsl ?? []).map((h, j) => (j === i ? { ...h, ...patch } : h)) };
}

/** A neutral secondary on the first unused range; null when the list is full. */
export function addHsl(g: ColourGrade): ColourGrade | null {
  const list = g.hsl ?? [];
  if (list.length >= MAX_HSL_SECONDARIES) return null;
  const used = new Set(list.map((h) => h.range));
  const range = COLOUR_RANGES.find((r) => !used.has(r)) ?? "reds";
  return { ...g, hsl: [...list, { range, hue_shift: 0, saturation: 0, lightness: 0, strength: 1 }] };
}

export function removeHsl(g: ColourGrade, i: number): ColourGrade {
  return { ...g, hsl: (g.hsl ?? []).filter((_, j) => j !== i) };
}

/** The grade persisted for this clip (or the project); null when none is set. */
export function storedColourGrade(s: ColourGetResult, sourceId: string, toProject: boolean): ColourGrade | null {
  return toProject ? s.grade : (s.by_source[sourceId] ?? null);
}

/** Applies a successful `colour.set` reply to the persisted table. */
export function applySavedColour(
  prev: ColourGetResult,
  sourceId: string,
  toProject: boolean,
  r: ColourSetResult,
): ColourGetResult {
  if (toProject) return { ...prev, grade: r.grade };
  const by_source = { ...prev.by_source };
  if (r.grade) by_source[sourceId] = r.grade;
  else delete by_source[sourceId];
  return { ...prev, by_source };
}
