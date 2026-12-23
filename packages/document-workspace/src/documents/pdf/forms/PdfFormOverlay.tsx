import type { CSSProperties } from "react";
import type { PdfFormField } from "./pdfFormsBridge.js";
import {
  fieldLabel,
  isStateChoice,
  type PdfFormDrafts,
  unsupportedReason,
} from "./usePdfFormDrafts.js";

// The form's boxes, drawn over one page while "Fill form" is open, so a form is filled where it is
// printed. The paper stays white in dark mode, so these controls use ink on paper, not theme colours.

export interface PdfFormOverlayProps {
  pageNumber: number;
  fields: readonly PdfFormField[];
  drafts: PdfFormDrafts;
  /** Maps a rectangle in PDF user space to CSS pixels on this page. */
  toCssRect: (rect: readonly [number, number, number, number]) => {
    x: number;
    y: number;
    width: number;
    height: number;
  };
  /** CSS pixels per PDF point. */
  scale: number;
  disabled: boolean;
}

export function PdfFormOverlay({
  pageNumber,
  fields,
  drafts,
  toCssRect,
  scale,
  disabled,
}: PdfFormOverlayProps) {
  return (
    <div
      role="group"
      aria-label={`Form fields on page ${pageNumber}`}
      className="no-print"
      // A redrawn page appends its canvas after this overlay; the boxes must stay above it.
      style={{ position: "absolute", inset: 0, zIndex: 5, pointerEvents: "none" }}
    >
      {fields.flatMap((field) => {
        if (unsupportedReason(field) !== null || field.readOnly) return [];
        return field.widgets.flatMap((widget, index) => {
          if (widget.page !== pageNumber) return [];
          const box = toCssRect(widget.rect);
          return [
            <FieldBox
              key={`${field.name}-${index}`}
              field={field}
              state={widget.state}
              drafts={drafts}
              disabled={disabled}
              place={{ left: box.x, top: box.y, width: box.width, height: box.height }}
              scale={scale}
            />,
          ];
        });
      })}
    </div>
  );
}

function FieldBox({
  field,
  state,
  drafts,
  disabled,
  place,
  scale,
}: {
  field: PdfFormField;
  state: string | null;
  drafts: PdfFormDrafts;
  disabled: boolean;
  place: { left: number; top: number; width: number; height: number };
  scale: number;
}) {
  const draft = drafts.valueOf(field);
  const label = fieldLabel(field);
  const style: CSSProperties = {
    ...boxStyle,
    ...place,
    fontSize: Math.max(8, Math.min(12 * scale, place.height * 0.7)),
  };
  const common = {
    "aria-label": label,
    "aria-required": field.required,
    title: label,
    disabled,
    className: "vr-focus",
  };

  if (field.kind === "checkbox" || field.kind === "radio") {
    const several = isStateChoice(field);
    const on = several
      ? draft.kind === "choice" && state !== null && draft.choice === state
      : draft.kind === "checked" && draft.checked;
    return (
      <button
        type="button"
        role={field.kind}
        aria-checked={on}
        {...common}
        style={{
          ...style,
          padding: 0,
          lineHeight: 1,
          borderRadius: field.kind === "radio" ? "50%" : 2,
          fontSize: Math.min(place.width, place.height) * 0.9,
        }}
        onClick={() => {
          if (!several) drafts.setValue(field, { kind: "checked", checked: !on });
          else if (state !== null && !(on && field.kind === "radio")) {
            drafts.setValue(field, { kind: "choice", choice: on ? "" : state });
          }
        }}
      >
        {on ? (field.kind === "radio" ? "●" : "✓") : ""}
      </button>
    );
  }

  if (draft.kind === "choice" || draft.kind === "choices") {
    return (
      <select
        {...common}
        multiple={draft.kind === "choices"}
        value={draft.kind === "choices" ? draft.choices : draft.choice}
        style={style}
        onChange={(event) =>
          drafts.setValue(
            field,
            draft.kind === "choices"
              ? {
                  kind: "choices",
                  choices: Array.from(event.target.selectedOptions, (option) => option.value),
                }
              : { kind: "choice", choice: event.target.value },
          )
        }
      >
        {draft.kind === "choice" ? <option value="">No selection</option> : null}
        {field.options.map((option) => (
          <option key={option.export} value={option.export}>
            {option.label || option.export}
          </option>
        ))}
      </select>
    );
  }

  const text = {
    ...common,
    value: draft.kind === "text" ? draft.text : "",
    maxLength: field.maxLen ?? undefined,
    style,
    onChange: (event: { target: { value: string } }) =>
      drafts.setValue(field, { kind: "text", text: event.target.value }),
  };
  return field.multiline ? <textarea {...text} /> : <input type="text" {...text} />;
}

const boxStyle = {
  position: "absolute",
  boxSizing: "border-box",
  margin: 0,
  padding: "0 2px",
  color: "#111",
  background: "#e8f0fe",
  border: "1px solid #7a9bd1",
  borderRadius: 2,
  resize: "none",
  pointerEvents: "auto",
  colorScheme: "light",
  fontFamily: "Helvetica, Arial, sans-serif",
} as const;
