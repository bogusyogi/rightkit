import { useMemo, useState } from "react";

/** Above this size the tree is refused; the Text view still opens it. */
const MAX_JSON_CHARS = 32 * 1024 * 1024;
/** Containers nested deeper than this are shown as a note, not expanded. */
const MAX_DEPTH = 64;
/** Containers shallower than this start expanded; deeper ones start collapsed. */
const OPEN_DEPTH = 2;
/** Children mounted per step; more appear on request. */
const CHILD_PAGE = 200;
/** Longest string shown in full; longer strings show a prefix and their length. */
const STRING_LIMIT = 2000;

type ParseResult = { ok: true; value: unknown } | { ok: false; message: string };

function parseJsonText(text: string): ParseResult {
  if (text.length > MAX_JSON_CHARS) {
    return {
      ok: false,
      message: "This file is too large to show as a tree. Use Text to read it.",
    };
  }
  try {
    return { ok: true, value: JSON.parse(text) as unknown };
  } catch {
    return {
      ok: false,
      message:
        "This file isn't valid JSON, so it can't be shown as a tree. Use Text to see where it breaks.",
    };
  }
}

function primitiveText(value: unknown): string {
  if (typeof value === "string") {
    if (value.length <= STRING_LIMIT) return JSON.stringify(value);
    return `${JSON.stringify(value.slice(0, STRING_LIMIT))}\u2026 (${value.length.toLocaleString()} characters)`;
  }
  return String(value);
}

function primitiveColour(value: unknown): string {
  return typeof value === "string" ? "var(--accent-2)" : "var(--copper-hi)";
}

/** Read-only JSON tree. Children of a container are built only when it is expanded. */
export function JsonTree({ text }: { text: string }) {
  const parsed = useMemo(() => parseJsonText(text), [text]);
  if (!parsed.ok) {
    return (
      <p role="alert" className="p-4 text-chrome-xs text-muted">
        {parsed.message}
      </p>
    );
  }
  return (
    <div
      role="region"
      aria-label="JSON tree"
      tabIndex={0}
      className="vr-focus h-full min-h-0 overflow-auto p-3 font-mono text-chrome-xs text-paper"
    >
      <JsonNode label={null} value={parsed.value} depth={0} />
    </div>
  );
}

function JsonNode({
  label,
  value,
  depth,
}: {
  label: string | null;
  value: unknown;
  depth: number;
}) {
  if (value !== null && typeof value === "object") {
    if (depth >= MAX_DEPTH) {
      return (
        <div className="flex min-w-0 gap-1 py-px">
          {label !== null && <span style={{ color: "var(--paper)" }}>{label}:</span>}
          <span style={{ color: "var(--muted)" }}>
            Nested deeper than {MAX_DEPTH} levels, not shown
          </span>
        </div>
      );
    }
    return <JsonContainer label={label} value={value} depth={depth} />;
  }
  return (
    <div className="flex min-w-0 gap-1 py-px">
      {label !== null && <span style={{ color: "var(--paper)" }}>{label}:</span>}
      <span className="min-w-0 break-all" style={{ color: primitiveColour(value) }}>
        {primitiveText(value)}
      </span>
    </div>
  );
}

function JsonContainer({
  label,
  value,
  depth,
}: {
  label: string | null;
  value: object;
  depth: number;
}) {
  const [open, setOpen] = useState(depth < OPEN_DEPTH);
  const isArray = Array.isArray(value);
  const count = Array.isArray(value) ? value.length : Object.keys(value).length;
  const noun = isArray ? "item" : "key";
  const summary = `${count.toLocaleString()} ${count === 1 ? noun : `${noun}s`}`;
  return (
    <div className="min-w-0">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((current) => !current)}
        className="vr-press vr-focus flex max-w-full items-center gap-1 rounded px-1 py-px text-left hover:bg-panel"
      >
        <span aria-hidden="true" className="w-3 shrink-0" style={{ color: "var(--muted)" }}>
          {open ? "\u25be" : "\u25b8"}
        </span>
        {label !== null && (
          <span className="shrink-0" style={{ color: "var(--paper)" }}>
            {label}:
          </span>
        )}
        <span style={{ color: "var(--muted)" }}>
          {isArray ? `[${summary}]` : `{${summary}}`}
        </span>
      </button>
      {open && <JsonChildren value={value} depth={depth} isArray={isArray} />}
    </div>
  );
}

function JsonChildren({
  value,
  depth,
  isArray,
}: {
  value: object;
  depth: number;
  isArray: boolean;
}) {
  const entries = useMemo((): [string, unknown][] => {
    if (isArray) {
      return (value as unknown[]).map((item, index): [string, unknown] => [String(index), item]);
    }
    return Object.entries(value as Record<string, unknown>);
  }, [value, isArray]);
  const [limit, setLimit] = useState(CHILD_PAGE);
  const shown = entries.slice(0, limit);
  const remaining = entries.length - shown.length;
  return (
    <ul className="ml-3 mt-px min-w-0 border-l border-line pl-2">
      {shown.map(([key, child]) => (
        <li key={key} className="min-w-0">
          <JsonNode label={isArray ? `[${key}]` : key} value={child} depth={depth + 1} />
        </li>
      ))}
      {remaining > 0 && (
        <li>
          <button
            type="button"
            onClick={() => setLimit((current) => current + CHILD_PAGE)}
            className="vr-press vr-focus rounded px-1 py-px hover:bg-panel"
            style={{ color: "var(--muted)" }}
          >
            Show {Math.min(CHILD_PAGE, remaining).toLocaleString()} more (
            {remaining.toLocaleString()} left)
          </button>
        </li>
      )}
    </ul>
  );
}
