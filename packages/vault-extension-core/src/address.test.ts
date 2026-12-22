import assert from "node:assert/strict";
import test from "node:test";
import { type AddressLabels, type AddressSelection, planAddressFill } from "./address.js";
import type { AddressRole, FieldDescriptor } from "./forms.js";
import type { FillTarget } from "./frames.js";
import type { FillInput, FormBinding } from "./plan.js";

const VIEWPORT = { width: 1280, height: 800 };
const ORIGIN = "https://shop.example.com";

const BINDING: FormBinding = {
  tabId: 9,
  frameId: 0,
  documentId: "DOC-SHIP",
  origin: ORIGIN,
  formId: "shipping",
  formAction: null,
};

const LABELS: AddressLabels = {
  fullName: "Full name",
  givenName: "First name",
  familyName: "Last name",
  organization: "Company",
  line1: "Address line 1",
  line2: "Address line 2",
  city: "City",
  region: "State",
  postalCode: "Postal code",
  country: "Country",
  email: "Email",
  phone: "Phone",
};

const PROFILE: Record<AddressRole, string> = {
  fullName: "Ada Synthetic",
  givenName: "Ada",
  familyName: "Synthetic",
  organization: "",
  line1: "1 Example Road",
  line2: "",
  city: "Testville",
  region: "TS",
  postalCode: "00000",
  country: "GB",
  email: "ada@example.test",
  phone: "",
};

const SELECTION: AddressSelection = { id: "home", values: PROFILE };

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

// The verified target the binding must match: the same tab, frame, document and origin as BINDING.
const TARGET: FillTarget = {
  tabId: 9,
  frameId: 0,
  documentId: "DOC-SHIP",
  origin: ORIGIN,
  topOrigin: ORIGIN,
  topDocumentId: "DOC-SHIP",
};

function input(fields: FieldDescriptor[], binding: Partial<FormBinding> = {}): FillInput {
  return { binding: { ...BINDING, ...binding }, target: TARGET, fields, viewport: VIEWPORT };
}

test("address: a binding that names another document than the verified target is refused", () => {
  assert.equal(planAddressFill(input(SHIPPING), SELECTION, LABELS).ok, true);
  assert.deepEqual(planAddressFill(input(SHIPPING, { documentId: "DOC-OLD" }), SELECTION, LABELS), {
    ok: false,
    reason: "binding_not_verified",
  });
});

const SHIPPING = [
  field({ key: "name", autocomplete: "shipping name" }),
  field({ key: "line1", autocomplete: "shipping address-line1" }),
  field({ key: "city", autocomplete: "address-level2" }),
  field({ key: "postal", autocomplete: "postal-code" }),
  field({ key: "country", autocomplete: "country" }),
];

test("address: mapped fields are filled from the profile, empty profile values are skipped", () => {
  const verdict = planAddressFill(input(SHIPPING), SELECTION, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.deepEqual(
    verdict.plan.steps.map((s) => [s.fieldKey, s.role, s.value.reveal()]),
    [
      ["name", "fullName", "Ada Synthetic"],
      ["line1", "line1", "1 Example Road"],
      ["city", "city", "Testville"],
      ["postal", "postalCode", "00000"],
      ["country", "country", "GB"],
    ],
  );
});

test("address: unrelated identity attributes are never filled", () => {
  const extra = [
    field({ key: "bday", autocomplete: "bday" }),
    field({ key: "title", autocomplete: "honorific-prefix" }),
    field({ key: "user", autocomplete: "username" }),
    field({ key: "line1", autocomplete: "street-address" }),
  ];
  const verdict = planAddressFill(input(extra), SELECTION, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.deepEqual(
    verdict.plan.steps.map((s) => s.fieldKey),
    ["line1"],
  );
});

test("address: a checkout with card fields may take the address; a login form may not", () => {
  const checkout = [...SHIPPING, field({ key: "cc", autocomplete: "cc-number" })];
  assert.equal(planAddressFill(input(checkout), SELECTION, LABELS).ok, true);
  const login = [field({ key: "u", autocomplete: "username" }), field({ key: "p", type: "password", autocomplete: "current-password" })];
  assert.deepEqual(planAddressFill(input(login), SELECTION, LABELS), { ok: false, reason: "not_address_form" });
  const signup = [field({ key: "p", type: "password", autocomplete: "new-password" }), field({ key: "a", autocomplete: "postal-code" })];
  assert.deepEqual(planAddressFill(input(signup), SELECTION, LABELS), { ok: false, reason: "not_address_form" });
});

test("address: the preview names fields and labels, never values", () => {
  const verdict = planAddressFill(input(SHIPPING), SELECTION, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.deepEqual(verdict.plan.preview[0], { fieldKey: "name", role: "fullName", label: "Full name" });
  const text = JSON.stringify(verdict.plan.preview);
  for (const value of ["Ada", "Synthetic", "Example", "Testville", "00000", "GB"]) {
    assert.equal(text.includes(value), false, value);
  }
});

test("address: a submission target on another origin, or not https, is refused", () => {
  assert.deepEqual(planAddressFill(input(SHIPPING, { formAction: "https://collect.evil.test/" }), SELECTION, LABELS), {
    ok: false,
    reason: "submit_cross_origin",
  });
  assert.deepEqual(planAddressFill(input(SHIPPING, { formAction: "http://shop.example.com/" }), SELECTION, LABELS), {
    ok: false,
    reason: "submit_not_https",
  });
});

test("address: hidden, zero-size and off-screen fields are never written", () => {
  const trapped = [
    field({ key: "hidden", autocomplete: "postal-code", visible: false }),
    field({ key: "tiny", autocomplete: "address-level2", box: { x: 0, y: 0, width: 2, height: 2 } }),
    field({ key: "far", autocomplete: "country", box: { x: 0, y: 4000, width: 200, height: 30 } }),
    field({ key: "ok", autocomplete: "address-line1" }),
  ];
  const verdict = planAddressFill(input(trapped), SELECTION, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.deepEqual(
    verdict.plan.steps.map((s) => s.fieldKey),
    ["ok"],
  );
});

test("address: nothing to fill, a control character in the profile, and a bad selection are refused", () => {
  // line2 is empty in the profile: the field is an address field, but there is no value to write.
  const onlyEmpty = [field({ key: "line2", autocomplete: "address-line2" })];
  assert.deepEqual(planAddressFill(input(onlyEmpty), SELECTION, LABELS), { ok: false, reason: "nothing_to_fill" });
  assert.deepEqual(planAddressFill(input(SHIPPING), { id: "x", values: { ...PROFILE, city: "Test\u0007ville" } }, LABELS), {
    ok: false,
    reason: "bad_selection",
  });
  assert.deepEqual(planAddressFill(input(SHIPPING), { id: "", values: PROFILE }, LABELS), {
    ok: false,
    reason: "bad_selection",
  });
});

test("address: a constructor-style token is not a role and fills nothing", () => {
  const odd = [field({ key: "c", autocomplete: "postal-code constructor" })];
  const verdict = planAddressFill(input(odd), SELECTION, LABELS);
  assert.equal(verdict.ok, true);
  if (!verdict.ok) return;
  assert.deepEqual(
    verdict.plan.steps.map((s) => s.role),
    ["postalCode"],
  );
});
