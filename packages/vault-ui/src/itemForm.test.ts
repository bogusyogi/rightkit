import assert from "node:assert/strict";
import { test } from "node:test";
import { withTemplateRows } from "./itemForm.js";
import type { TemplateField } from "./templates.js";

const field = (name: string): TemplateField => ({ name, kind: "text", secret: false, required: false, generate: false }) as TemplateField;

test("a change of type leaves the empty boxes of the type before behind, and nothing that was typed", () => {
  const login = withTemplateRows([], [field("password_rules")]);
  assert.deepEqual(login.map((r) => r.name), ["password_rules"]);
  assert.deepEqual(withTemplateRows(login, []), []);

  const typed = [...login.map((r) => ({ ...r, value: "minlength: 12" })), { key: 7, name: "", value: "" }, { key: 8, name: "shelf", value: "2" }];
  assert.deepEqual(withTemplateRows(typed, []), typed);
});
