/** Units of a caption correction: frames shown as seconds, 0..1000 positions shown as percent. Pure. */
import type { CaptionCorrection } from "./model.js";

export const MAX_CAPTION_CHARS = 160;

export type CaptionNumberField = "startS" | "durationS" | "xPct" | "yPct";

export function captionValues(c: CaptionCorrection, fps: number): Record<CaptionNumberField, number> {
  return { startS: c.start_frame / fps, durationS: c.frames / fps, xPct: c.position.x / 10, yPct: c.position.y / 10 };
}

/** `c` with one typed value, back in frames or stored position units. */
export function withCaptionValue<T extends CaptionCorrection>(c: T, fps: number, field: CaptionNumberField, v: number): T {
  if (field === "startS") return { ...c, start_frame: Math.round(v * fps) };
  if (field === "durationS") return { ...c, frames: Math.round(v * fps) };
  const axis = field === "xPct" ? "x" : "y";
  return { ...c, position: { ...c.position, [axis]: Math.round(v * 10) } };
}
