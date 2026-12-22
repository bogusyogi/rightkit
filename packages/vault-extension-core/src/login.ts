// Login and page rules: the page report a content script sends is checked by type and size; the login form a password fill
// goes to, its password field and its user name field are chosen; a card or an identity fill is refused unless a form of
// that kind is on the page; and a plan is made from the first form that accepts it and is still the same place. Pure: the
// background reads the browser and the page, and delivers the plan. The reason codes are the same ones the app words.

import { type FillTarget } from "./frames.js";
import { type FieldDescriptor, type FormKind, type Viewport, classifyForm, fillTargets, isFillTarget } from "./forms.js";
import { type FillInput, type FormBinding, type PlanVerdict, bindingUnchanged, guardForm } from "./plan.js";

// Bounds on a page report. A report over a bound is not read at all: a page cannot push a huge description through.
export const MAX_FORMS = 100;
export const MAX_FIELDS = 300;
export const MAX_FIELD_TEXT = 2048;
const MAX_FORM_ID_CHARS = 128;
const MAX_NAME_CHARS = 256;
const MAX_TYPE_CHARS = 32;

// The formId the reader gives the fields that are in no form. The reader and this module use the same name.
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

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function isShortText(value: unknown, max: number): value is string {
  return typeof value === "string" && value.length <= max;
}

// One field of a report. Every value is checked by type and size; any other shape is not a field.
function parseField(raw: unknown): FieldDescriptor | null {
  if (!isRecord(raw)) return null;
  const key = raw.key;
  const type = raw.type;
  const autocomplete = raw.autocomplete;
  const name = raw.name;
  const id = raw.id;
  const visible = raw.visible;
  const enabled = raw.enabled;
  const inOpenShadowRoot = raw.inOpenShadowRoot;
  if (!isShortText(key, MAX_FIELD_TEXT) || key === "") return null;
  if (!isShortText(type, MAX_TYPE_CHARS) || !isShortText(autocomplete, MAX_FIELD_TEXT)) return null;
  if (!isShortText(name, MAX_NAME_CHARS) || !isShortText(id, MAX_NAME_CHARS)) return null;
  if (typeof visible !== "boolean" || typeof enabled !== "boolean" || typeof inOpenShadowRoot !== "boolean") return null;
  const box = raw.box;
  if (!isRecord(box)) return null;
  const x = box.x;
  const y = box.y;
  const width = box.width;
  const height = box.height;
  if (!isFiniteNumber(x) || !isFiniteNumber(y) || !isFiniteNumber(width) || !isFiniteNumber(height)) return null;
  return { key, type, autocomplete, name, id, visible, enabled, box: { x, y, width, height }, inOpenShadowRoot };
}

// The document order of the report's fields: each field key exactly once, and no other key. Null otherwise.
function checkedOrder(raw: unknown, forms: readonly PageForm[]): string[] | null {
  if (!Array.isArray(raw) || raw.length > MAX_FIELDS) return null;
  const known = new Set<string>();
  let total = 0;
  for (const form of forms) {
    for (const field of form.fields) {
      known.add(field.key);
      total += 1;
    }
  }
  if (known.size !== total || raw.length !== total) return null;
  const seen = new Set<string>();
  const order: string[] = [];
  for (const key of raw) {
    if (typeof key !== "string" || !known.has(key) || seen.has(key)) return null;
    seen.add(key);
    order.push(key);
  }
  return order;
}

// The page report a content script sends for a describe, or null when any part of it is not as described.
export function parsePageReport(raw: unknown): PageReport | null {
  if (!isRecord(raw)) return null;
  const viewport = raw.viewport;
  const forms = raw.forms;
  if (!isRecord(viewport) || !Array.isArray(forms)) return null;
  const width = viewport.width;
  const height = viewport.height;
  if (!isFiniteNumber(width) || !isFiniteNumber(height)) return null;
  if (forms.length > MAX_FORMS) return null;
  const out: PageForm[] = [];
  for (const form of forms) {
    if (!isRecord(form)) return null;
    const formId = form.formId;
    const rawAction = form.formAction;
    if (!isShortText(formId, MAX_FORM_ID_CHARS) || formId === "") return null;
    let formAction: string | null;
    if (rawAction === null) formAction = null;
    else if (isShortText(rawAction, MAX_FIELD_TEXT)) formAction = rawAction;
    else return null;
    const fields = form.fields;
    if (!Array.isArray(fields) || fields.length > MAX_FIELDS) return null;
    const parsed: FieldDescriptor[] = [];
    for (const item of fields) {
      const field = parseField(item);
      if (field === null) return null;
      parsed.push(field);
    }
    out.push({ formId, formAction, fields: parsed });
  }
  const documentOrder = checkedOrder(raw.documentOrder, out);
  if (documentOrder === null) return null;
  return { viewport: { width, height }, forms: out, documentOrder };
}

// The place a plan is made for, from one form of a report and the verified target.
export function bindingFor(form: PageForm, target: FillTarget): FormBinding {
  return {
    tabId: target.tabId,
    frameId: target.frameId,
    documentId: target.documentId,
    origin: target.origin,
    formId: form.formId,
    formAction: form.formAction,
  };
}

export type LoginVerdict =
  | { ok: true; formId: string; passwordKey: string; usernameKey: string | null }
  | { ok: false; reason: string };

const TEXT_LIKE_TYPES: ReadonlySet<string> = new Set(["text", "email", "tel"]);

// The user name field a password fill writes first: the last text-like fill target before the password in the same form,
// in the page's document order. Null when there is none.
export function usernameKeyFor(fields: readonly FieldDescriptor[], passwordKey: string, viewport: Viewport): string | null {
  let found: string | null = null;
  for (const field of fields) {
    if (field.key === passwordKey) return found;
    if (TEXT_LIKE_TYPES.has(field.type.toLowerCase()) && isFillTarget(field, viewport)) found = field.key;
  }
  return null;
}

// The user name field for a password. A password in a form takes it from that form. A password in no form takes it from
// the whole page in document order, as the reader searched the whole document before the core chose the login.
export function userNameKeyOnPage(page: PageReport, formId: string, passwordKey: string): string | null {
  if (formId !== FORMLESS_FORM_ID) {
    const form = page.forms.find((candidate) => candidate.formId === formId);
    return form ? usernameKeyFor(form.fields, passwordKey, page.viewport) : null;
  }
  const byKey = new Map<string, FieldDescriptor>();
  for (const form of page.forms) {
    for (const field of form.fields) byKey.set(field.key, field);
  }
  const ordered: FieldDescriptor[] = [];
  for (const key of page.documentOrder) {
    const field = byKey.get(key);
    if (field !== undefined) ordered.push(field);
  }
  return usernameKeyFor(ordered, passwordKey, page.viewport);
}

// The login form a password fill goes to: the first sign-in or change-password form on the page that has a password
// field to fill. A user name only form (a first step of a multi-step sign-in) is passed over. The chosen form must pass
// the common guard for this place (a cross-origin submit or an unverified binding is refused with the guard's reason),
// and it must have exactly one password field among its fill targets. No login form refuses with "no_login_form".
export function chooseLogin(page: PageReport, target: FillTarget): LoginVerdict {
  for (const form of page.forms) {
    const kind = classifyForm(form.fields, page.viewport);
    if (kind !== "sign-in" && kind !== "change-password") continue;
    if (!fillTargets(form.fields, page.viewport).some((field) => field.type.toLowerCase() === "password")) continue;
    const verdict = guardForm({ binding: bindingFor(form, target), target, fields: form.fields, viewport: page.viewport });
    if (!verdict.ok) return { ok: false, reason: verdict.reason };
    const passwords = verdict.targets.filter((field) => field.type.toLowerCase() === "password");
    const only = passwords.length === 1 ? passwords[0] : undefined;
    if (only === undefined) return { ok: false, reason: "ambiguous_fields" };
    return {
      ok: true,
      formId: form.formId,
      passwordKey: only.key,
      usernameKey: userNameKeyOnPage(page, form.formId, only.key),
    };
  }
  return { ok: false, reason: "no_login_form" };
}

export type FormOfKindVerdict = { ok: true; formId: string } | { ok: false; reason: string };

// The first form of one of the given kinds that passes the common guard for this place. None refuses with `refusal`, the
// reason the app words for that fill. The check is made before any secret is asked for.
export function formOfKind(page: PageReport, target: FillTarget, kinds: readonly FormKind[], refusal: string): FormOfKindVerdict {
  for (const form of page.forms) {
    if (!kinds.includes(classifyForm(form.fields, page.viewport))) continue;
    const verdict = guardForm({ binding: bindingFor(form, target), target, fields: form.fields, viewport: page.viewport });
    if (verdict.ok) return { ok: true, formId: form.formId };
  }
  return { ok: false, reason: refusal };
}

// The first form on the page that the plan accepts for this fill. The form must still be the same place it was before
// the host was asked (bindingUnchanged); a form that changed in between is refused, never filled. Without an accepting
// form the refusal is the first form's reason, or "nothing_to_fill" for a page with no form.
export function planOnPage(
  before: PageReport,
  after: PageReport,
  target: FillTarget,
  plan: (input: FillInput) => PlanVerdict,
): PlanVerdict {
  const reasons: string[] = [];
  for (const form of after.forms) {
    const binding = bindingFor(form, target);
    const verdict = plan({ binding, target, fields: form.fields, viewport: after.viewport });
    if (!verdict.ok) {
      reasons.push(verdict.reason);
      continue;
    }
    const earlier = before.forms.find((candidate) => candidate.formId === form.formId);
    if (!earlier || !bindingUnchanged(bindingFor(earlier, target), binding)) return { ok: false, reason: "binding_changed" };
    return verdict;
  }
  const first = reasons.length > 0 ? reasons[0] : undefined;
  return { ok: false, reason: first ?? "nothing_to_fill" };
}
