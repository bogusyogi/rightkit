// Shared layout numbers for the side-by-side view. The document router places each side's pane and the
// chrome (side headers, divider) places its pieces; both read these so the two stay aligned.
import type { CSSProperties } from "react";

/** Height of a side's header bar, in px. Panes start below it. */
export const SPLIT_HEADER_PX = 28;
/** Width of the divider between the sides, in px. */
export const SPLIT_DIVIDER_PX = 8;
/** Below this window width (px) only the active side is shown. */
export const SPLIT_NARROW_BELOW_PX = 900;

/** Absolute placement of one side inside the content plane (the plane is position: relative). */
export function splitSideStyle(side: 0 | 1, ratio: number): CSSProperties {
  const top = SPLIT_HEADER_PX;
  if (side === 0) {
    return { top, bottom: 0, left: 0, right: "auto", width: `${ratio * 100}%` };
  }
  return {
    top,
    bottom: 0,
    left: `calc(${ratio * 100}% + ${SPLIT_DIVIDER_PX}px)`,
    right: 0,
    width: "auto",
  };
}
