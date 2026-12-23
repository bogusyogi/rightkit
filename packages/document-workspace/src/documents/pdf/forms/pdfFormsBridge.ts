// Native calls for PDF form filling. Reading the fields has no side effect. Filling returns a
// staged save (token and hash), and the save itself goes through the shared `commitPdfSave`, so
// a form fill uses the same single-use token and atomic write as every other PDF save.

import { inTauri, nativeIpc } from "@rightkit/document-core/state/tauriBridge";
import { commitPdfSave } from "../pdfBridge.js";
import type { PdfCommitResult } from "../pdfEditModel.js";
import type { PdfStagedSave } from "./pdfStagedSave.js";

/** Mirrors `FieldKind` in `forms.rs` (serde snake_case). */
export type PdfFormFieldKind =
  | "text"
  | "checkbox"
  | "radio"
  | "combo"
  | "list"
  | "push_button"
  | "signature"
  | "unknown";

/** Mirrors `FieldOption` in `forms.rs`. */
export interface PdfFormFieldOption {
  export: string;
  label: string;
}

/** Mirrors `FormField` in `forms.rs` (serde camelCase). */
export interface PdfFormField {
  name: string;
  kind: PdfFormFieldKind;
  value: string | null;
  defaultValue: string | null;
  selected: string[];
  checked: boolean | null;
  options: PdfFormFieldOption[];
  onStates: string[];
  readOnly: boolean;
  required: boolean;
  multiline: boolean;
  password: boolean;
  multiSelect: boolean;
  editableCombo: boolean;
  maxLen: number | null;
  widgetCount: number;
  /** The form's own words for the field, when it has any. */
  label: string | null;
  widgets: PdfFormWidget[];
}

/** Mirrors `FormWidget` in `forms.rs`: one place a field is drawn. */
export interface PdfFormWidget {
  /** From 1. */
  page: number;
  /** Left, bottom, right, top in PDF user space. */
  rect: [number, number, number, number];
  /** Buttons: the state this place stands for when it is on. */
  state: string | null;
}

/** A value to write, sent to `host/forms_fill.rs` as `FormFieldInput`. */
export type PdfFormFieldInput =
  | { name: string; value: { kind: "text"; text: string } }
  | { name: string; value: { kind: "checked"; checked: boolean } }
  | { name: string; value: { kind: "choice"; choice: string } }
  | { name: string; value: { kind: "choices"; choices: string[] } };

/** Mirrors `FormFillReport` in `host/forms_fill.rs`. */
export interface PdfFormFillReport {
  regenerated: string[];
  withoutAppearance: string[];
  needAppearances: boolean;
}

export interface PdfFormFillStaged extends PdfStagedSave {
  report: PdfFormFillReport;
}

function requireNative(command: string): void {
  if (!inTauri()) {
    throw { code: "unsupported_outside_tauri", message: `${command} requires the native app` };
  }
}

/** Lists the form fields of a broker-granted PDF. Read-only. */
export async function listPdfFormFields(path: string): Promise<PdfFormField[]> {
  requireNative("pdf_forms_list");
  return nativeIpc.invoke<PdfFormField[]>("pdf_forms_list", { path });
}

/** Fills the given fields of `path` (whose current bytes hash to `expectedSourceSha256`) and stages
 *  the result. Nothing is written to disk until `saveStagedPdfForm` commits the token. */
export async function prepareFormFillSave(
  path: string,
  expectedSourceSha256: string,
  inputs: readonly PdfFormFieldInput[],
): Promise<PdfFormFillStaged> {
  requireNative("pdf_forms_prepare_save");
  return nativeIpc.invoke<PdfFormFillStaged>("pdf_forms_prepare_save", {
    request: { sourcePath: path, expectedSourceSha256, inputs: [...inputs] },
  });
}

/** Writes a staged form fill to its source path, or to `targetPath` for Save As. */
export function saveStagedPdfForm(token: string, targetPath?: string): Promise<PdfCommitResult> {
  return commitPdfSave(token, targetPath);
}
