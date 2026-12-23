import { test } from "node:test";
import assert from "node:assert/strict";
import { isTopEscapeOwner, pushEscapeOwner } from "../dist/react/escape-stack.js";
import { isImplicitDuplicate } from "../dist/react/toast-dedupe.js";

test("Escape belongs to the latest owner, whichever order owners leave in", () => {
  const a = {};
  const b = {};
  const offA = pushEscapeOwner(a);
  const offB = pushEscapeOwner(b);
  assert.equal(isTopEscapeOwner(a), false);
  assert.equal(isTopEscapeOwner(b), true);
  offB();
  assert.equal(isTopEscapeOwner(a), true);
  const offB2 = pushEscapeOwner(b);
  offA();
  assert.equal(isTopEscapeOwner(b), true);
  offA();
  assert.equal(isTopEscapeOwner(b), true);
  offB2();
  assert.equal(isTopEscapeOwner(b), false);
});

test("a panel opened after a modal stays below it", () => {
  const modal = {};
  const panel = {};
  const offModal = pushEscapeOwner(modal, 1);
  const offPanel = pushEscapeOwner(panel);
  assert.equal(isTopEscapeOwner(modal), true);
  offModal();
  assert.equal(isTopEscapeOwner(panel), true);
  offPanel();
});

const toast = (over = {}) => ({ id: 1, kind: "info", message: "Deleted", ttl: 4000, ...over });

test("plain repeats merge; a toast with an action never does, so its callback stays with its item", () => {
  const action = { label: "Undo", run: () => undefined };
  assert.equal(isImplicitDuplicate(toast(), toast({ id: 2 })), true);
  assert.equal(isImplicitDuplicate(toast({ action }), toast({ id: 2, action })), false);
  assert.equal(isImplicitDuplicate(toast(), toast({ id: 2, action })), false);
  assert.equal(isImplicitDuplicate(toast({ action }), toast({ id: 2 })), false);
  assert.equal(isImplicitDuplicate(toast(), toast({ message: "Saved" })), false);
  assert.equal(isImplicitDuplicate(toast(), toast({ kind: "error" })), false);
});
