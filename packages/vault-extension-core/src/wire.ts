// The native host's wire, as the background speaks it: request bodies, the replies that are not secrets, and the login,
// card and identity fills that run through the core's transaction. Host replies and page messages are data: each field is
// checked by type before use. No browser API is called here: the caller passes the host and page calls in.

import { type AddressLabels, type AddressSelection, planAddressFill } from "./address.js";
import { type CardLabels, type CardSelection, planCardFill } from "./card.js";
import { type FillPorts, fillTransaction, untilApproved } from "./fill.js";
import type { FormKind } from "./forms.js";
import type { FillTarget, Summary } from "./frames.js";
import {
  type PageReport,
  MAX_FIELDS,
  chooseLogin,
  formOfKind,
  parsePageReport,
  planOnPage,
  userNameKeyOnPage,
} from "./login.js";
import { PAGE_MESSAGES } from "./page.js";
import type { FillPlan } from "./plan.js";
import { Refusal } from "./refusal.js";

// A card or an identity as the popup offers it: no secret.
export interface ProfileChoice {
  id: string;
  title: string;
  label: string;
  address: string | null;
}

export function pageParams(target: FillTarget): Record<string, unknown> {
  return { origin: target.origin, top_origin: target.topOrigin, frame_id: target.frameId };
}

function textOf(value: unknown): string {
  return typeof value === "string" ? value : "";
}

export function validItemId(value: unknown, maxChars: number): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= maxChars;
}

function itemsOf(found: Record<string, unknown>, max: number): Record<string, unknown>[] {
  return (Array.isArray(found.items) ? found.items : []).slice(0, max) as Record<string, unknown>[];
}

export function summariesOf(found: Record<string, unknown>, max: number): Summary[] {
  return itemsOf(found, max).map((i) => ({
    id: String(i.id),
    title: String(i.title ?? ""),
    username: String(i.username ?? ""),
  }));
}

export function profileChoicesOf(found: Record<string, unknown>, max: number): ProfileChoice[] {
  return itemsOf(found, max).map((i) => ({
    id: String(i.id),
    title: String(i.title ?? ""),
    label: String(i.label ?? ""),
    address: typeof i.address === "string" ? i.address : null,
  }));
}

// The formId the capture gives the submitted form. The core's rule for a password in a form applies to it.
const CAPTURE_FORM = "submitted";

// The user name of a submitted login. The core chooses the field from the submitted form's own description, and only the
// text the content script sent for that field is kept. A malformed description or value refuses the capture.
export function capturedUsername(message: Record<string, unknown>): string {
  const report = parsePageReport({
    viewport: message.viewport,
    forms: [{ formId: CAPTURE_FORM, formAction: null, fields: message.fields }],
    documentOrder: message.documentOrder,
  });
  if (report === null || typeof message.passwordKey !== "string") throw new Refusal("bad_message");
  const sent = message.values;
  if (typeof sent !== "object" || sent === null || Array.isArray(sent)) throw new Refusal("bad_message");
  const key = userNameKeyOnPage(report, CAPTURE_FORM, message.passwordKey);
  if (key === null) return "";
  const found = Object.entries(sent).slice(0, MAX_FIELDS).find(([name]) => name === key);
  const value = found?.[1];
  return typeof value === "string" ? value : "";
}

// The body of a capture request: a new login, or an update of the item the owner was offered.
export function captureParams(
  target: FillTarget,
  captured: { username: string; password: string },
  updateId: unknown,
): Record<string, unknown> {
  const params: Record<string, unknown> = { ...pageParams(target), username: captured.username, password: captured.password };
  if (typeof updateId === "string" && updateId.length > 0) params.item_id = updateId;
  return params;
}

// What the fills read and call. `call` is one request to the host; `send` is one message to the content script of exactly
// that document.
export interface FillWire {
  ports: FillPorts;
  call(method: string, params: Record<string, unknown>): Promise<Record<string, unknown>>;
  send(tabId: number, documentId: string, message: Record<string, unknown>): Promise<unknown>;
  maxItemIdChars: number;
  cardLabels: CardLabels;
  addressLabels: AddressLabels;
}

// Sends one value-carrying message and refuses unless the page says it was written.
async function written(wire: FillWire, tabId: number, target: FillTarget, message: Record<string, unknown>): Promise<void> {
  const reply = (await wire.send(tabId, target.documentId, message)) as { ok?: unknown; reason?: unknown } | undefined;
  if (!reply || reply.ok !== true) throw new Refusal(typeof reply?.reason === "string" ? reply.reason : "fill_failed");
}

// Writes the plan's field values in the page. The values leave this process only here, at delivery.
function deliverPlan(wire: FillWire, tabId: number, target: FillTarget, plan: FillPlan): Promise<void> {
  const steps = plan.steps.map((step) => ({ fieldKey: step.fieldKey, value: step.value.reveal() }));
  return written(wire, tabId, target, {
    type: PAGE_MESSAGES.write,
    origin: target.origin,
    formId: plan.binding.formId,
    steps,
  });
}

// Refuses before any secret is asked for when no form on the page is of a kind this fill takes and passes the core's own
// guard for its place. Without it the owner would be asked for a card or an identity the page could never take.
function requireFormOfKind(page: PageReport, target: FillTarget, kinds: readonly FormKind[], refusal: string): void {
  const verdict = formOfKind(page, target, kinds, refusal);
  if (!verdict.ok) throw new Refusal(verdict.reason);
}

// The login form a password fill goes to, as the core chooses it from this description.
function loginOrRefuse(page: PageReport, target: FillTarget): { formId: string; passwordKey: string; usernameKey: string | null } {
  const verdict = chooseLogin(page, target);
  if (!verdict.ok) throw new Refusal(verdict.reason);
  return verdict;
}

export async function fillLogin(wire: FillWire, tabId: number, itemId: unknown): Promise<void> {
  if (!validItemId(itemId, wire.maxItemIdChars)) throw new Refusal("bad_item");
  const item = itemId;
  await fillTransaction(wire.ports, tabId, "fill", {
    // Refuses before any secret is asked for when the page has no login form the core accepts here.
    precheck: (page, target) => {
      loginOrRefuse(page, target);
    },
    ask: (target) => wire.call("fill", { ...pageParams(target), item_id: item }),
    check: (secret) => {
      const password = secret.password;
      if (typeof password !== "string" || password === "") throw new Refusal("no_secret");
    },
    // The core chooses the login form, its password field and its user name field from a fresh description of this
    // document; the content script only confirms that the same handles still name the same place.
    plan: (pages, target, secret) => ({
      ...loginOrRefuse(pages.after, target),
      username: String(secret.username ?? ""),
      password: textOf(secret.password),
    }),
    deliver: (target, login) =>
      written(wire, tabId, target, {
        type: PAGE_MESSAGES.fill,
        origin: target.origin,
        formId: login.formId,
        passwordKey: login.passwordKey,
        usernameKey: login.usernameKey,
        username: login.username,
        password: login.password,
      }),
  });
}

export async function fillCard(wire: FillWire, tabId: number, itemId: unknown, withCode: unknown): Promise<void> {
  if (!validItemId(itemId, wire.maxItemIdChars)) throw new Refusal("bad_item");
  if (typeof withCode !== "boolean") throw new Refusal("bad_message");
  const item = itemId;
  const withCvc = withCode;
  await fillTransaction(wire.ports, tabId, "reveal", {
    precheck: (page, target) => requireFormOfKind(page, target, ["card"], "not_card_form"),
    // A card is asked for in the app; the extension asks again while the owner has not answered.
    ask: (target) =>
      untilApproved(wire.ports, "reveal", tabId, target, () =>
        wire.call("profile_fill", { ...pageParams(target), kind: "card", item_id: item, cvc: withCvc }),
      ),
    check: () => {},
    plan: ({ before, after }, target, card) => {
      const selection: CardSelection = {
        id: item,
        holder: textOf(card.holder),
        number: textOf(card.number),
        expiryMonth: textOf(card.expiry_month),
        expiryYear: textOf(card.expiry_year),
        cvc: textOf(card.cvc),
        cvcSelected: withCvc,
      };
      const verdict = planOnPage(before, after, target, (input) => planCardFill(input, selection, wire.cardLabels));
      if (!verdict.ok) throw new Refusal(verdict.reason);
      return verdict.plan;
    },
    deliver: (target, plan) => deliverPlan(wire, tabId, target, plan),
  });
}

export async function fillAddress(wire: FillWire, tabId: number, itemId: unknown, addressId: unknown): Promise<void> {
  if (!validItemId(itemId, wire.maxItemIdChars)) throw new Refusal("bad_item");
  if (addressId !== undefined && addressId !== null && !validItemId(addressId, wire.maxItemIdChars)) {
    throw new Refusal("bad_item");
  }
  const item = itemId;
  const address = typeof addressId === "string" ? addressId : null;
  await fillTransaction(wire.ports, tabId, "reveal", {
    precheck: (page, target) => requireFormOfKind(page, target, ["address", "card"], "not_address_form"),
    ask: (target) => {
      const params: Record<string, unknown> = { ...pageParams(target), kind: "identity", item_id: item, cvc: false };
      if (address !== null) params.address = address;
      return untilApproved(wire.ports, "reveal", tabId, target, () => wire.call("profile_fill", params));
    },
    check: () => {},
    plan: ({ before, after }, target, who) => {
      const selection: AddressSelection = {
        id: address ?? item,
        values: {
          fullName: textOf(who.full_name),
          givenName: "",
          familyName: "",
          organization: "",
          line1: textOf(who.line1),
          line2: textOf(who.line2),
          city: textOf(who.city),
          region: textOf(who.region),
          postalCode: textOf(who.postal_code),
          country: textOf(who.country),
          email: textOf(who.email),
          phone: textOf(who.phone),
        },
      };
      const verdict = planOnPage(before, after, target, (input) => planAddressFill(input, selection, wire.addressLabels));
      if (!verdict.ok) throw new Refusal(verdict.reason);
      return verdict.plan;
    },
    deliver: (target, plan) => deliverPlan(wire, tabId, target, plan),
  });
}
