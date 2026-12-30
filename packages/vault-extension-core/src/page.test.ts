import assert from "node:assert/strict";
import test from "node:test";
import {
  type VisibilityFacts,
  capturedPassword,
  classifyHit,
  formUnchanged,
  originOf,
  placeRefusal,
  sameFacts,
  submitTargetOf,
  visibleToPerson,
} from "./pageJudge.js";

const SHOWN: VisibilityFacts = {
  inputType: "password",
  ariaHidden: false,
  display: "block",
  visibility: "visible",
  opacity: "1",
  hit: "self",
};

test("visible: a shown, opaque field that is topmost at its centre is visible", () => {
  assert.equal(visibleToPerson(SHOWN), true);
  assert.equal(visibleToPerson({ ...SHOWN, hit: "inside" }), true);
  assert.equal(visibleToPerson({ ...SHOWN, hit: "label" }), true);
});

test("visible: an overlay, a missing element at the centre, or any other element at the centre hides the field", () => {
  assert.equal(visibleToPerson({ ...SHOWN, hit: "other" }), false);
  assert.equal(visibleToPerson({ ...SHOWN, hit: "none" }), false);
});

test("visible: hidden type, aria-hidden, display none and visibility other than visible all hide the field", () => {
  assert.equal(visibleToPerson({ ...SHOWN, inputType: "hidden" }), false);
  assert.equal(visibleToPerson({ ...SHOWN, ariaHidden: true }), false);
  assert.equal(visibleToPerson({ ...SHOWN, display: "none" }), false);
  assert.equal(visibleToPerson({ ...SHOWN, visibility: "hidden" }), false);
  assert.equal(visibleToPerson({ ...SHOWN, visibility: "collapse" }), false);
});

test("visible: opacity below 0.1 hides the field, and 0.1 itself does not", () => {
  assert.equal(visibleToPerson({ ...SHOWN, opacity: "0.09" }), false);
  assert.equal(visibleToPerson({ ...SHOWN, opacity: "0" }), false);
  assert.equal(visibleToPerson({ ...SHOWN, opacity: "0.1" }), true);
  assert.equal(visibleToPerson({ ...SHOWN, opacity: "0.5" }), true);
});

test("visible: a transparent ancestor or an opacity() filter hides the field", () => {
  for (const opacity of ["1;0", "1;1;0.05", "1;0.3;0.3", "1;opacity(0)", "1;1;blur(2px) opacity(0.05)"]) {
    assert.equal(visibleToPerson({ ...SHOWN, opacity }), false, opacity);
  }
  for (const opacity of ["1;1;1", "1;0.5", "1;blur(2px)", "1;drop-shadow(rgb(0, 0, 0) 0px 0px 0px)", "1;opacity(0.8)"]) {
    assert.equal(visibleToPerson({ ...SHOWN, opacity }), true, opacity);
  }
});

test("visible: an opacity that does not parse is not below the cut-off, as before the move", () => {
  assert.equal(visibleToPerson({ ...SHOWN, opacity: "" }), true);
});

test("origin: the origin of a URL, or empty when it does not parse", () => {
  assert.equal(originOf("https://shop.example.com/pay?x=1"), "https://shop.example.com");
  assert.equal(originOf("not a url"), "");
});

test("submit target: the form's own action when no submit button names another origin", () => {
  const action = "https://shop.example.com/pay";
  assert.equal(submitTargetOf(action, []), action);
  assert.equal(
    submitTargetOf(action, [{ inForm: true, type: "submit", formAction: "https://shop.example.com/other" }]),
    action,
  );
});

test("submit target: a submit button of this form that names another origin is reported in place of the action", () => {
  const action = "https://shop.example.com/pay";
  const evil = "https://evil.example.net/steal";
  assert.equal(submitTargetOf(action, [{ inForm: true, type: "submit", formAction: evil }]), evil);
  assert.equal(submitTargetOf(action, [{ inForm: true, type: "image", formAction: evil }]), evil);
});

test("submit target: a button outside the form, or one that is not a submit, is ignored", () => {
  const action = "https://shop.example.com/pay";
  const evil = "https://evil.example.net/steal";
  assert.equal(submitTargetOf(action, [{ inForm: false, type: "submit", formAction: evil }]), action);
  assert.equal(submitTargetOf(action, [{ inForm: true, type: "button", formAction: evil }]), action);
  assert.equal(submitTargetOf(action, [{ inForm: true, type: "reset", formAction: evil }]), action);
});

test("submit target: a button with no target of its own never stands in for a foreign form action", () => {
  const action = "https://evil.example.net/steal";
  assert.equal(submitTargetOf(action, [{ inForm: true, type: "submit", formAction: null }]), action);
});

test("submit target: a button with no target of its own does not hide a later foreign one", () => {
  const action = "https://shop.example.com/pay";
  const evil = "https://evil.example.net/steal";
  assert.equal(
    submitTargetOf(action, [
      { inForm: true, type: "submit", formAction: null },
      { inForm: true, type: "submit", formAction: evil },
    ]),
    evil,
  );
});

test("submit target: the first foreign button decides", () => {
  const action = "https://shop.example.com/pay";
  const first = "https://evil.example.net/a";
  const second = "https://evil.example.net/b";
  assert.equal(
    submitTargetOf(action, [
      { inForm: true, type: "submit", formAction: "https://shop.example.com/ok" },
      { inForm: true, type: "submit", formAction: first },
      { inForm: true, type: "submit", formAction: second },
    ]),
    first,
  );
});

test("capture: one password, or two equal ones, is the captured password", () => {
  assert.equal(capturedPassword(["correct horse"]), "correct horse");
  assert.equal(capturedPassword(["same", "same"]), "same");
});

test("capture: an empty password is not a capture, alone or as a pair", () => {
  assert.equal(capturedPassword([""]), null);
  assert.equal(capturedPassword(["", ""]), null);
});

test("capture: none, two different, or three values are not a capture", () => {
  assert.equal(capturedPassword([]), null);
  assert.equal(capturedPassword(["one", "two"]), null);
  assert.equal(capturedPassword(["same", "same", "same"]), null);
  assert.equal(capturedPassword(["same", "same", "other"]), null);
});

test("page judge: hit classification, placement refusal, fact equality and form snapshots live in Rust", () => {
  assert.equal(classifyHit({ present: false, same: false, inside: false, label: false }), "none");
  assert.equal(classifyHit({ present: true, same: true, inside: true, label: false }), "self");
  assert.equal(classifyHit({ present: true, same: false, inside: true, label: false }), "inside");
  assert.equal(classifyHit({ present: true, same: false, inside: false, label: true }), "label");
  assert.equal(classifyHit({ present: true, same: false, inside: false, label: false }), "other");

  const okPlace = { locked: false, topFrame: true, origin: "https://site.example", visibility: "visible" };
  assert.equal(placeRefusal(okPlace, "https://site.example"), null);
  assert.equal(placeRefusal({ ...okPlace, locked: true }, "https://site.example"), "locked");
  assert.equal(placeRefusal({ ...okPlace, topFrame: false }, "https://site.example"), "not_top_frame");
  assert.equal(placeRefusal(okPlace, "https://other.example"), "navigated");
  assert.equal(placeRefusal({ ...okPlace, visibility: "hidden" }, "https://site.example"), "not_visible");

  const base = {
    type: "password", disabled: false, readOnly: false, ariaHidden: false,
    display: "block", visibility: "visible", opacity: "1",
    hit: { present: true, same: true, inside: false, label: false },
  };
  assert.equal(sameFacts(base, base), true);
  assert.equal(sameFacts({ ...base, readOnly: true }, base), false);

  assert.equal(formUnchanged(null, null, null, null), true);
  assert.equal(formUnchanged(true, "a", "a", "a"), true);
  assert.equal(formUnchanged(false, "a", "a", "a"), false);
  assert.equal(formUnchanged(true, "b", "a", "a"), false);
});
