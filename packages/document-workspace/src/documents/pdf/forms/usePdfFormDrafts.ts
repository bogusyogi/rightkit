import { useCallback, useMemo, useState } from "react";
import type { PdfFormField, PdfFormFieldInput } from "./pdfFormsBridge.js";

// The values typed into a form but not saved yet. The panel and the boxes on the page both edit
// these, so a value shows in both places at once.

export type PdfFormDraft =
  | { kind: "text"; text: string }
  | { kind: "checked"; checked: boolean }
  | { kind: "choice"; choice: string }
  | { kind: "choices"; choices: string[] };

/** A button whose places on the page stand for different answers: one of them can be on. */
export function isStateChoice(field: PdfFormField): boolean {
  return field.kind === "radio" || (field.kind === "checkbox" && field.onStates.length > 1);
}

/** Why a field cannot be filled, or null when it can. */
export function unsupportedReason(field: PdfFormField): string | null {
  if (field.kind === "signature") return "Signature fields cannot be filled here.";
  if (field.kind === "push_button") return "Buttons cannot be filled here.";
  if (field.kind === "unknown") return "This kind of field cannot be filled here.";
  if (field.password) return "Password fields cannot be filled here.";
  return null;
}

/** The form's own words for the field, or the last part of its program name. */
export function fieldLabel(field: PdfFormField): string {
  if (field.label) return field.label;
  return field.name.slice(field.name.lastIndexOf(".") + 1);
}

function draftOf(field: PdfFormField): PdfFormDraft {
  if (isStateChoice(field)) {
    return { kind: "choice", choice: field.value === "Off" ? "" : (field.value ?? "") };
  }
  switch (field.kind) {
    case "checkbox":
      return { kind: "checked", checked: field.checked === true };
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

function toInput(field: PdfFormField, draft: PdfFormDraft): PdfFormFieldInput {
  const { name } = field;
  switch (draft.kind) {
    case "text":
      return { name, value: { kind: "text", text: draft.text } };
    case "checked":
      return { name, value: { kind: "checked", checked: draft.checked } };
    case "choice":
      if (draft.choice === "" && isStateChoice(field)) {
        return { name, value: { kind: "checked", checked: false } };
      }
      if (draft.choice === "" && field.kind === "list") {
        return { name, value: { kind: "choices", choices: [] } };
      }
      return { name, value: { kind: "choice", choice: draft.choice } };
    case "choices":
      return { name, value: { kind: "choices", choices: draft.choices } };
  }
}

export interface PdfFormDrafts {
  valueOf: (field: PdfFormField) => PdfFormDraft;
  setValue: (field: PdfFormField, draft: PdfFormDraft) => void;
  /** Only the fields whose value differs from the file. */
  changed: PdfFormFieldInput[];
  discard: () => void;
}

/** `source` is the loaded document: its values stay when its fields are listed again. */
export function usePdfFormDrafts(fields: readonly PdfFormField[], source: unknown): PdfFormDrafts {
  const [typed, setTyped] = useState<{
    source: unknown;
    values: ReadonlyMap<string, PdfFormDraft>;
  }>({ source, values: new Map() });
  const values = useMemo<ReadonlyMap<string, PdfFormDraft>>(
    () => (typed.source === source ? typed.values : new Map()),
    [typed, source],
  );

  const valueOf = useCallback(
    (field: PdfFormField) => values.get(field.name) ?? draftOf(field),
    [values],
  );
  const setValue = useCallback(
    (field: PdfFormField, draft: PdfFormDraft) => {
      setTyped((current) => {
        const next = new Map(current.source === source ? current.values : []);
        if (JSON.stringify(draft) === JSON.stringify(draftOf(field))) next.delete(field.name);
        else next.set(field.name, draft);
        return { source, values: next };
      });
    },
    [source],
  );
  const discard = useCallback(() => setTyped({ source, values: new Map() }), [source]);
  const changed = useMemo(
    () =>
      fields.flatMap((field) => {
        const draft = values.get(field.name);
        return draft ? [toInput(field, draft)] : [];
      }),
    [fields, values],
  );
  return useMemo(
    () => ({ valueOf, setValue, changed, discard }),
    [valueOf, setValue, changed, discard],
  );
}
