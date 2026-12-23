import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject, type UIEvent } from "react";

interface VirtualItem {
  index: number;
  start: number;
  size: number;
}

export interface VirtualRowsOptions {
  /** Space between two rows, in pixels. */
  gap?: number;
  /** Lists of at most this many rows report `isVirtual: false`, so the caller can render them all. */
  threshold?: number;
  /** An ancestor that scrolls the rows. Without it the element holding `scrollerRef` scrolls. */
  scrollContainerRef?: RefObject<HTMLElement | null>;
}

export function useVirtualRows<Row>(
  rows: readonly Row[],
  keyOf: (row: Row) => string,
  estimateSize: (row: Row) => number,
  overscan: number,
  { gap = 0, threshold = 0, scrollContainerRef }: VirtualRowsOptions = {},
) {
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const observers = useRef(new Map<string, ResizeObserver>());
  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  const [viewport, setViewport] = useState({ height: 600, scrollTop: 0 });
  const [measuredSizes, setMeasuredSizes] = useState(() => new Map<string, number>());
  const rowKeys = useMemo(() => rows.map(keyOf), [keyOf, rows]);
  useEffect(() => {
    const validKeys = new Set(rowKeys);
    setMeasuredSizes((previous) => {
      const next = new Map<string, number>();
      for (const [key, size] of previous) {
        if (validKeys.has(key)) next.set(key, size);
      }
      return next;
    });
  }, [rowKeys]);

  useEffect(() => {
    const element = scrollContainerRef?.current ?? scrollerRef.current;
    if (!element) return;

    const updateViewport = () => {
      setViewport({
        height: element.clientHeight || 600,
        scrollTop: element.scrollTop,
      });
    };

    updateViewport();
    element.addEventListener("scroll", updateViewport, { passive: true });
    let resizeObserver: ResizeObserver | undefined;
    if (typeof ResizeObserver !== "undefined") {
      resizeObserver = new ResizeObserver(updateViewport);
      resizeObserver.observe(element);
    }

    return () => {
      element.removeEventListener("scroll", updateViewport);
      resizeObserver?.disconnect();
    };
  }, [scrollContainerRef]);

  useEffect(() => {
    return () => {
      for (const observer of observers.current.values()) observer.disconnect();
      observers.current.clear();
    };
  }, []);

  const measureElement = useCallback((element: HTMLDivElement | null, key: string) => {
    if (!element) {
      observers.current.get(key)?.disconnect();
      observers.current.delete(key);
      return;
    }

    const updateMeasurement = () => {
      const index = Number(element.dataset.index);
      const row = rowsRef.current[index];
      if (!row || !Number.isInteger(index)) return;
      const measured = element.getBoundingClientRect().height || element.offsetHeight;
      if (measured > 0) {
        setMeasuredSizes((previous) => {
          if (previous.get(key) === measured) return previous;
          return new Map(previous).set(key, measured);
        });
      }
    };

    updateMeasurement();
    if (typeof ResizeObserver === "undefined") return;
    const existing = observers.current.get(key);
    if (existing) existing.disconnect();
    const observer = new ResizeObserver(updateMeasurement);
    observer.observe(element);
    observers.current.set(key, observer);
  }, []);

  const container = scrollContainerRef?.current;
  const content = scrollerRef.current;
  const scrollTop = container && content
    ? Math.max(0, container.getBoundingClientRect().top - content.getBoundingClientRect().top)
    : viewport.scrollTop;

  const { totalSize, virtualItems } = useMemo(() => {
    const starts: number[] = [];
    let total = 0;
    for (const [index, row] of rows.entries()) {
      if (index > 0) total += gap;
      starts.push(total);
      total += measuredSizes.get(keyOf(row)) ?? estimateSize(row);
    }

    if (rows.length === 0) {
      return { totalSize: 0, virtualItems: [] as VirtualItem[] };
    }

    const firstVisible = Math.max(0, upperBound(starts, scrollTop) - 1);
    const lastVisible = Math.min(
      rows.length,
      upperBound(starts, scrollTop + viewport.height) + 1,
    );
    const first = Math.max(0, firstVisible - overscan);
    const last = Math.min(rows.length, lastVisible + overscan);
    const items = rows.slice(first, last).map((row, offset) => {
      const index = first + offset;
      return {
        index,
        size: measuredSizes.get(keyOf(row)) ?? estimateSize(row),
        start: starts[index],
      };
    });

    return { totalSize: total, virtualItems: items };
  }, [estimateSize, gap, keyOf, rows, measuredSizes, overscan, scrollTop, viewport.height]);

  return { scrollerRef, measureElement, totalSize, virtualItems, isVirtual: rows.length > threshold };
}

/** Blocks of at most this many fixed-height rows are cheaper to render whole. */
export const FIXED_ROW_THRESHOLD = 80;
const FIXED_ROW_OVERSCAN = 20;
const FIXED_ROW_FALLBACK_HEIGHT = 480;

/** The rows `first` up to `last` to render when every row has the same height. */
export function fixedRowWindow(rowCount: number, rowHeight: number, scrollTop: number, viewportHeight: number) {
  const first = Math.max(0, Math.floor(scrollTop / rowHeight) - FIXED_ROW_OVERSCAN);
  const visible = Math.ceil((viewportHeight || FIXED_ROW_FALLBACK_HEIGHT) / rowHeight);
  return {
    first,
    last: Math.min(rowCount, first + visible + FIXED_ROW_OVERSCAN * 2),
    offset: first * rowHeight,
    totalHeight: rowCount * rowHeight,
  };
}

/** Follows a scroller of fixed-height rows and says which rows to render. */
export function useFixedRowWindow(rowCount: number, rowHeight: number) {
  const scrollerRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(0);

  useLayoutEffect(() => {
    const node = scrollerRef.current;
    if (!node) return;
    const updateHeight = () => setViewportHeight(node.clientHeight);
    updateHeight();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(updateHeight);
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  return {
    ...fixedRowWindow(rowCount, rowHeight, scrollTop, viewportHeight),
    scrollerRef,
    onScroll: (event: UIEvent<HTMLDivElement>) => setScrollTop(event.currentTarget.scrollTop),
  };
}

function upperBound(values: number[], target: number) {
  let low = 0;
  let high = values.length;
  while (low < high) {
    const middle = (low + high) >>> 1;
    if (values[middle] <= target) low = middle + 1;
    else high = middle;
  }
  return low;
}
