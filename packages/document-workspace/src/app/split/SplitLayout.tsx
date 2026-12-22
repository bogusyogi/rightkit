// The chrome of a side-by-side view: a header on each side (its document name and a close control) and the
// draggable divider. It draws over the content plane and holds no panes: the document router places the two
// panes with splitSideStyle, using the same geometry. A press on a side's header makes that side active.
import { useRef, type CSSProperties } from "react";
import { X } from "@phosphor-icons/react/dist/icons/X";
import { SplitDivider } from "./SplitDivider.js";
import { splitSideStyle, SPLIT_DIVIDER_PX, SPLIT_HEADER_PX } from "./splitGeometry.js";
import "./split.css";

export interface SplitSlot {
  /** The document name, shown in the side header and used as the header's accessible name. */
  title: string;
  active: boolean;
  onSelect: () => void;
  /** Ends the split and keeps the other document open as a single page. The document stays open. */
  onClose: () => void;
}

export function SplitLayout({
  ratio,
  onRatioChange,
  left,
  right,
}: {
  ratio: number;
  onRatioChange: (ratio: number) => void;
  left: SplitSlot;
  right: SplitSlot;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  return (
    <div ref={containerRef} className="vr-split-chrome" data-vr-split="">
      <SplitSideHeader side={left} style={headerHorizontal(0, ratio)} />
      <SplitSideHeader side={right} style={headerHorizontal(1, ratio)} />
      <SplitDivider
        ratio={ratio}
        onRatioChange={onRatioChange}
        containerRef={containerRef}
        style={{ left: `${ratio * 100}%`, width: SPLIT_DIVIDER_PX }}
      />
    </div>
  );
}

/** A header spans its side horizontally only; its height is fixed, so the pane's bottom edge is not used. */
function headerHorizontal(side: 0 | 1, ratio: number): CSSProperties {
  const { left, right, width } = splitSideStyle(side, ratio);
  return { left, right, width };
}

function SplitSideHeader({
  side,
  style,
}: {
  side: SplitSlot;
  style: CSSProperties;
}) {
  return (
    <div
      role="group"
      aria-label={`${side.title} side`}
      data-vr-split-side={side.active ? "active" : "inactive"}
      className="vr-split-side-bar"
      style={{ ...style, top: 0, height: SPLIT_HEADER_PX }}
      onPointerDownCapture={() => {
        if (!side.active) side.onSelect();
      }}
    >
      <span className="vr-split-side-title">{side.title}</span>
      <button
        type="button"
        className="vr-split-side-close vr-press vr-focus"
        aria-label={`Close ${side.title} side view`}
        title="Close side view. The document stays open."
        onClick={side.onClose}
      >
        <X size={12} weight="bold" aria-hidden="true" />
      </button>
    </div>
  );
}
