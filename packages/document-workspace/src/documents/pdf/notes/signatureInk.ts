// Pure model for a drawn signature: strokes captured on a pad, their bounds, and the crop and
// scale used to turn them into a transparent image. The drawn mark is an image of ink. It is not a
// certificate or digital signature, and nothing here identifies who drew it.

export interface SignaturePoint {
  x: number;
  y: number;
}

export type SignatureStroke = readonly SignaturePoint[];

/** Bounds on untrusted-size input: a pad can hold at most this much ink before drawing stops. */
export const MAX_SIGNATURE_STROKES = 200;
export const MAX_SIGNATURE_POINTS_PER_STROKE = 5000;
/** Longest edge of the exported image, in image pixels. */
export const MAX_SIGNATURE_IMAGE_EDGE = 1600;
const CROP_PADDING_PX = 6;

export interface SignatureBounds {
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
}

export interface SignatureRasterPlan {
  /** Output size in image pixels at `scale`. */
  width: number;
  height: number;
  /** Pad-pixel to image-pixel factor. */
  scale: number;
  /** Pad-pixel origin of the crop. */
  originX: number;
  originY: number;
}

export function hasSignatureInk(strokes: readonly SignatureStroke[]): boolean {
  return strokes.some((stroke) => stroke.length > 0);
}

export function signatureBounds(strokes: readonly SignatureStroke[]): SignatureBounds | null {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const stroke of strokes) {
    for (const point of stroke) {
      if (!Number.isFinite(point.x) || !Number.isFinite(point.y)) continue;
      minX = Math.min(minX, point.x);
      minY = Math.min(minY, point.y);
      maxX = Math.max(maxX, point.x);
      maxY = Math.max(maxY, point.y);
    }
  }
  if (!Number.isFinite(minX)) return null;
  return { minX, minY, maxX, maxY };
}

/**
 * Crop and scale for the export: the ink's bounds plus a small margin, scaled so the longest edge
 * is at most MAX_SIGNATURE_IMAGE_EDGE and never upscaled beyond `maxScale`.
 */
export function signatureRasterPlan(
  bounds: SignatureBounds,
  maxScale: number,
): SignatureRasterPlan {
  const spanX = Math.max(1, bounds.maxX - bounds.minX) + CROP_PADDING_PX * 2;
  const spanY = Math.max(1, bounds.maxY - bounds.minY) + CROP_PADDING_PX * 2;
  const fit = MAX_SIGNATURE_IMAGE_EDGE / Math.max(spanX, spanY);
  const scale = Math.max(0.1, Math.min(maxScale, fit));
  return {
    width: Math.max(1, Math.round(spanX * scale)),
    height: Math.max(1, Math.round(spanY * scale)),
    scale,
    originX: bounds.minX - CROP_PADDING_PX,
    originY: bounds.minY - CROP_PADDING_PX,
  };
}

/** Appends a point to the stroke list, opening a new stroke when asked. Immutable, and bounded. */
export function appendSignaturePoint(
  strokes: readonly SignatureStroke[],
  point: SignaturePoint,
  startsStroke: boolean,
): SignatureStroke[] {
  if (!Number.isFinite(point.x) || !Number.isFinite(point.y)) return [...strokes];
  if (startsStroke) {
    if (strokes.length >= MAX_SIGNATURE_STROKES) return [...strokes];
    return [...strokes, [point]];
  }
  const last = strokes[strokes.length - 1];
  if (last === undefined || last.length >= MAX_SIGNATURE_POINTS_PER_STROKE) return [...strokes];
  return [...strokes.slice(0, -1), [...last, point]];
}
