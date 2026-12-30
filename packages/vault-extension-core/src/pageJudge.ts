// What the page's facts mean, decided by the core. These run in the background, never in the content script.
import { core } from "./loader.js";

// What is topmost at the centre of a field: the field itself, something inside it, a label whose control it is, another
// element, or nothing.
export type HitKind = "self" | "inside" | "label" | "other" | "none";

/** Raw DOM hit-test booleans at a field's centre, read mechanically by the content script. */
export interface HitFacts {
  present: boolean;
  same: boolean;
  inside: boolean;
  label: boolean;
}

/** Raw document-placement facts read mechanically by the content script. */
export interface PlaceSnapshot {
  locked: boolean;
  topFrame: boolean;
  origin: string;
  visibility: string;
}

export interface VisibilityFacts {
  inputType: string;
  ariaHidden: boolean;
  display: string;
  visibility: string;
  opacity: string;
  hit: HitKind;
}

export const MIN_VISIBLE_OPACITY = 0.1;

export function classifyHit(facts: HitFacts): HitKind {
  return core.classify_hit(facts) as HitKind;
}

export function placeRefusal(place: PlaceSnapshot, expectedOrigin: string): string | null {
  return core.place_refusal(place, expectedOrigin) ?? null;
}

export function sameFacts(seen: unknown, expected: unknown): boolean {
  return core.same_facts(seen, expected);
}

export function formUnchanged(
  connected: boolean | null,
  seen: string | null,
  described: string | null,
  expected: string | null,
): boolean {
  return core.form_unchanged(
    connected ?? undefined,
    seen ?? undefined,
    described ?? undefined,
    expected ?? undefined,
  );
}

export function judgeWriteRefusal(reply: unknown, message: unknown): string | null {
  return core.judge_write_refusal(reply, message) ?? null;
}

export function visibleToPerson(facts: VisibilityFacts): boolean {
  return core.visible_to_person(facts);
}

export function originOf(url: string): string {
  return core.origin_of(url);
}

// A submit button of a form. `formAction` is its resolved target only when it has a formaction attribute.
export interface SubmitButton {
  inForm: boolean;
  type: string;
  formAction: string | null;
}

export function submitTargetOf(formAction: string, buttons: readonly SubmitButton[]): string {
  return core.submit_target_of(formAction, buttons);
}

export function capturedPassword(values: readonly string[]): string | null {
  return core.captured_password(values) ?? null;
}

// A submitted form as the page agent sent it, judged. Null when it is not a capture.
export function judgeCapture(message: unknown): { username: string; password: string } | null {
  return core.judge_capture(message) as { username: string; password: string } | null;
}

// What the page agent must still see, for the named fields of a description, when it writes.
export function pageExpectations(described: unknown, formId: string, keys: readonly string[], origin?: string): unknown {
  return core.page_expectations(described, formId, keys, origin);
}
