// The binding a fill plan is made for and the checks before any plan, decided by the core. A plan never contains a submit.
import type { FillTarget } from "./frames.js";
import type { FieldDescriptor, Viewport } from "./forms.js";
import { core } from "./loader.js";
import { Secret } from "./secret.js";

export interface FormBinding {
  tabId: number;
  frameId: number;
  documentId: string;
  // The frame's own origin, exactly as proposeOrigin returns it.
  origin: string;
  // The reader's stable handle for the form within the document.
  formId: string;
  // The form's resolved submission URL, or null when the form has none.
  formAction: string | null;
}

export interface FillInput {
  binding: FormBinding;
  // The frame the owner's fill is allowed in, as returned by checkFillFrame.
  target: FillTarget;
  fields: readonly FieldDescriptor[];
  viewport: Viewport;
}

// One field write. `value` is a Secret: it never prints, serializes or logs by accident.
export interface PlanStep {
  fieldKey: string;
  role: string;
  label: string;
  value: Secret;
}

// What the owner is shown before anything is written: field and label, never a value.
export interface PreviewItem {
  fieldKey: string;
  role: string;
  label: string;
}

export interface FillPlan {
  binding: FormBinding;
  selectionId: string;
  steps: PlanStep[];
  preview: PreviewItem[];
}

export type PlanVerdict = { ok: true; plan: FillPlan } | { ok: false; reason: string };

export type GuardVerdict = { ok: true; targets: FieldDescriptor[] } | { ok: false; reason: string };

export function checkBinding(binding: FormBinding): string | null {
  return core.check_binding(binding) ?? null;
}

export function bindingMatchesTarget(binding: FormBinding, target: FillTarget): boolean {
  return core.binding_matches_target(binding, target);
}

export function guardForm(input: FillInput): GuardVerdict {
  const verdict = core.guard_form(input) as { ok: true; positions: number[] } | { ok: false; reason: string };
  return verdict.ok ? { ok: true, targets: verdict.positions.map((at) => input.fields[at] as FieldDescriptor) } : verdict;
}

export function bindingUnchanged(before: FormBinding, after: FormBinding): boolean {
  return core.binding_unchanged(before, after);
}

export function plainText(value: string, max: number): boolean {
  return core.plain_text(value, max);
}

export const MAX_SELECTION_ID_CHARS = 256;

// A plan as the core made it, its values boxed.
export function boxed(input: FillInput, made: unknown): PlanVerdict {
  const verdict = made as { ok: true; plan: Omit<FillPlan, "steps"> & { steps: (Omit<PlanStep, "value"> & { value: string })[] } } | { ok: false; reason: string };
  if (!verdict.ok) return verdict;
  const steps = verdict.plan.steps.map((step) => ({ ...step, value: new Secret(step.value) }));
  return { ok: true, plan: { ...verdict.plan, binding: input.binding, steps } };
}
