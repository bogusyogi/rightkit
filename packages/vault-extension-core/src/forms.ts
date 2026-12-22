// Form classification and the rules for which fields may be fill targets. Pure: the content script reports each field as a
// FieldDescriptor (its own reading of the page) and this module decides. A hidden, disabled, zero-size or off-screen field
// neither counts toward the kind of a form nor is ever a fill target: a trap field a page hides is not a form field.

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

// The reader's description of one form control. `key` is the reader's stable handle, unique within one document.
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

// A fill target must be at least this many pixels on each side: smaller controls are traps or decoys.
export const MIN_FILL_SIDE = 8;

// The autocomplete attribute split into lowercase tokens. A value that is absurdly long is read as no hints at all,
// never partly, so a page cannot push a hint out of a truncated read.
const MAX_AUTOCOMPLETE_CHARS = 512;

export function autocompleteTokens(value: string): string[] {
  if (value.length > MAX_AUTOCOMPLETE_CHARS) return [];
  return value
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter((token) => token !== "");
}

function validViewport(viewport: Viewport): boolean {
  return Number.isFinite(viewport.width) && Number.isFinite(viewport.height) && viewport.width > 0 && viewport.height > 0;
}

// May the extension write into this field now? Enabled, shown, not type hidden, at least MIN_FILL_SIDE square, finite
// geometry, and overlapping the viewport. The reader is responsible for the topmost-hit test; this is the geometry gate.
export function isFillTarget(field: FieldDescriptor, viewport: Viewport): boolean {
  if (!validViewport(viewport)) return false;
  if (field.type.toLowerCase() === "hidden") return false;
  if (!field.visible || !field.enabled) return false;
  const { x, y, width, height } = field.box;
  if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(width) || !Number.isFinite(height)) return false;
  if (width < MIN_FILL_SIDE || height < MIN_FILL_SIDE) return false;
  if (x + width <= 0 || y + height <= 0 || x >= viewport.width || y >= viewport.height) return false;
  return true;
}

// Fields that are fill targets, in the order given.
export function fillTargets(fields: readonly FieldDescriptor[], viewport: Viewport): FieldDescriptor[] {
  return fields.filter((field) => isFillTarget(field, viewport));
}

// A form whose fields sit partly in an open shadow root and partly in the light DOM is not one form the reader can prove.
export function mixedRoots(targets: readonly FieldDescriptor[]): boolean {
  const shadow = targets.some((field) => field.inOpenShadowRoot);
  const light = targets.some((field) => !field.inOpenShadowRoot);
  return shadow && light;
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

// Autocomplete token to address role. A Map, so that a token such as "constructor" is never read from a prototype.
const ADDRESS_TOKENS = new Map<string, AddressRole>([
  ["name", "fullName"],
  ["given-name", "givenName"],
  ["family-name", "familyName"],
  ["organization", "organization"],
  ["street-address", "line1"],
  ["address-line1", "line1"],
  ["address-line2", "line2"],
  ["address-level2", "city"],
  ["address-level1", "region"],
  ["postal-code", "postalCode"],
  ["country", "country"],
  ["country-name", "country"],
  ["email", "email"],
  ["tel", "phone"],
]);

function hint(field: FieldDescriptor): string {
  return `${field.name} ${field.id}`.toLowerCase();
}

// The card role of a field, from its autocomplete tokens. Without any "cc-" token the field's name and id are read
// instead, and only for the card patterns listed here. Null when the field is not a card field.
export function cardRoleOf(field: FieldDescriptor): CardRole | null {
  const tokens = autocompleteTokens(field.autocomplete);
  if (tokens.some((token) => token.startsWith("cc-"))) {
    if (tokens.includes("cc-number")) return "number";
    if (tokens.includes("cc-csc")) return "cvc";
    if (tokens.includes("cc-exp-month")) return "expiry-month";
    if (tokens.includes("cc-exp-year")) return "expiry-year";
    if (tokens.includes("cc-exp")) return "expiry";
    if (tokens.includes("cc-name")) return "holder";
    return null;
  }
  const text = hint(field);
  if (/card.?num|cc[-_]?number/.test(text)) return "number";
  if (/cvc|cvv|csc|security.?code/.test(text)) return "cvc";
  if (/exp(iry|iration)|exp[-_ ]?(date|month|year)/.test(text)) {
    if (/month/.test(text)) return "expiry-month";
    if (/year/.test(text)) return "expiry-year";
    return "expiry";
  }
  if (/card.?holder|name.?on.?card|cc[-_]?name/.test(text)) return "holder";
  return null;
}

// The address role of a field, from its autocomplete tokens only. A field with no address token, such as a birthday,
// a title or a user name, maps to nothing and is never filled from an address.
export function addressRoleOf(field: FieldDescriptor): AddressRole | null {
  for (const token of autocompleteTokens(field.autocomplete)) {
    const role = ADDRESS_TOKENS.get(token);
    if (role !== undefined) return role;
  }
  return null;
}

function isAddressHint(token: string): boolean {
  return (
    token.startsWith("address-") || token === "street-address" || token === "postal-code" || token === "country" || token === "country-name"
  );
}

function isCardField(field: FieldDescriptor): boolean {
  return cardRoleOf(field) !== null;
}

function isAddressField(field: FieldDescriptor): boolean {
  return autocompleteTokens(field.autocomplete).some(isAddressHint);
}

function isUsernameField(field: FieldDescriptor): boolean {
  const tokens = autocompleteTokens(field.autocomplete);
  if (tokens.includes("username") || tokens.includes("email")) return true;
  const type = field.type.toLowerCase();
  const textual = type === "" || type === "text" || type === "email";
  return textual && /user|login|email|account/.test(hint(field));
}

function isCurrentPassword(field: FieldDescriptor): boolean {
  return autocompleteTokens(field.autocomplete).includes("current-password") || /(old|current|existing)[-_ ]?(pass|pwd)/.test(hint(field));
}

// The kind of a form from its fill targets. Password fields decide first: current and new password hints, then how many
// password fields there are (old, new and confirm make three). With no password field, card fields, then address fields,
// then a user name field (a username page of a multi-page sign-in) decide. Anything else is "none".
export function classifyForm(fields: readonly FieldDescriptor[], viewport: Viewport): FormKind {
  const usable = fillTargets(fields, viewport);
  const passwords = usable.filter((field) => field.type.toLowerCase() === "password");
  if (passwords.length === 0) {
    if (usable.some(isCardField)) return "card";
    if (usable.some(isAddressField)) return "address";
    if (usable.some(isUsernameField)) return "sign-in";
    return "none";
  }
  const count = passwords.length;
  const hasCurrent = passwords.some(isCurrentPassword);
  const hasNew = passwords.some((field) => autocompleteTokens(field.autocomplete).includes("new-password"));
  if (hasCurrent && hasNew) return "change-password";
  if (hasNew) return count >= 3 ? "change-password" : "sign-up";
  if (hasCurrent) return count >= 2 ? "change-password" : "sign-in";
  if (count >= 3) return "change-password";
  if (count === 2) return "sign-up";
  return "sign-in";
}
