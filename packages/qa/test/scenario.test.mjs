import assert from "node:assert/strict";
import { test } from "node:test";
import { check, interpolate, Ui, UserActive } from "../scenario/index.mjs";

test("interpolate keeps the type of a whole variable and formats a partial one", () => {
  const vars = new Map([["reply", { count: 2, items: ["a", "b"] }]]);
  assert.equal(interpolate("${reply.count}", vars), 2);
  assert.equal(interpolate("has ${reply.items}", vars), 'has ["a","b"]');
  assert.throws(() => interpolate("${missing}", vars), /unknown variable/);
  assert.throws(() => interpolate("${reply.none}", vars), /variable path not found/);
  assert.throws(() => interpolate("${reply", vars), /unterminated/);
});

test("check refuses an expectation that checks nothing or uses an unknown rule", () => {
  assert.throws(() => check({ a: 1 }, { path: "a" }), /checks nothing/);
  assert.throws(() => check({ a: 1 }, { path: "a", like: 1 }), /unknown check like/);
  assert.throws(() => check({ a: 1 }, { path: "b", eq: 1 }), /not found/);
  assert.throws(() => check({ a: 1 }, { path: "a", exists: false }), /exists=true/);
  assert.throws(() => check({ a: 1 }, { path: "a", gte: 2 }), /expected gte/);
  check({ a: [{ n: 1 }, { n: 2 }] }, { path: "a[*].n", eq: [1, 2] });
  check({ box: [1, 1, 2, 2] }, { path: "box", box_inside: [0, 0, 10, 10] });
});

const node = { identifier: "save", role: "AXButton", name: "Save", frame: [0, 0, 10, 10], description: "checked=true" };
const session = (answers) => {
  const orders = [];
  return { orders, order: async (method, params) => (orders.push([method, params]), answers[method]) };
};

test("a native click targets the matched element and reports an active owner", async () => {
  const sent = session({ ax: { tree: node, visible: true }, native_input: { ok: true } });
  const reply = await new Ui(sent).ui_click({ target: "panel", selector: "save" });
  assert.equal(reply.element.state.checked, true);
  assert.deepEqual(sent.orders.at(-1), ["native_input", { label: "panel", action: "click", target: "save" }]);
  const busy = session({ ax: { tree: node, visible: true }, native_input: { code: "user_active", reason: "typing", idle_ms: 3 } });
  await assert.rejects(new Ui(busy).ui_click({ target: "panel", selector: "save" }), UserActive);
});
