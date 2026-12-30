// Login and page rules, decided by the core: the page report is checked by type and size, the login form and its fields are
// chosen, and a plan is made from the first form that accepts it and is still the same place.
import type { FillTarget } from "./frames.js";
import type { FieldDescriptor, FormKind, Viewport } from "./forms.js";
import { core } from "./loader.js";
import type { FillInput, FormBinding, PlanVerdict } from "./plan.js";

// Bounds on a page report. A report over a bound is not read at all.
export const MAX_FORMS = 100;
export const MAX_FIELDS = 300;
export const MAX_FIELD_TEXT = 2048;

// The formId of the fields that are in no form.
export const FORMLESS_FORM_ID = "document";

export interface PageForm {
  formId: string;
  formAction: string | null;
  fields: FieldDescriptor[];
}

export interface PageReport {
  viewport: Viewport;
  forms: PageForm[];
  // The key of every field in the report, once each, in document order across all forms.
  documentOrder: string[];
}

export function parsePageReport(raw: unknown): PageReport | null {
  return core.parse_page_report(raw) as PageReport | null;
}

export function bindingFor(form: PageForm, target: FillTarget): FormBinding {
  return core.binding_for(form, target) as FormBinding;
}

export type LoginVerdict =
  | { ok: true; formId: string; passwordKey: string; usernameKey: string | null }
  | { ok: false; reason: string };

export function usernameKeyFor(fields: readonly FieldDescriptor[], passwordKey: string, viewport: Viewport): string | null {
  return core.username_key_for(fields, passwordKey, viewport) ?? null;
}

export function userNameKeyOnPage(page: PageReport, formId: string, passwordKey: string): string | null {
  return core.username_key_on_page(page, formId, passwordKey) ?? null;
}

export function chooseLogin(page: PageReport, target: FillTarget): LoginVerdict {
  return core.choose_login(page, target) as LoginVerdict;
}

export type FormOfKindVerdict = { ok: true; formId: string } | { ok: false; reason: string };

export function formOfKind(page: PageReport, target: FillTarget, kinds: readonly FormKind[], refusal: string): FormOfKindVerdict {
  return core.form_of_kind(page, target, kinds, refusal) as FormOfKindVerdict;
}

export function planOnPage(
  before: PageReport,
  after: PageReport,
  target: FillTarget,
  plan: (input: FillInput) => PlanVerdict,
): PlanVerdict {
  return core.plan_on_page(before, after, target, plan) as PlanVerdict;
}
