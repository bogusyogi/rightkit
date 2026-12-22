import assert from "node:assert/strict";
import test from "node:test";
import {
  type FieldDescriptor,
  addressRoleOf,
  autocompleteTokens,
  cardRoleOf,
  classifyForm,
  fillTargets,
  isFillTarget,
  mixedRoots,
} from "./forms.js";

const VIEWPORT = { width: 1280, height: 800 };

function field(over: Partial<FieldDescriptor> = {}): FieldDescriptor {
  return {
    key: "f1",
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

const USER = field({ key: "u", type: "text", autocomplete: "username", name: "user" });
const PASS = field({ key: "p", type: "password", autocomplete: "current-password", name: "pass" });

test("targets: hidden, disabled, invisible, zero-size, off-screen and non-finite fields are never fill targets", () => {
  assert.equal(isFillTarget(USER, VIEWPORT), true);
  assert.equal(isFillTarget(field({ type: "hidden" }), VIEWPORT), false);
  assert.equal(isFillTarget(field({ type: "HIDDEN" }), VIEWPORT), false);
  assert.equal(isFillTarget(field({ visible: false }), VIEWPORT), false);
  assert.equal(isFillTarget(field({ enabled: false }), VIEWPORT), false);
  assert.equal(isFillTarget(field({ box: { x: 0, y: 0, width: 0, height: 0 } }), VIEWPORT), false);
  assert.equal(isFillTarget(field({ box: { x: 100, y: 100, width: 7, height: 30 } }), VIEWPORT), false);
  assert.equal(isFillTarget(field({ box: { x: 5000, y: 100, width: 200, height: 30 } }), VIEWPORT), false);
  assert.equal(isFillTarget(field({ box: { x: -300, y: 100, width: 200, height: 30 } }), VIEWPORT), false);
  assert.equal(isFillTarget(field({ box: { x: 100, y: 100, width: Number.NaN, height: 30 } }), VIEWPORT), false);
  assert.equal(isFillTarget(field({ box: { x: Number.POSITIVE_INFINITY, y: 0, width: 30, height: 30 } }), VIEWPORT), false);
  assert.equal(isFillTarget(USER, { width: 0, height: 800 }), false);
});

test("targets: a field partly on screen is a target; the viewport edge is the limit", () => {
  assert.equal(isFillTarget(field({ box: { x: -150, y: 100, width: 200, height: 30 } }), VIEWPORT), true);
  assert.equal(isFillTarget(field({ box: { x: 1270, y: 100, width: 200, height: 30 } }), VIEWPORT), true);
  assert.equal(isFillTarget(field({ box: { x: 1280, y: 100, width: 200, height: 30 } }), VIEWPORT), false);
});

test("targets: fillTargets keeps only the usable fields, in order", () => {
  const list = [USER, field({ key: "x", type: "hidden" }), PASS, field({ key: "z", box: { x: 0, y: 0, width: 1, height: 1 } })];
  assert.deepEqual(
    fillTargets(list, VIEWPORT).map((f) => f.key),
    ["u", "p"],
  );
});

test("shadow: fields in an open shadow root are targets, but a form mixing shadow and light fields is flagged", () => {
  const shadow = field({ key: "s", inOpenShadowRoot: true });
  assert.equal(isFillTarget(shadow, VIEWPORT), true);
  assert.equal(mixedRoots([shadow, USER]), true);
  assert.equal(mixedRoots([shadow]), false);
  assert.equal(mixedRoots([USER, PASS]), false);
});

test("classify: username and password is sign-in; a lone username page is sign-in", () => {
  assert.equal(classifyForm([USER, PASS], VIEWPORT), "sign-in");
  assert.equal(classifyForm([USER], VIEWPORT), "sign-in");
  assert.equal(classifyForm([field({ key: "e", type: "email", name: "login_email" })], VIEWPORT), "sign-in");
});

test("classify: a new-password hint, or two unhinted passwords, is sign-up", () => {
  const newPass = field({ key: "n", type: "password", autocomplete: "new-password" });
  assert.equal(classifyForm([newPass], VIEWPORT), "sign-up");
  assert.equal(classifyForm([newPass, field({ key: "c", type: "password", autocomplete: "new-password" })], VIEWPORT), "sign-up");
  assert.equal(
    classifyForm([field({ key: "a", type: "password" }), field({ key: "b", type: "password" })], VIEWPORT),
    "sign-up",
  );
});

test("classify: current and new passwords, or old, new and confirm, is change-password", () => {
  const current = field({ key: "o", type: "password", autocomplete: "current-password" });
  const fresh = field({ key: "n", type: "password", autocomplete: "new-password" });
  assert.equal(classifyForm([current, fresh], VIEWPORT), "change-password");
  const named = [
    field({ key: "1", type: "password", name: "old_password" }),
    field({ key: "2", type: "password", name: "new_password" }),
    field({ key: "3", type: "password", name: "confirm_password" }),
  ];
  assert.equal(classifyForm(named, VIEWPORT), "change-password");
});

test("classify: a hidden or zero-size password is a trap and does not change the kind", () => {
  const trap = field({ key: "t", type: "password", box: { x: 0, y: 0, width: 0, height: 0 } });
  const hidden = field({ key: "h", type: "password", visible: false });
  assert.equal(classifyForm([USER, trap, hidden], VIEWPORT), "sign-in");
  assert.equal(classifyForm([USER, trap, hidden], VIEWPORT), classifyForm([USER], VIEWPORT));
});

test("classify: card and address fields are classified, and a password form is never a card form", () => {
  const number = field({ key: "cc", autocomplete: "cc-number" });
  const exp = field({ key: "exp", autocomplete: "cc-exp" });
  assert.equal(classifyForm([number, exp], VIEWPORT), "card");
  const street = field({ key: "st", autocomplete: "street-address" });
  assert.equal(classifyForm([street, field({ key: "pc", autocomplete: "postal-code" })], VIEWPORT), "address");
  assert.equal(classifyForm([number, PASS], VIEWPORT), "sign-in");
});

test("classify: plain text fields with no hints are none", () => {
  assert.equal(classifyForm([field({ key: "q", name: "search" })], VIEWPORT), "none");
  assert.equal(classifyForm([], VIEWPORT), "none");
});

test("card roles: autocomplete wins; name and id are read only for card patterns when there is no cc- token", () => {
  assert.equal(cardRoleOf(field({ autocomplete: "cc-number" })), "number");
  assert.equal(cardRoleOf(field({ autocomplete: "cc-csc" })), "cvc");
  assert.equal(cardRoleOf(field({ autocomplete: "cc-exp-month" })), "expiry-month");
  assert.equal(cardRoleOf(field({ autocomplete: "cc-exp-year" })), "expiry-year");
  assert.equal(cardRoleOf(field({ autocomplete: "cc-name" })), "holder");
  assert.equal(cardRoleOf(field({ autocomplete: "cc-given-name" })), null);
  assert.equal(cardRoleOf(field({ name: "cardnumber" })), "number");
  assert.equal(cardRoleOf(field({ id: "cvv" })), "cvc");
  assert.equal(cardRoleOf(field({ name: "exp_month" })), "expiry-month");
  assert.equal(cardRoleOf(field({ name: "expiry" })), "expiry");
  assert.equal(cardRoleOf(field({ name: "expires_in_days" })), null);
  assert.equal(cardRoleOf(field({ autocomplete: "bday", name: "cvv" })), "cvc");
});

test("address roles: only address tokens map; unrelated identity tokens map to nothing", () => {
  assert.equal(addressRoleOf(field({ autocomplete: "postal-code" })), "postalCode");
  assert.equal(addressRoleOf(field({ autocomplete: "address-level2" })), "city");
  assert.equal(addressRoleOf(field({ autocomplete: "country-name" })), "country");
  assert.equal(addressRoleOf(field({ autocomplete: "bday" })), null);
  assert.equal(addressRoleOf(field({ autocomplete: "honorific-prefix" })), null);
  assert.equal(addressRoleOf(field({ autocomplete: "username" })), null);
  assert.equal(addressRoleOf(field({ autocomplete: "cc-number" })), null);
  assert.equal(addressRoleOf(field({ name: "postal_code" })), null);
});

test("tokens: a prototype key is never read as a role, and an oversized attribute reads as no hints", () => {
  assert.equal(addressRoleOf(field({ autocomplete: "constructor" })), null);
  assert.equal(addressRoleOf(field({ autocomplete: "__proto__" })), null);
  assert.deepEqual(autocompleteTokens("  Street-Address   Shipping "), ["street-address", "shipping"]);
  assert.deepEqual(autocompleteTokens(`postal-code ${"x".repeat(600)}`), []);
});
