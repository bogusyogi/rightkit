import assert from "node:assert/strict";
import test from "node:test";
import { type CardLabels, type CardSelection, planCardFill } from "./card.js";
import type { FillTarget } from "./frames.js";
import type { FieldDescriptor } from "./forms.js";
import { type FillInput, type FormBinding, bindingUnchanged } from "./plan.js";

const VIEWPORT = { width: 1280, height: 800 };
const ORIGIN = "https://shop.example.com";

const BINDING: FormBinding = {
  tabId: 4,
  frameId: 0,
  documentId: "DOC-CHECKOUT",
  origin: ORIGIN,
  formId: "checkout",
  formAction: null,
};

const LABELS: CardLabels = {
  holder: "Name on card",
  number: "Card number",
  expiry: "Expiry",
  "expiry-month": "Expiry month",
  "expiry-year": "Expiry year",
  cvc: "Security code",
};

const SELECTION: CardSelection = {
  id: "card-1",
  holder: "Ada Synthetic",
  number: "4242 4242 4242 4242",
  expiryMonth: "7",
  expiryYear: "31",
  cvc: "123",
  cvcSelected: false,
};

function field(over: Partial<FieldDescriptor> = {}): FieldDescriptor {
  return {
    key: "f",
    type: "text",
    autocomplete: "",
    name: "",
    id: "",
    visible: true,
    enabled: true,
    box: { x: 100, y: 100, width: 200, height: 30 },
    inOpenShadowRoot: false,
    ...over,
  };
}

function checkout(over: Partial<FieldDescriptor>[] = []): FieldDescriptor[] {
  const base = [
    field({ key: "holder", autocomplete: "cc-name" }),
    field({ key: "number", autocomplete: "cc-number" }),
    field({ key: "exp", autocomplete: "cc-exp" }),
    field({ key: "cvc", autocomplete: "cc-csc" }),
  ];
  return base.map((item, index) => ({ ...item, ...(over[index] ?? {}) }));
}

// The verified target the binding must match: the same tab, frame, document and origin as BINDING.
const TARGET: FillTarget = {
  tabId: 4,
  frameId: 0,
  documentId: "DOC-CHECKOUT",
  origin: ORIGIN,
  topOrigin: ORIGIN,
  topDocumentId: "DOC-CHECKOUT",
};

function input(fields: FieldDescriptor[], binding: Partial<FormBinding> = {}): FillInput {
  return { binding: { ...BINDING, ...binding }, target: TARGET, fields, viewport: VIEWPORT };
}

test("card: a binding that names another document, frame or tab than the verified target is refused", () => {
  const base = planCardFill(input(checkout()), SELECTION, LABELS);
  assert.equal(base.ok, true);
  assert.deepEqual(planCardFill(input(checkout(), { documentId: "DOC-OTHER" }), SELECTION, LABELS), {
    ok: false,
    reason: "binding_not_verified",
  });
  assert.deepEqual(planCardFill(input(checkout(), { frameId: 3 }), SELECTION, LABELS), {
    ok: false,
    reason: "binding_not_verified",
  });
  assert.deepEqual(planCardFill(input(checkout(), { tabId: 9 }), SELECTION, LABELS), {
    ok: false,
    reason: "binding_not_verified",
  });
});

test("card: a binding whose origin differs from the verified frame's origin is refused", () => {
  const otherOrigin = "https://other.example.com";
  const verdict = planCardFill(input(checkout(), { origin: otherOrigin }), SELECTION, LABELS);
  assert.deepEqual(verdict, { ok: false, reason: "binding_not_verified" });
});

test("card: the owner's selection fills the card fields, never the CVC unless the owner selected it", () => {
  const verdict = planCardFill(input(checkout()), SELECTION, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.deepEqual(
    verdict.plan.steps.map((s) => [s.fieldKey, s.role]),
    [
      ["holder", "holder"],
      ["number", "number"],
      ["exp", "expiry"],
    ],
  );
  assert.equal(verdict.plan.selectionId, "card-1");
  assert.equal(verdict.plan.binding.documentId, "DOC-CHECKOUT");
});

test("card: the CVC is written only when the owner selected it", () => {
  const verdict = planCardFill(input(checkout()), { ...SELECTION, cvcSelected: true }, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.ok(verdict.plan.steps.some((s) => s.fieldKey === "cvc" && s.role === "cvc"));
});

test("card: a malformed CVC is refused only when the owner selected the CVC", () => {
  assert.deepEqual(planCardFill(input(checkout()), { ...SELECTION, cvc: "x" }, LABELS).ok, true);
  const bad = planCardFill(input(checkout()), { ...SELECTION, cvc: "x", cvcSelected: true }, LABELS);
  assert.deepEqual(bad, { ok: false, reason: "bad_selection" });
});

test("card: the preview lists field and label, never a value", () => {
  const verdict = planCardFill(input(checkout()), { ...SELECTION, cvcSelected: true }, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.deepEqual(verdict.plan.preview, [
    { fieldKey: "holder", role: "holder", label: "Name on card" },
    { fieldKey: "number", role: "number", label: "Card number" },
    { fieldKey: "exp", role: "expiry", label: "Expiry" },
    { fieldKey: "cvc", role: "cvc", label: "Security code" },
  ]);
  const text = JSON.stringify(verdict.plan.preview);
  for (const secret of ["4242", "Ada Synthetic", "123", "07/31"]) assert.equal(text.includes(secret), false);
});

test("card: values are secrets that never print, serialize or stringify to their text", () => {
  const verdict = planCardFill(input(checkout()), SELECTION, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  const number = verdict.plan.steps.find((s) => s.role === "number");
  assert.ok(number);
  assert.equal(String(number.value), "[secret]");
  assert.equal(JSON.stringify(verdict.plan).includes("4242424242424242"), false);
  assert.equal(number.value.reveal(), "4242424242424242");
});

test("card: the expiry is written as MM/YY with a padded month", () => {
  const verdict = planCardFill(input(checkout()), { ...SELECTION, expiryMonth: "7" }, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.equal(verdict.plan.steps.find((s) => s.role === "expiry")?.value.reveal(), "07/31");
});

test("card: a four-digit year gives MM/YY in the combined expiry and keeps the year field as the owner gave it", () => {
  const verdict = planCardFill(input(checkout()), { ...SELECTION, expiryYear: "2031" }, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.equal(verdict.plan.steps.find((s) => s.role === "expiry")?.value.reveal(), "07/31");
});

test("card: a card that is not a card form is refused", () => {
  const login = [field({ key: "u", autocomplete: "username" }), field({ key: "p", type: "password", autocomplete: "current-password" })];
  assert.deepEqual(planCardFill(input(login), SELECTION, LABELS), { ok: false, reason: "not_card_form" });
});

test("card: a hidden, zero-size or off-screen card field is never written", () => {
  const trapped = [
    field({ key: "number", autocomplete: "cc-number", visible: false }),
    field({ key: "exp", autocomplete: "cc-exp", box: { x: 0, y: 0, width: 0, height: 0 } }),
  ];
  assert.deepEqual(planCardFill(input(trapped), SELECTION, LABELS), { ok: false, reason: "no_fields" });
  const mixed = [
    field({ key: "number", autocomplete: "cc-number" }),
    field({ key: "exp", autocomplete: "cc-exp", box: { x: 5000, y: 0, width: 200, height: 30 } }),
  ];
  const verdict = planCardFill(input(mixed), SELECTION, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.deepEqual(
    verdict.plan.steps.map((s) => s.fieldKey),
    ["number"],
  );
});

test("card: a submission target on another origin, or not https, is refused and no plan is made", () => {
  const cross = planCardFill(input(checkout(), { formAction: "https://pay.evil.test/submit" }), SELECTION, LABELS);
  assert.deepEqual(cross, { ok: false, reason: "submit_cross_origin" });
  const http = planCardFill(input(checkout(), { formAction: "http://shop.example.com/submit" }), SELECTION, LABELS);
  assert.deepEqual(http, { ok: false, reason: "submit_not_https" });
  const userinfo = planCardFill(input(checkout(), { formAction: "https://u:p@shop.example.com/" }), SELECTION, LABELS);
  assert.deepEqual(userinfo, { ok: false, reason: "submit_refused" });
});

test("card: a submission target on the same origin over https is accepted, and a plan never has a submit step", () => {
  const verdict = planCardFill(input(checkout(), { formAction: `${ORIGIN}/pay` }), SELECTION, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.equal(
    verdict.plan.steps.some((s) => s.role === "submit"),
    false,
  );
  assert.equal("submit" in verdict.plan, false);
});

test("card: a bad binding origin is refused", () => {
  assert.deepEqual(planCardFill(input(checkout(), { origin: `${ORIGIN}/` }), SELECTION, LABELS), {
    ok: false,
    reason: "bad_origin",
  });
  assert.deepEqual(planCardFill(input(checkout(), { origin: "http://shop.example.com" }), SELECTION, LABELS), {
    ok: false,
    reason: "bad_origin",
  });
});

test("card: a form that mixes shadow-root and light fields is refused", () => {
  const mixed = checkout([{}, { inOpenShadowRoot: true }]);
  assert.deepEqual(planCardFill(input(mixed), SELECTION, LABELS), { ok: false, reason: "mixed_roots" });
});

test("card: a malformed number, expiry or empty selection id is refused", () => {
  for (const bad of [
    { ...SELECTION, number: "4242" },
    { ...SELECTION, number: "4242424242424242x" },
    { ...SELECTION, expiryMonth: "13" },
    { ...SELECTION, expiryYear: "7" },
    { ...SELECTION, holder: "Ada\nSynthetic" },
    { ...SELECTION, id: "" },
  ]) {
    assert.deepEqual(planCardFill(input(checkout()), bad, LABELS), { ok: false, reason: "bad_selection" });
  }
});

test("card: the binding is compared member by member before use", () => {
  assert.equal(bindingUnchanged(BINDING, { ...BINDING }), true);
  assert.equal(bindingUnchanged(BINDING, { ...BINDING, documentId: "DOC-NEW" }), false);
  assert.equal(bindingUnchanged(BINDING, { ...BINDING, frameId: 3 }), false);
  assert.equal(bindingUnchanged(BINDING, { ...BINDING, formAction: `${ORIGIN}/pay` }), false);
  assert.equal(bindingUnchanged(BINDING, { ...BINDING, formId: "other" }), false);
});
