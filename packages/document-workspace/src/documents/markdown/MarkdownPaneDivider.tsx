import type { RefObject } from "react";

/**
 * Splitter between the source pane (left) and the rendered page (right). `value` is the source pane's
 * share of the container width in percent. Pointer drag and the arrow keys both move it.
 */
export function MarkdownPaneDivider({
  value,
  min,
  max,
  containerRef,
  onChange,
}: {
  value: number;
  min: number;
  max: number;
  containerRef: RefObject<HTMLElement | null>;
  onChange: (next: number) => void;
}) {
  const clampValue = (next: number) => Math.min(max, Math.max(min, next));
  const setFromPointer = (clientX: number) => {
    const box = containerRef.current?.getBoundingClientRect();
    if (!box || box.width <= 0) return;
    onChange(clampValue(((clientX - box.left) / box.width) * 100));
  };
  return (
    <div
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-label="Resize source and page panes"
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={Math.round(value)}
      title="Drag, or use the arrow keys, to resize the panes"
      className="vr-focus w-1.5 shrink-0 cursor-col-resize touch-none bg-line hover:bg-copper/40"
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        setFromPointer(event.clientX);
      }}
      onPointerMove={(event) => {
        if (event.currentTarget.hasPointerCapture(event.pointerId)) setFromPointer(event.clientX);
      }}
      onPointerUp={(event) => {
        if (event.currentTarget.hasPointerCapture(event.pointerId))
          event.currentTarget.releasePointerCapture(event.pointerId);
      }}
      onKeyDown={(event) => {
        const step = event.shiftKey ? 10 : 2;
        let next: number | null = null;
        if (event.key === "ArrowLeft") next = value - step;
        else if (event.key === "ArrowRight") next = value + step;
        else if (event.key === "Home") next = min;
        else if (event.key === "End") next = max;
        if (next === null) return;
        event.preventDefault();
        onChange(clampValue(next));
      }}
    />
  );
}
