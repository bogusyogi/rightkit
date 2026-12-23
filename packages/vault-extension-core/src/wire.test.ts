import assert from "node:assert/strict";
import test from "node:test";
import { Refusal } from "./refusal.js";
import { capturedUsername, captureParams, pageParams, profileChoicesOf, summariesOf, validItemId } from "./wire.js";

const TARGET = {
  tabId: 1,
  frameId: 0,
  documentId: "doc1",
  origin: "https://site.example",
  topOrigin: "https://site.example",
  topDocumentId: "doc1",
};

function field(key: string, type: string, autocomplete: string) {
  const box = { x: 10, y: 10, width: 100, height: 20 };
  return { key, type, autocomplete, name: key, id: key, visible: true, enabled: true, box, inOpenShadowRoot: false };
}

const CAPTURE = {
  passwordKey: "pass",
  viewport: { width: 800, height: 600 },
  fields: [field("user", "text", "username"), field("pass", "password", "current-password")],
  documentOrder: ["user", "pass"],
  values: { user: "sam", other: "dropped" },
};

function badMessage(error: unknown): boolean {
  return error instanceof Refusal && error.code === "bad_message";
}

test("wire: the request names the checked origin, top origin and frame", () => {
  assert.deepEqual(pageParams(TARGET), { origin: TARGET.origin, top_origin: TARGET.topOrigin, frame_id: 0 });
});

test("wire: an update id is sent only when it is a non-empty string", () => {
  const captured = { username: "sam", password: "synthetic-pass" };
  assert.equal(captureParams(TARGET, captured, "i1").item_id, "i1");
  for (const bad of ["", null, undefined, 4]) assert.equal("item_id" in captureParams(TARGET, captured, bad), false);
});

test("wire: an item id is a non-empty string within the limit", () => {
  assert.equal(validItemId("abc", 3), true);
  for (const bad of ["", "abcd", 3, null]) assert.equal(validItemId(bad, 3), false);
});

test("wire: host replies are cut to the limit and hold only the known fields", () => {
  const reply = { items: [{ id: 1, title: "One", password: "x" }, { id: "2" }, { id: "3" }] };
  assert.deepEqual(summariesOf(reply, 2), [
    { id: "1", title: "One", username: "" },
    { id: "2", title: "", username: "" },
  ]);
  assert.deepEqual(profileChoicesOf(reply, 1), [{ id: "1", title: "One", label: "", address: null }]);
  assert.deepEqual(summariesOf({ items: "no" }, 2), []);
});

test("wire: the captured user name is the one value the core names", () => {
  assert.equal(capturedUsername(CAPTURE), "sam");
});

test("wire: a malformed capture description or value list is refused", () => {
  assert.throws(() => capturedUsername({ ...CAPTURE, fields: "no" }), badMessage);
  assert.throws(() => capturedUsername({ ...CAPTURE, passwordKey: 1 }), badMessage);
  for (const values of [null, [], "sam"]) assert.throws(() => capturedUsername({ ...CAPTURE, values }), badMessage);
});
