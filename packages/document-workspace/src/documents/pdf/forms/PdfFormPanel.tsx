import { useId, useMemo, useState } from "react";
import type { PdfFormField, PdfFormFieldInput } from "./pdfFormsBridge.js";

// Fills the fields of a PDF form. Only the fields the user changed are sent; a field left as it was
// is not written. Fields that this version cannot fill (signature, push button, unknown) are shown
// with the reason and are never edited.

type Draft =
  | { kind: "text"; text: string }
  | { kind: "checked"; checked: boolean }
  | { kind: "choice"; choice: string }
  | { kind: "choices"; choices: string[] };

const UNSUPPORTED_REASON: Partial<Record<PdfFormField["kind"], string>> = {
  signature: "Signature fields cannot be filled here.",
  push_button: "Buttons cannot be filled here.",
  unknown: "This kind of field cannot be filled here.",
};

function draftOf(field: PdfFormField): Draft {
  switch (field.kind) {
    case "checkbox":
      return { kind: "checked", checked: field.checked === true };
    case "radio":
      return { kind: "choice", choice: field.value ?? "" };
    case "list":
      return field.multiSelect
        ? { kind: "choices", choices: [...field.selected] }
        : { kind: "choice", choice: field.value ?? "" };
    case "combo":
      return field.editableCombo
        ? { kind: "text", text: field.value ?? "" }
        : { kind: "choice", choice: field.value ?? "" };
    default:
      return { kind: "text", text: field.value ?? "" };
  }
}

function sameDraft(a: Draft, b: Draft): boolean {
  if (a.kind === "text" && b.kind === "text") return a.text === b.text;
  if (a.kind === "checked" && b.kind === "checked") return a.checked === b.checked;
  if (a.kind === "choice" && b.kind === "choice") return a.choice === b.choice;
  if (a.kind === "choices" && b.kind === "choices") {
    return a.choices.length === b.choices.length && a.choices.every((c, i) => c === b.choices[i]);
  }
  return false;
}

function toInput(field: PdfFormField, draft: Draft): PdfFormFieldInput {
  switch (draft.kind) {
    case "text":
      return { name: field.name, value: { kind: "text", text: draft.text } };
    case "checked":
      return { name: field.name, value: { kind: "checked", checked: draft.checked } };
    case "choice":
      return { name: field.name, value: { kind: "choice", choice: draft.choice } };
    case "choices":
      return { name: field.name, value: { kind: "choices", choices: draft.choices } };
  }
}

/** The part of a field name after the last dot, shown as the label. The full name is the title. */
function shortName(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot >= 0 ? name.slice(dot + 1) : name;
}

export interface PdfFormPanelProps {
  fields: readonly PdfFormField[];
  busy: boolean;
  /** Set when the last save failed; shown in plain words. */
  error: string | null;
  /** Called with only the changed fields. Not called when nothing changed. */
  onSave: (inputs: PdfFormFieldInput[]) => void;
  onClose: () => void;
}

export function PdfFormPanel({ fields, busy, error, onSave, onClose }: PdfFormPanelProps) {
  const initial = useMemo(() => {
    const map = new Map<string, Draft>();
    for (const field of fields) map.set(field.name, draftOf(field));
    return map;
  }, [fields]);
  const [drafts, setDrafts] = useState<Map<string, Draft>>(() => new Map(initial));
  const headingId = useId();

  const changed = fields.flatMap((field) => {
    const draft = drafts.get(field.name);
    const original = initial.get(field.name);
    if (!draft || !original || field.readOnly || !isFillable(field)) return [];
    return sameDraft(draft, original) ? [] : [toInput(field, draft)];
  });

  const setDraft = (name: string, draft: Draft) => {
    setDrafts((current) => new Map(current).set(name, draft));
  };

  const submit = () => {
    if (changed.length === 0) return;
    onSave(changed);
  };

  return (
    <section aria-labelledby={headingId} className="pdfFormPanel" style={panelStyle}>
      <header style={headerStyle}>
        <h2 id={headingId} style={headingStyle}>
          Fill in form
        </h2>
        <button type="button" onClick={onClose} className="vr-press vr-focus" style={textButton}>
          Close
        </button>
      </header>

      {fields.length === 0 ? (
        <p style={noteStyle}>This document has no fillable form fields.</p>
      ) : (
        <div style={listStyle}>
          {fields.map((field) => (
            <FieldRow
              key={field.name}
              field={field}
              draft={drafts.get(field.name) ?? initial.get(field.name)}
              onChange={(draft) => setDraft(field.name, draft)}
              disabled={busy}
            />
          ))}
        </div>
      )}

      {error ? (
        <p role="alert" style={errorStyle}>
          {error}
        </p>
      ) : null}

      <footer style={footerStyle}>
        <span style={noteStyle} aria-live="polite">
          {changed.length === 0
            ? "No values changed."
            : `${changed.length} ${changed.length === 1 ? "value" : "values"} will be saved.`}
        </span>
        <button
          type="button"
          onClick={submit}
          disabled={busy || changed.length === 0}
          className="vr-press vr-focus"
          style={primaryButton}
        >
          {busy ? "Saving" : "Save form"}
        </button>
      </footer>
    </section>
  );
}

function isFillable(field: PdfFormField): boolean {
  return UNSUPPORTED_REASON[field.kind] === undefined;
}

function FieldRow({
  field,
  draft,
  onChange,
  disabled,
}: {
  field: PdfFormField;
  draft: Draft | undefined;
  onChange: (draft: Draft) => void;
  disabled: boolean;
}) {
  const id = useId();
  const label = (
    <span style={labelStyle} title={field.name}>
      {shortName(field.name)}
      {field.required ? <span aria-hidden="true"> *</span> : null}
    </span>
  );
  const unsupported = UNSUPPORTED_REASON[field.kind];
  if (unsupported) {
    return (
      <div style={rowStyle}>
        {label}
        <span style={noteStyle}>{unsupported}</span>
      </div>
    );
  }
  const locked = disabled || field.readOnly;
  const note = field.readOnly ? <span style={noteStyle}>Read only</span> : null;

  if (field.kind === "checkbox" && draft?.kind === "checked") {
    return (
      <div style={rowStyle}>
        <label htmlFor={id} style={checkLabelStyle}>
          <input
            id={id}
            type="checkbox"
            checked={draft.checked}
            disabled={locked}
            onChange={(event) => onChange({ kind: "checked", checked: event.target.checked })}
          />
          {shortName(field.name)}
        </label>
        {note}
      </div>
    );
  }

  if (field.kind === "radio" && draft?.kind === "choice") {
    return (
      <fieldset style={fieldsetStyle} disabled={locked}>
        <legend style={labelStyle} title={field.name}>
          {shortName(field.name)}
        </legend>
        {field.options.map((option) => {
          const optionId = `${id}-${option.export}`;
          return (
            <label key={option.export} htmlFor={optionId} style={checkLabelStyle}>
              <input
                id={optionId}
                type="radio"
                name={id}
                value={option.export}
                checked={draft.choice === option.export}
                onChange={() => onChange({ kind: "choice", choice: option.export })}
              />
              {option.label || option.export}
            </label>
          );
        })}
        {note}
      </fieldset>
    );
  }

  if (field.kind === "combo" && !field.editableCombo && draft?.kind === "choice") {
    return (
      <div style={rowStyle}>
        <label htmlFor={id} style={labelStyle} title={field.name}>
          {shortName(field.name)}
        </label>
        <select
          id={id}
          value={draft.choice}
          disabled={locked}
          onChange={(event) => onChange({ kind: "choice", choice: event.target.value })}
          style={inputStyle}
        >
          <option value="">No selection</option>
          {field.options.map((option) => (
            <option key={option.export} value={option.export}>
              {option.label || option.export}
            </option>
          ))}
        </select>
        {note}
      </div>
    );
  }

  if (field.kind === "list" && draft) {
    if (draft.kind === "choices") {
      return (
        <div style={rowStyle}>
          <label htmlFor={id} style={labelStyle} title={field.name}>
            {shortName(field.name)}
          </label>
          <select
            id={id}
            multiple
            value={draft.choices}
            disabled={locked}
            onChange={(event) =>
              onChange({
                kind: "choices",
                choices: Array.from(event.target.selectedOptions, (option) => option.value),
              })
            }
            style={inputStyle}
          >
            {field.options.map((option) => (
              <option key={option.export} value={option.export}>
                {option.label || option.export}
              </option>
            ))}
          </select>
          {note}
        </div>
      );
    }
    if (draft.kind === "choice") {
      return (
        <div style={rowStyle}>
          <label htmlFor={id} style={labelStyle} title={field.name}>
            {shortName(field.name)}
          </label>
          <select
            id={id}
            value={draft.choice}
            disabled={locked}
            onChange={(event) => onChange({ kind: "choice", choice: event.target.value })}
            style={inputStyle}
          >
            <option value="">No selection</option>
            {field.options.map((option) => (
              <option key={option.export} value={option.export}>
                {option.label || option.export}
              </option>
            ))}
          </select>
          {note}
        </div>
      );
    }
  }

  // Text fields and editable combo boxes.
  const text = draft?.kind === "text" ? draft.text : "";
  const common = {
    id,
    value: text,
    disabled: locked,
    maxLength: field.maxLen ?? undefined,
    onChange: (event: { target: { value: string } }) =>
      onChange({ kind: "text", text: event.target.value }),
    style: inputStyle,
  };
  return (
    <div style={rowStyle}>
      <label htmlFor={id} style={labelStyle} title={field.name}>
        {shortName(field.name)}
        {field.required ? <span aria-hidden="true"> *</span> : null}
      </label>
      {field.multiline ? (
        <textarea {...common} rows={3} />
      ) : (
        <input {...common} type={field.password ? "password" : "text"} />
      )}
      {note}
    </div>
  );
}

const panelStyle = {
  display: "flex",
  flexDirection: "column",
  gap: 12,
  padding: 16,
  minWidth: 260,
  maxWidth: 360,
  color: "var(--paper)",
  background: "var(--ink)",
  border: "1px solid var(--muted-2)",
  borderRadius: 8,
} as const;

const headerStyle = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
} as const;

const headingStyle = { margin: 0, fontSize: 15, fontWeight: 600 } as const;

const listStyle = {
  display: "flex",
  flexDirection: "column",
  gap: 10,
  maxHeight: "60vh",
  overflowY: "auto",
} as const;

const rowStyle = { display: "flex", flexDirection: "column", gap: 4 } as const;

const fieldsetStyle = {
  display: "flex",
  flexDirection: "column",
  gap: 4,
  margin: 0,
  padding: 0,
  border: 0,
} as const;

const labelStyle = { fontSize: 12, color: "var(--muted)", overflowWrap: "anywhere" } as const;

const checkLabelStyle = {
  display: "flex",
  alignItems: "center",
  gap: 6,
  fontSize: 13,
  color: "var(--paper)",
} as const;

const inputStyle = {
  width: "100%",
  boxSizing: "border-box",
  padding: "6px 8px",
  fontSize: 13,
  color: "var(--paper)",
  background: "var(--reader-surface)",
  border: "1px solid var(--muted-2)",
  borderRadius: 4,
} as const;

const noteStyle = { fontSize: 12, color: "var(--muted)" } as const;

const errorStyle = { margin: 0, fontSize: 12, color: "var(--paper)" } as const;

const footerStyle = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 8,
} as const;

const textButton = {
  padding: "4px 8px",
  fontSize: 12,
  color: "var(--paper)",
  background: "transparent",
  border: 0,
  cursor: "pointer",
} as const;

const primaryButton = {
  padding: "6px 14px",
  fontSize: 13,
  fontWeight: 600,
  color: "var(--ink)",
  background: "var(--paper)",
  border: 0,
  borderRadius: 6,
  cursor: "pointer",
} as const;

