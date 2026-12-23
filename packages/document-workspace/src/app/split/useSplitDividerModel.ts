// The split divider's rules: pointer drag and arrow/Home/End keys set the left side's share.
import {
  useRef,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react";
import { SPLIT_RATIO_MAX, SPLIT_RATIO_MIN, clampSplitRatio } from "./useSplitView.js";

/** Keyboard step as a fraction of the width; Shift makes a bigger step. */
const KEY_STEP = 0.02;
const KEY_STEP_LARGE = 0.1;

type DragState = { pointerId: number; left: number; width: number };

export function useSplitDividerModel(
  ratio: number,
  onRatioChange: (ratio: number) => void,
  containerRef: RefObject<HTMLDivElement | null>,
) {
  const drag = useRef<DragState | null>(null);
  const percent = Math.round(ratio * 100);
  const minPercent = Math.round(SPLIT_RATIO_MIN * 100);
  const maxPercent = Math.round(SPLIT_RATIO_MAX * 100);

  const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    const box = containerRef.current?.getBoundingClientRect();
    if (!box || box.width <= 0) return;
    event.preventDefault();
    drag.current = { pointerId: event.pointerId, left: box.left, width: box.width };
    try {
      event.currentTarget.setPointerCapture(event.pointerId);
    } catch {
      /* Synthetic pointers may lack capture; the drag still works while the pointer stays over the divider. */
    }
    event.currentTarget.dataset.vrDragging = "";
  };

  const onPointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (!current || event.pointerId !== current.pointerId) return;
    onRatioChange(clampSplitRatio((event.clientX - current.left) / current.width));
  };

  const endDrag = (event: ReactPointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (!current || event.pointerId !== current.pointerId) return;
    drag.current = null;
    delete event.currentTarget.dataset.vrDragging;
    try {
      event.currentTarget.releasePointerCapture(event.pointerId);
    } catch {
      /* Capture was never taken; nothing to release. */
    }
  };

  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const step = event.shiftKey ? KEY_STEP_LARGE : KEY_STEP;
    let next: number;
    switch (event.key) {
      case "ArrowLeft":
        next = ratio - step;
        break;
      case "ArrowRight":
        next = ratio + step;
        break;
      case "Home":
        next = SPLIT_RATIO_MIN;
        break;
      case "End":
        next = SPLIT_RATIO_MAX;
        break;
      default:
        return;
    }
    event.preventDefault();
    onRatioChange(clampSplitRatio(next));
  };


  return { percent, minPercent, maxPercent, onPointerDown, onPointerMove, endDrag, onKeyDown };
}
