// Page-side rules: whether a field is visible to a person, where a form sends its fields, and which password a submitted form
// captures. Pure: the caller reads the page and passes plain facts in. The browser's own facts (computed style,
// the element at a point, the form's action) come from the page. This module has no imports.

// What is topmost at the centre of a field: the field itself, something inside it, a label whose control it is, another
// element, or nothing.
export type HitKind = "self" | "inside" | "label" | "other" | "none";

export interface VisibilityFacts {
  inputType: string;
  ariaHidden: boolean;
  display: string;
  visibility: string;
  opacity: string;
  hit: HitKind;
}

// Below this opacity a field is not shown to a person.
export const MIN_VISIBLE_OPACITY = 0.1;

// Visible to a person: shown, not transparent, not hidden from assistive technology, and the topmost thing at its centre
// is the field, part of it, or its label. An overlay or a transparent trap field is not visible.
export function visibleToPerson(facts: VisibilityFacts): boolean {
  if (facts.inputType === "hidden" || facts.ariaHidden) return false;
  if (facts.display === "none" || facts.visibility !== "visible") return false;
  if (Number.parseFloat(facts.opacity) < MIN_VISIBLE_OPACITY) return false;
  return facts.hit === "self" || facts.hit === "inside" || facts.hit === "label";
}

// The origin of a URL, or "" when it does not parse.
export function originOf(url: string): string {
  try {
    return new URL(url).origin;
  } catch {
    return "";
  }
}

// A submit button of a form, as the page reports it: whether it belongs to the form, its type, and its own target.
// `formAction` is the button's resolved target only when it has a formaction attribute, and null when it has none: a
// browser's button.formAction without the attribute is the document's URL, which must never stand in for the form's.
export interface SubmitButton {
  inForm: boolean;
  type: string;
  formAction: string | null;
}

// Where a form sends its fields. Its own action, unless one of its submit buttons names a target on another origin: that
// target is reported in place of the form's, so the core refuses the form. Buttons that are not submits of this form, or
// that name no target of their own, are ignored.
export function submitTargetOf(formAction: string, buttons: readonly SubmitButton[]): string {
  for (const button of buttons) {
    if (!button.inForm || (button.type !== "submit" && button.type !== "image")) continue;
    if (button.formAction === null) continue;
    if (originOf(button.formAction) !== originOf(formAction)) return button.formAction;
  }
  return formAction;
}

// The password a submitted form captures: one password, or two equal ones (sign up with confirmation). `values` are the
// values of the form's usable password fields, in order. Null when the form is not a capture, or the password is empty.
export function capturedPassword(values: readonly string[]): string | null {
  const first = values[0];
  if (first === undefined || first === "" || values.length > 2 || new Set(values).size !== 1) return null;
  return first;
}
