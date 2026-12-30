// Form classification and which fields may be fill targets, decided by the core from each field as it was described.
import { core } from "./loader.js";

export type FormKind = "sign-in" | "sign-up" | "change-password" | "card" | "address" | "none";

// Position and size in CSS pixels, relative to the top of the viewport.
export interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface Viewport {
  width: number;
  height: number;
}

// One form control as the rules read it. `key` is the reader's stable handle, unique within one document.
export interface FieldDescriptor {
  key: string;
  type: string;
  autocomplete: string;
  name: string;
  id: string;
  visible: boolean;
  enabled: boolean;
  box: Box;
  inOpenShadowRoot: boolean;
}

export const MIN_FILL_SIDE = 8;

export function autocompleteTokens(value: string): string[] {
  return core.autocomplete_tokens(value) as string[];
}

export function fillTargets(fields: readonly FieldDescriptor[], viewport: Viewport): FieldDescriptor[] {
  return (core.fill_target_positions(fields, viewport) as number[]).map((at) => fields[at] as FieldDescriptor);
}

export function isFillTarget(field: FieldDescriptor, viewport: Viewport): boolean {
  return fillTargets([field], viewport).length === 1;
}

export function mixedRoots(targets: readonly FieldDescriptor[]): boolean {
  return core.mixed_roots(targets);
}

export type CardRole = "holder" | "number" | "expiry" | "expiry-month" | "expiry-year" | "cvc";

export type AddressRole =
  | "fullName"
  | "givenName"
  | "familyName"
  | "organization"
  | "line1"
  | "line2"
  | "city"
  | "region"
  | "postalCode"
  | "country"
  | "email"
  | "phone";

export function cardRoleOf(field: FieldDescriptor): CardRole | null {
  return (core.card_role_of(field) as CardRole | undefined) ?? null;
}

export function addressRoleOf(field: FieldDescriptor): AddressRole | null {
  return (core.address_role_of(field) as AddressRole | undefined) ?? null;
}

export function classifyForm(fields: readonly FieldDescriptor[], viewport: Viewport): FormKind {
  return core.classify_form(fields, viewport) as FormKind;
}
