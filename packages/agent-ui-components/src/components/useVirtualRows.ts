import { useCallback, useEffect, useMemo, useRef, useState } from "react";

interface VirtualItem {
  index: number;
  start: number;
  size: number;
}

export function useVirtualRows<Row>(
  rows: readonly Row[],
  keyOf: (row: Row) => string,
  estimateSize: (row: Row) => number,
  overscan: number,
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
    const element = scrollerRef.current;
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
  }, []);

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

  const { totalSize, virtualItems } = useMemo(() => {
    const starts: number[] = [];
    let total = 0;
    for (const row of rows) {
      starts.push(total);
      total += measuredSizes.get(keyOf(row)) ?? estimateSize(row);
    }

    if (rows.length === 0) {
      return { totalSize: 0, virtualItems: [] as VirtualItem[] };
    }

    const firstVisible = Math.max(0, upperBound(starts, viewport.scrollTop) - 1);
    const lastVisible = Math.min(
      rows.length,
      upperBound(starts, viewport.scrollTop + viewport.height) + 1,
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
  }, [estimateSize, keyOf, rows, measuredSizes, viewport]);

  return { scrollerRef, measureElement, totalSize, virtualItems };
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
