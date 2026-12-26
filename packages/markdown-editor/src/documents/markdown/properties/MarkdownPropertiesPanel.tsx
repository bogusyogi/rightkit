/**
 * Markdown properties panel.
 *
 * Renders the frontmatter block as a form; changes are dispatched
 * to the document core as a single batch edit. Opening the panel
 * performs no source mutation — reads only.
 */

import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  readFrontmatterDocument,
  stringifyFrontmatterDocument,
  writeFrontmatterDocument,
} from "./frontmatterDocument.js";
import type { MarkdownDocumentCore } from "../core/MarkdownDocumentCore.js";
import type { MarkdownCommand } from "../core/MarkdownDocumentTypes.js";

export interface MarkdownPropertiesPanelProps {
  readonly core: MarkdownDocumentCore | undefined;
}

/** `text` as the kind of value `before` was, where it reads as one; else as text. */
function typedValue(text: string, before: unknown): unknown {
  if (typeof before === "string" || before === undefined || before === null) return text;
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return text;
  }
  return typeof value === typeof before && Array.isArray(value) === Array.isArray(before)
    ? value
    : text;
}

/**
 * One form row for a single frontmatter key.
 */
function FieldRow({
  label,
  value,
  onChange,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
}): ReactNode {
  return (
    <div data-testid={`prop-${label}`} className="field-row">
      <label htmlFor={`md-prop-${label}`}>{label}</label>
      <input
        id={`md-prop-${label}`}
        type="text"
        value={value}
        onChange={(e) => onChange(e.target.value)}
      />
    </div>
  );
}

/**
 * Render the properties panel. Returns a placeholder when no
 * frontmatter is present.
 */
export function MarkdownPropertiesPanel({ core }: MarkdownPropertiesPanelProps): ReactNode {
  const snapshot = core?.snapshot();
  const source = snapshot?.logicalSource ?? "";
  const fm = useMemo(() => readFrontmatterDocument(source), [source]);
  const [draft, setDraft] = useState<Record<string, string>>({});
  const dirtyKeysRef = useRef(new Set<string>());

  useEffect(() => {
    void core;
    dirtyKeysRef.current.clear();
  }, [core]);

  useEffect(() => {
    const next: Record<string, string> = {};
    const doc = fm.parsed;
    if (doc) {
      const values = doc.toJS();
      if (values && typeof values === "object" && !Array.isArray(values)) {
        for (const [key, value] of Object.entries(values)) {
          next[key] = typeof value === "object" ? JSON.stringify(value) : String(value);
        }
      }
    }
    setDraft((previous) => {
      const merged = { ...next };
      for (const key of dirtyKeysRef.current) {
        if (key in previous) merged[key] = previous[key];
      }
      return merged;
    });
  }, [fm.parsed]);

  if (!core) return <div data-testid="properties-empty">No document</div>;
  if (fm.isMissing) {
    return (
      <div data-testid="properties-missing">
        No frontmatter. Add a `---` block to enable properties.
      </div>
    );
  }

  const onSave = (): void => {
    const doc = fm.parsed;
    // Only what was edited is written: the form holds every value as text, and writing that back
    // would turn lists, numbers and booleans into quoted strings.
    if (!doc || dirtyKeysRef.current.size === 0) return;
    const before = (doc.toJS() ?? {}) as Record<string, unknown>;
    for (const key of dirtyKeysRef.current) {
      const text = draft[key];
      if (text !== undefined) doc.set(key, typedValue(text, before[key]));
    }
    const newYaml = stringifyFrontmatterDocument(doc);
    const newSource = writeFrontmatterDocument(source, newYaml);
    if (newSource === source) {
      dirtyKeysRef.current.clear();
      return;
    }
    const edits = computeReplaceAllEdits(source, newSource);
    const command: MarkdownCommand = {
      edits,
      expectedRevision: snapshot?.revision,
      origin: "block-editor",
      label: "Format",
      isolateHistory: true,
      timestampMs: Math.round(performance.now()),
    };
    core.applyCommand(command);
    dirtyKeysRef.current.clear();
  };

  const onFieldChange = (key: string, value: string): void => {
    dirtyKeysRef.current.add(key);
    setDraft((prev) => ({ ...prev, [key]: value }));
  };

  const keys = Object.keys(draft);

  return (
    <div data-testid="properties-panel">
      {keys.map((key) => (
        <FieldRow
          key={key}
          label={key}
          value={draft[key] ?? ""}
          onChange={(v) => onFieldChange(key, v)}
        />
      ))}
      <button type="button" data-testid="properties-save" onClick={onSave}>
        Save
      </button>
    </div>
  );
}

function computeReplaceAllEdits(
  oldSource: string,
  newSource: string,
): { from: number; to: number; insert: string; inheritMode: "preserve" }[] {
  return [
    {
      from: 0,
      to: oldSource.length,
      insert: newSource,
      inheritMode: "preserve",
    },
  ];
}
