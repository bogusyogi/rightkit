import { useCallback, useRef, type CSSProperties, type RefObject } from "react";
import type { TranscriptDensity, TranscriptMessage } from "@rightkit/agent-ui-core/lib/types";
import type { TranscriptGroup } from "@rightkit/agent-ui-core/lib/transcriptGroups";
import {
  createTranscriptRenderCache,
  LONG_TRANSCRIPT_THRESHOLD,
  projectTranscriptGroups,
  TRANSCRIPT_OVERSCAN_ROWS,
  TRANSCRIPT_ROW_ESTIMATE_PX,
  transcriptGroupKey,
  type PendingTranscriptQuestion,
} from "@rightkit/agent-ui-core/lib/performance/longTranscriptRender";
import { useVirtualRows } from "./useVirtualRows.js";

/** Space between two transcript rows at a density, in pixels. */
export function transcriptRowGap(density: TranscriptDensity): number {
  return density === "summary" ? 4 : density === "verbose" ? 16 : 0;
}

export interface TranscriptRowsOptions {
  messages: readonly TranscriptMessage[];
  pendingQuestion: PendingTranscriptQuestion | null;
  density: TranscriptDensity;
  /** An ancestor that scrolls the rows. Without it the element holding `scrollerRef` scrolls. */
  scrollContainerRef?: RefObject<HTMLElement | null>;
  rowEstimate?: number;
}

export interface TranscriptRow {
  key: string;
  index: number;
  group: TranscriptGroup;
  style?: CSSProperties;
  ref?: (element: HTMLDivElement | null) => void;
}

/**
 * The transcript's groups as rows to render. A short transcript renders every group; a long one is
 * windowed, and each row then carries the `style` that places it and the `ref` that measures it.
 */
export function useTranscriptRows({
  messages,
  pendingQuestion,
  density,
  scrollContainerRef,
  rowEstimate = TRANSCRIPT_ROW_ESTIMATE_PX,
}: TranscriptRowsOptions) {
  const cache = useRef(createTranscriptRenderCache());
  const groups = projectTranscriptGroups(cache.current, { messages, pendingQuestion, density });
  const estimateRow = useCallback(() => rowEstimate, [rowEstimate]);
  const { scrollerRef, measureElement, totalSize, virtualItems, isVirtual } = useVirtualRows(
    groups,
    transcriptGroupKey,
    estimateRow,
    TRANSCRIPT_OVERSCAN_ROWS,
    { gap: transcriptRowGap(density), threshold: LONG_TRANSCRIPT_THRESHOLD, scrollContainerRef },
  );
  const rows: TranscriptRow[] = isVirtual
    ? virtualItems.flatMap((item) => {
        const group = groups[item.index];
        if (!group) return [];
        const key = transcriptGroupKey(group);
        const style: CSSProperties = {
          left: 0,
          position: "absolute",
          top: 0,
          transform: `translateY(${item.start}px)`,
          width: "100%",
        };
        const ref = (element: HTMLDivElement | null) => measureElement(element, key);
        return [{ key, index: item.index, group, style, ref }];
      })
    : groups.map((group, index) => ({ key: transcriptGroupKey(group), index, group }));
  return { isVirtual, rows, scrollerRef, totalSize, scrollsItself: !scrollContainerRef?.current };
}
