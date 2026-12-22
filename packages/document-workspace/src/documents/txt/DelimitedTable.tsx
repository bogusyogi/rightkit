import { useDeferredValue, useEffect, useId, useMemo, useRef, useState } from "react";
import {
  cellDisplay,
  MAX_TABLE_COLUMNS,
  MAX_TABLE_ROWS,
  parseDelimited,
} from "./delimitedParser.js";

/** Fixed row height keeps scrolling arithmetic exact: only the rows in view are mounted. */
const ROW_HEIGHT = 28;
const HEADER_HEIGHT = 32;
const COLUMN_WIDTH = 180;
const OVERSCAN_ROWS = 12;
/** Longest cell text put in the DOM; the Text view shows the whole file. */
const CELL_TEXT_LIMIT = 300;
const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

interface SortState {
  column: number;
  direction: "asc" | "desc";
}

interface Viewport {
  top: number;
  height: number;
}

function numericValue(value: string): number | null {
  const trimmed = value.trim();
  if (trimmed === "") return null;
  const parsed = Number(trimmed);
  return Number.isFinite(parsed) ? parsed : null;
}

/** Row indexes that match the filter, in the chosen order. Ties keep file order. */
function buildOrder(
  rows: string[][],
  haystack: string[],
  query: string,
  sort: SortState | null,
): number[] {
  const needle = query.trim().toLowerCase();
  const order: number[] = [];
  for (let i = 0; i < rows.length; i++) {
    if (needle === "" || (haystack[i] ?? "").includes(needle)) order.push(i);
  }
  if (!sort) return order;
  const sign = sort.direction === "asc" ? 1 : -1;
  const cell = (index: number) => rows[index]?.[sort.column] ?? "";
  order.sort((a, b) => {
    const left = cell(a);
    const right = cell(b);
    const leftNumber = numericValue(left);
    const rightNumber = numericValue(right);
    let compared: number;
    if (leftNumber !== null && rightNumber !== null) compared = leftNumber - rightNumber;
    else if (leftNumber !== null) compared = -1;
    else if (rightNumber !== null) compared = 1;
    else compared = collator.compare(left, right);
    return compared !== 0 ? compared * sign : a - b;
  });
  return order;
}

function nextSort(current: SortState | null, column: number): SortState | null {
  if (!current || current.column !== column) return { column, direction: "asc" };
  if (current.direction === "asc") return { column, direction: "desc" };
  return null;
}

function ariaSort(sort: SortState | null, column: number): "ascending" | "descending" | "none" {
  if (sort?.column !== column) return "none";
  return sort.direction === "asc" ? "ascending" : "descending";
}

/** Read-only table for CSV and TSV. Filter and sort run over the whole file; only visible rows
 *  are rendered, so long files scroll without mounting every row. */
export function DelimitedTable({ text, delimiter }: { text: string; delimiter: string }) {
  const table = useMemo(() => parseDelimited(text, delimiter, MAX_TABLE_ROWS), [text, delimiter]);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<SortState | null>(null);
  const deferredQuery = useDeferredValue(query);
  const filterId = useId();
  const rows = table.rows;
  const hasTable = table.header.length > 0;
  const haystack = useMemo(() => rows.map((row) => row.join("\n").toLowerCase()), [rows]);
  const order = useMemo(
    () => buildOrder(rows, haystack, deferredQuery, sort),
    [rows, haystack, deferredQuery, sort],
  );
  const widestRow = useMemo(() => {
    let widest = table.header.length;
    for (const row of rows) if (row.length > widest) widest = row.length;
    return widest;
  }, [table.header, rows]);
  const columnCount = Math.min(widestRow, MAX_TABLE_COLUMNS);
  const columnNames = Array.from(
    { length: columnCount },
    (_, c) => cellDisplay((table.header[c] ?? "").slice(0, CELL_TEXT_LIMIT)).trim() || `Column ${c + 1}`,
  );

  const scrollerRef = useRef<HTMLDivElement>(null);
  const [viewport, setViewport] = useState<Viewport>({ top: 0, height: 0 });
  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    const measure = () => setViewport({ top: scroller.scrollTop, height: scroller.clientHeight });
    measure();
    scroller.addEventListener("scroll", measure, { passive: true });
    const observer = new ResizeObserver(measure);
    observer.observe(scroller);
    return () => {
      scroller.removeEventListener("scroll", measure);
      observer.disconnect();
    };
  }, [hasTable]);

  if (!hasTable) {
    return <p className="p-4 text-chrome-xs text-muted">This file has no rows to show.</p>;
  }

  const totalWidth = columnCount * COLUMN_WIDTH;
  const bodyTop = Math.max(0, viewport.top - HEADER_HEIGHT);
  const first = Math.max(0, Math.floor(bodyTop / ROW_HEIGHT) - OVERSCAN_ROWS);
  const last = Math.min(
    order.length,
    Math.ceil((bodyTop + viewport.height) / ROW_HEIGHT) + OVERSCAN_ROWS,
  );
  const visible: number[] = [];
  for (let position = first; position < last; position++) visible.push(position);

  const notes: string[] = [];
  if (table.truncated) notes.push(`Only the first ${MAX_TABLE_ROWS.toLocaleString()} rows are shown.`);
  if (widestRow > MAX_TABLE_COLUMNS) {
    notes.push(`Only the first ${MAX_TABLE_COLUMNS} columns are shown.`);
  }

  return (
    <div className="flex h-full min-h-0 min-w-0 flex-col">
      <div className="flex flex-wrap items-center gap-3 border-b border-line px-3 py-2 text-chrome-xs text-muted">
        <label htmlFor={filterId}>Filter rows</label>
        <input
          id={filterId}
          type="search"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder="Text to find in any cell"
          className="vr-focus min-w-0 flex-1 rounded border border-line bg-ink px-2 py-1 text-paper outline-none focus:border-copper"
        />
        <span>
          {order.length.toLocaleString()} of {rows.length.toLocaleString()} rows
        </span>
        {notes.map((note) => (
          <span key={note} className="w-full text-copper-hi">
            {note}
          </span>
        ))}
      </div>
      <div
        ref={scrollerRef}
        role="region"
        aria-label="Table contents"
        tabIndex={0}
        className="vr-focus min-h-0 flex-1 overflow-auto"
      >
        <div
          role="table"
          aria-rowcount={order.length + 1}
          aria-colcount={columnCount}
          className="relative"
          style={{
            width: totalWidth,
            minWidth: "100%",
            height: HEADER_HEIGHT + order.length * ROW_HEIGHT,
          }}
        >
          <div
            role="row"
            aria-rowindex={1}
            className="sticky top-0 z-10 flex border-b border-line bg-panel-2"
            style={{ height: HEADER_HEIGHT, width: totalWidth }}
          >
            {columnNames.map((name, c) => {
              const active = sort?.column === c ? sort.direction : null;
              return (
                <div
                  key={c}
                  role="columnheader"
                  aria-sort={ariaSort(sort, c)}
                  className="flex min-w-0 items-center"
                  style={{ width: COLUMN_WIDTH, flex: `0 0 ${COLUMN_WIDTH}px` }}
                >
                  <button
                    type="button"
                    onClick={() => setSort(nextSort(sort, c))}
                    className="vr-press vr-focus flex min-w-0 flex-1 items-center gap-1 truncate rounded px-2 py-1 text-left text-chrome-xs font-medium text-paper hover:bg-panel"
                  >
                    <span className="truncate">{name}</span>
                    <span aria-hidden="true" className="shrink-0 text-muted">
                      {active === "asc" ? "\u25b2" : active === "desc" ? "\u25bc" : ""}
                    </span>
                  </button>
                </div>
              );
            })}
          </div>
          {visible.map((position) => {
            const rowIndex = order[position] ?? 0;
            const row = rows[rowIndex] ?? [];
            return (
              <div
                key={rowIndex}
                role="row"
                aria-rowindex={position + 2}
                className="absolute left-0 flex border-b border-line text-chrome-xs text-paper"
                style={{
                  top: HEADER_HEIGHT + position * ROW_HEIGHT,
                  height: ROW_HEIGHT,
                  width: totalWidth,
                }}
              >
                {Array.from({ length: columnCount }, (_, c) => {
                  const value = (row[c] ?? "").slice(0, CELL_TEXT_LIMIT);
                  return (
                    <div
                      key={c}
                      role="cell"
                      className="flex min-w-0 items-center truncate px-2"
                      style={{ width: COLUMN_WIDTH, flex: `0 0 ${COLUMN_WIDTH}px` }}
                    >
                      {cellDisplay(value)}
                    </div>
                  );
                })}
              </div>
            );
          })}
          {order.length === 0 && (
            <p
              className="absolute left-0 top-0 p-4 text-chrome-xs text-muted"
              style={{ top: HEADER_HEIGHT }}
            >
              No rows match this filter.
            </p>
          )}
        </div>
      </div>
    </div>
  );
}
