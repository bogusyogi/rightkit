import assert from "node:assert/strict";
import test from "node:test";
import type { FillTarget } from "./frames.js";
import type { FieldDescriptor, Viewport } from "./forms.js";
import {
  type PageReport,
  FORMLESS_FORM_ID,
  bindingFor,
  chooseLogin,
  formOfKind,
  parsePageReport,
  planOnPage,
  userNameKeyOnPage,
  usernameKeyFor,
} from "./login.js";
import type { FillPlan, FillInput, PlanVerdict } from "./plan.js";

const VIEWPORT: Viewport = { width: 1280, height: 800 };
const ORIGIN = "https://app.example.com";

const TARGET: FillTarget = {
  tabId: 7,
  frameId: 0,
  documentId: "DOC-1",
  origin: ORIGIN,
  topOrigin: ORIGIN,
  topDocumentId: "DOC-1",
};

function field(key: string, over: Partial<FieldDescriptor> = {}): FieldDescriptor {
  return {
    key,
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

function page(forms: Array<{ formId: string; formAction?: string | null; fields: FieldDescriptor[] }>): PageReport {
  return {
    viewport: VIEWPORT,
    forms: forms.map((f) => ({ formId: f.formId, formAction: f.formAction ?? null, fields: f.fields })),
    documentOrder: forms.flatMap((f) => f.fields.map((field) => field.key)),
  };
}

const USER = field("k-user", { type: "text", autocomplete: "username", name: "user" });
const PASS = field("k-pass", { type: "password", autocomplete: "current-password", name: "pw" });

test("parsePageReport: a well formed report is read, and a shape that is not one is refused", () => {
  const good = {
    viewport: { width: 1280, height: 800 },
    forms: [{ formId: "form0", formAction: null, fields: [{ ...USER, box: USER.box }] }],
    documentOrder: ["k-user"],
  };
  const parsed = parsePageReport(good);
  assert.ok(parsed !== null);
  assert.equal(parsed.forms[0]?.fields[0]?.key, "k-user");
  assert.deepEqual(parsed.documentOrder, ["k-user"]);
  assert.equal(parsePageReport({ ...good, documentOrder: undefined }), null);
  assert.equal(parsePageReport({ ...good, documentOrder: [] }), null);
  assert.equal(parsePageReport({ ...good, documentOrder: ["k-user", "k-user"] }), null);
  assert.equal(parsePageReport({ ...good, documentOrder: ["k-other"] }), null);
  assert.equal(parsePageReport(null), null);
  assert.equal(parsePageReport({ viewport: { width: 1, height: 1 }, forms: "x" }), null);
  assert.equal(parsePageReport({ viewport: { width: Number.NaN, height: 1 }, forms: [] }), null);
  assert.equal(parsePageReport({ viewport: { width: 1, height: 1 }, forms: [{ formId: "", formAction: null, fields: [] }] }), null);
  assert.equal(
    parsePageReport({
      viewport: { width: 1, height: 1 },
      forms: [{ formId: "f", formAction: null, fields: [{ ...USER, key: "", box: USER.box }] }],
    }),
    null,
  );
  assert.equal(
    parsePageReport({
      viewport: { width: 1, height: 1 },
      forms: [{ formId: "f", formAction: null, fields: [{ ...USER, visible: "yes", box: USER.box }] }],
    }),
    null,
  );
});

test("parsePageReport: a field with a non-finite box is refused and too many forms are refused", () => {
  const badBox = { viewport: { width: 1, height: 1 }, forms: [{ formId: "f", formAction: null, fields: [{ ...USER, box: { x: 0, y: 0, width: Infinity, height: 1 } }] }] };
  assert.equal(parsePageReport(badBox), null);
  const many = Array.from({ length: 101 }, (_, n) => ({ formId: `f${n}`, formAction: null, fields: [] }));
  assert.equal(parsePageReport({ viewport: { width: 1, height: 1 }, forms: many }), null);
});

test("chooseLogin: a sign-in form gives its password key and the user name key before it", () => {
  const p = page([{ formId: "form0", fields: [USER, PASS] }]);
  const verdict = chooseLogin(p, TARGET);
  assert.deepEqual(verdict, { ok: true, formId: "form0", passwordKey: "k-pass", usernameKey: "k-user" });
});

test("chooseLogin: no user name field before the password gives a null user name key", () => {
  const p = page([{ formId: "form0", fields: [PASS] }]);
  assert.deepEqual(chooseLogin(p, TARGET), { ok: true, formId: "form0", passwordKey: "k-pass", usernameKey: null });
});

test("chooseLogin: a page with no login form is refused, and a card form is not a login", () => {
  const card = field("k-card", { autocomplete: "cc-number", name: "cardnumber" });
  assert.deepEqual(chooseLogin(page([{ formId: "form0", fields: [card] }]), TARGET), { ok: false, reason: "no_login_form" });
  assert.deepEqual(chooseLogin(page([]), TARGET), { ok: false, reason: "no_login_form" });
});

test("chooseLogin: a change-password form with three password fields is ambiguous and refused", () => {
  const three = [
    field("p1", { type: "password", autocomplete: "current-password" }),
    field("p2", { type: "password", autocomplete: "new-password" }),
    field("p3", { type: "password", autocomplete: "new-password" }),
  ];
  assert.deepEqual(chooseLogin(page([{ formId: "form0", fields: three }]), TARGET), { ok: false, reason: "ambiguous_fields" });
});

test("chooseLogin: a form that submits to another origin is refused with the guard's reason", () => {
  const p = page([{ formId: "form0", formAction: "https://evil.example.net/post", fields: [USER, PASS] }]);
  assert.deepEqual(chooseLogin(p, TARGET), { ok: false, reason: "submit_cross_origin" });
});

test("chooseLogin: a hidden password field is not a fill target, so the form has no password to fill", () => {
  const hidden = field("k-pass", { type: "password", visible: false });
  assert.deepEqual(chooseLogin(page([{ formId: "form0", fields: [USER, hidden] }]), TARGET), { ok: false, reason: "no_login_form" });
});

test("chooseLogin: a user name only form is passed over for the login form after it", () => {
  const newsletter = field("k-mail", { type: "email", autocomplete: "email" });
  const p = page([
    { formId: "form0", fields: [newsletter] },
    { formId: "form1", fields: [USER, PASS] },
  ]);
  assert.deepEqual(chooseLogin(p, TARGET), { ok: true, formId: "form1", passwordKey: "k-pass", usernameKey: "k-user" });
});

test("chooseLogin: a password in no form takes its user name from the page in document order", () => {
  const p: PageReport = {
    viewport: VIEWPORT,
    forms: [
      { formId: "form0", formAction: null, fields: [USER] },
      { formId: FORMLESS_FORM_ID, formAction: null, fields: [PASS] },
    ],
    documentOrder: ["k-user", "k-pass"],
  };
  assert.deepEqual(chooseLogin(p, TARGET), { ok: true, formId: FORMLESS_FORM_ID, passwordKey: "k-pass", usernameKey: "k-user" });
});

test("userNameKeyOnPage: a password in a form takes its user name from that form only", () => {
  const inForm = field("k-form", { type: "text", autocomplete: "username" });
  const inner = field("k-inner", { type: "password", autocomplete: "current-password" });
  const p: PageReport = {
    viewport: VIEWPORT,
    forms: [
      { formId: "form0", formAction: null, fields: [inForm] },
      { formId: "form1", formAction: null, fields: [inner] },
    ],
    documentOrder: ["k-form", "k-inner"],
  };
  assert.equal(userNameKeyOnPage(p, "form1", "k-inner"), null);
  assert.equal(userNameKeyOnPage(p, FORMLESS_FORM_ID, "k-inner"), "k-form");
});

test("usernameKeyFor: the last text-like target before the password, in document order", () => {
  const first = field("a", { type: "text" });
  const last = field("b", { type: "email" });
  const after = field("c", { type: "text" });
  assert.equal(usernameKeyFor([first, last, PASS, after], "k-pass", VIEWPORT), "b");
  assert.equal(usernameKeyFor([PASS, USER], "k-pass", VIEWPORT), null);
  const number = field("n", { type: "number" });
  assert.equal(usernameKeyFor([number, PASS], "k-pass", VIEWPORT), null);
});

test("formOfKind: a card form is found, and no card form gives the refusal the caller names", () => {
  const card = field("k-card", { autocomplete: "cc-number" });
  const withCard = page([{ formId: "form0", fields: [card] }]);
  assert.deepEqual(formOfKind(withCard, TARGET, ["card"], "not_card_form"), { ok: true, formId: "form0" });
  assert.deepEqual(formOfKind(page([{ formId: "form0", fields: [USER, PASS] }]), TARGET, ["card"], "not_card_form"), {
    ok: false,
    reason: "not_card_form",
  });
});

test("planOnPage: the first accepting form is planned when it is unchanged, and a changed form is refused", () => {
  const before = page([{ formId: "form0", fields: [USER, PASS] }]);
  const after = page([{ formId: "form0", fields: [USER, PASS] }]);
  const plan = (input: FillInput): PlanVerdict => {
    const fill: FillPlan = { binding: input.binding, selectionId: "x", steps: [], preview: [] };
    return { ok: true, plan: fill };
  };
  const verdict = planOnPage(before, after, TARGET, plan);
  assert.equal(verdict.ok, true);
  if (verdict.ok) assert.deepEqual(verdict.plan.binding, bindingFor({ formId: "form0", formAction: null, fields: [] }, TARGET));

  const moved = page([{ formId: "form0", formAction: "https://app.example.com/other", fields: [USER, PASS] }]);
  assert.deepEqual(planOnPage(moved, after, TARGET, plan), { ok: false, reason: "binding_changed" });
  assert.deepEqual(planOnPage(before, page([]), TARGET, plan), { ok: false, reason: "nothing_to_fill" });
});

test("planOnPage: when no form accepts, the first form's reason is the refusal", () => {
  const after = page([{ formId: "form0", fields: [USER, PASS] }]);
  const refuse = (): PlanVerdict => ({ ok: false, reason: "field_not_usable" });
  assert.deepEqual(planOnPage(after, after, TARGET, refuse), { ok: false, reason: "field_not_usable" });
});
