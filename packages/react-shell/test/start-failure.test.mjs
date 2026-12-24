import { test } from "node:test";
import assert from "node:assert/strict";
import { bootstrapWindows } from "../dist/react/bootstrap.js";

test("a start that fails says so in the window and throws the error on", async () => {
  const attributes = {};
  const root = { textContent: "", setAttribute: (name, value) => { attributes[name] = value; } };
  const error = new Error("platform did not load");
  const start = bootstrapWindows({
    view: null,
    root,
    failureMessage: "It could not start.",
    hub: { render: async () => { throw error; } },
  });
  await assert.rejects(start, (thrown) => thrown === error);
  assert.equal(root.textContent, "It could not start.");
  assert.deepEqual(attributes, { role: "alert" });
});
