// Shared rules for a fill plan: the binding a plan is made for, the checks that must pass before any plan is made, and the
// check that the binding has not changed before the plan is used. Pure. A plan never contains a submit: it lists field
// writes only, and the app performs them one by one after `bindingUnchanged` says the place is still the same.

import { type FillTarget, proposeOrigin } from "./frames.js";
import { type FieldDescriptor, type Viewport, fillTargets, mixedRoots } from "./forms.js";
import { Secret } from "./secret.js";

// The place a plan is made for. The reader fills these from the browser's report; the core compares them, never trusts them.
export interface FormBinding {
  tabId: number;
  frameId: number;
  documentId: string;
  // The frame's own origin, exactly as proposeOrigin returns it (scheme, host and port).
  origin: string;
  // The reader's stable handle for the form within the document.
  formId: string;
  // The form's resolved submission URL, or null when the form has none.
  formAction: string | null;
}

export interface FillInput {
  binding: FormBinding;
  // The frame the owner's fill is allowed in, as returned by checkFillFrame. The binding must name exactly this frame
  // and document; a plan made for any other place is refused.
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

const MAX_ID_CHARS = 256;

// Why the binding may not be used at all, or null. The origin must be the canonical proposal of itself, and a form
// that submits anywhere must submit to the same origin over https. A submit target is never followed or used.
export function checkBinding(binding: FormBinding): string | null {
  if (!Number.isSafeInteger(binding.tabId) || !Number.isSafeInteger(binding.frameId)) return "bad_binding";
  if (binding.documentId === "" || binding.formId === "" || binding.formId.length > MAX_ID_CHARS) return "bad_binding";
  const origin = proposeOrigin(binding.origin);
  if (!origin.ok || origin.origin !== binding.origin) return "bad_origin";
  if (binding.formAction === null) return null;
  const action = proposeOrigin(binding.formAction);
  if (!action.ok) return action.reason === "insecure_page" ? "submit_not_https" : "submit_refused";
  if (action.origin !== binding.origin) return "submit_cross_origin";
  return null;
}

// True only when the binding names the very tab, frame, document and origin that checkFillFrame verified. The binding
// is the caller's claim; the target is the core's own check, and the claim must match it exactly.
export function bindingMatchesTarget(binding: FormBinding, target: FillTarget): boolean {
  return (
    binding.tabId === target.tabId &&
    binding.frameId === target.frameId &&
    binding.documentId === target.documentId &&
    binding.origin === target.origin
  );
}

// The common gate for every plan: a usable binding, a binding that matches the verified target, fill targets that exist,
// and fields that do not mix a shadow root with the light DOM.
export function guardForm(input: FillInput): GuardVerdict {
  const bad = checkBinding(input.binding);
  if (bad !== null) return { ok: false, reason: bad };
  if (!bindingMatchesTarget(input.binding, input.target)) return { ok: false, reason: "binding_not_verified" };
  const targets = fillTargets(input.fields, input.viewport);
  if (targets.length === 0) return { ok: false, reason: "no_fields" };
  if (mixedRoots(targets)) return { ok: false, reason: "mixed_roots" };
  return { ok: true, targets };
}

// Every binding member is compared. Any difference means the place changed between planning and writing.
export function bindingUnchanged(before: FormBinding, after: FormBinding): boolean {
  return (
    before.tabId === after.tabId &&
    before.frameId === after.frameId &&
    before.documentId === after.documentId &&
    before.origin === after.origin &&
    before.formId === after.formId &&
    before.formAction === after.formAction
  );
}

// Plain text a person typed or chose: no control characters, and at most `max` characters by code point.
export function plainText(value: string, max: number): boolean {
  if (Array.from(value).length > max) return false;
  for (const ch of value) {
    const code = ch.codePointAt(0) ?? 0;
    if (code < 0x20 || (code >= 0x7f && code <= 0x9f)) return false;
  }
  return true;
}

export const MAX_SELECTION_ID_CHARS = MAX_ID_CHARS;
