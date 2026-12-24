import { useId } from "react";
import type { PdfFormField } from "./pdfFormsBridge.js";
import {
  fieldLabel,
  isStateChoice,
  type PdfFormDraft,
  type PdfFormDrafts,
  unsupportedReason,
} from "./usePdfFormDrafts.js";

// Lists the fields of a PDF form beside the page. The same fields can be filled on the page itself.
// Only changed fields are saved. Fields that cannot be filled are shown with the reason.

export interface PdfFormPanelProps {
  fields: readonly PdfFormField[];
  drafts: PdfFormDrafts;
  /** Reading: the values show but cannot be changed. */
  readOnly?: boolean;
  busy: boolean;
  /** Set when the last save failed; shown in plain words. */
  error: string | null;
  onSave: () => void;
}

export function PdfFormPanel({ fields, drafts, readOnly = false, busy, error, onSave }: PdfFormPanelProps) {
  const count = drafts.changed.length;
  return (
    <div className="pdfFormPanel" style={panelStyle}>
      {readOnly ? null : (
        <p style={noteStyle}>Type in the blue boxes on the page, or in this list.</p>
      )}
      <div style={listStyle}>
        {fields.map((field) => (
          <FieldRow
            key={field.name}
            field={field}
            draft={drafts.valueOf(field)}
            onChange={(draft) => drafts.setValue(field, draft)}
            disabled={busy || readOnly}
          />
        ))}
      </div>

      {error ? (
        <p role="alert" style={errorStyle}>
          {error}
        </p>
      ) : null}

      <footer style={footerStyle}>
        <span style={noteStyle} aria-live="polite">
          {count === 0 ? "Nothing changed yet." : `${count} ${count === 1 ? "value" : "values"} not saved.`}
        </span>
        <span style={{ display: "flex", gap: 4 }}>
          <button
            type="button"
            onClick={drafts.discard}
            disabled={busy || count === 0}
            className="vr-press vr-focus disabled:opacity-40"
            style={textButton}
          >
            Discard
          </button>
          <button
            type="button"
            onClick={onSave}
            disabled={busy || count === 0}
            className="vr-press vr-focus disabled:opacity-40"
            style={primaryButton}
          >
            {busy ? "Saving" : "Save form"}
          </button>
        </span>
      </footer>
    </div>
  );
}

function FieldRow({
  field,
  draft,
  onChange,
  disabled,
}: {
  field: PdfFormField;
  draft: PdfFormDraft;
  onChange: (draft: PdfFormDraft) => void;
  disabled: boolean;
}) {
  const id = useId();
  const label = (
    <span style={labelStyle} title={field.name}>
      {fieldLabel(field)}
      {field.required ? <span aria-hidden="true"> *</span> : null}
    </span>
  );
  const unsupported = unsupportedReason(field);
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

  if (field.kind === "checkbox" && draft.kind === "checked") {
    return (
      <div style={rowStyle}>
        <label htmlFor={id} style={checkLabelStyle}>
          <input
            id={id}
            type="checkbox"
            style={{ width: 16, height: 16, flexShrink: 0 }}
            checked={draft.checked}
            disabled={locked}
            onChange={(event) => onChange({ kind: "checked", checked: event.target.checked })}
          />
          {fieldLabel(field)}
        </label>
        {note}
      </div>
    );
  }

  if (isStateChoice(field) && draft.kind === "choice") {
    // A group of buttons often names its answers only by state.
    const options = field.options.length
      ? field.options.filter((option) => field.onStates.includes(option.export))
      : [];
    const choices = options.length
      ? options
      : field.onStates.map((state) => ({ export: state, label: state }));
    return (
      <fieldset style={fieldsetStyle} disabled={locked}>
        <legend style={labelStyle} title={field.name}>
          {fieldLabel(field)}
        </legend>
        {choices.map((option) => {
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

  if (field.kind === "combo" && !field.editableCombo && draft.kind === "choice") {
    return (
      <div style={rowStyle}>
        <label htmlFor={id} style={labelStyle} title={field.name}>
          {fieldLabel(field)}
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

  if (field.kind === "list") {
    if (draft.kind === "choices") {
      return (
        <div style={rowStyle}>
          <label htmlFor={id} style={labelStyle} title={field.name}>
            {fieldLabel(field)}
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
            {fieldLabel(field)}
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
  const text = draft.kind === "text" ? draft.text : "";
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
        {fieldLabel(field)}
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
  minHeight: 0,
  flex: 1,
  flexDirection: "column",
  gap: 12,
  color: "var(--paper)",
} as const;

const listStyle = {
  display: "flex",
  flexDirection: "column",
  gap: 10,
  flex: 1,
  minHeight: 0,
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

