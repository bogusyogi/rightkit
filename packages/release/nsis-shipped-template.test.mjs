import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { templateContractShape } from "./nsis-upgrade-template.mjs";

const template = readFileSync(new URL("./templates/nsis-in-place-upgrade.nsi", import.meta.url), "utf8");

test("the shipped NSIS template satisfies the in-place upgrade contract", () => {
  assert.equal(templateContractShape(template), "legacy-skip-page");
});

test("the shipped NSIS template and hooks name no app", () => {
  const hooks = readFileSync(new URL("./templates/nsis-preserve-documents.nsh", import.meta.url), "utf8");
  for (const name of ["rightpass", "heardright", "viewright", "coderight", "mailright"]) {
    assert.ok(!template.toLowerCase().includes(name), name);
    assert.ok(!hooks.toLowerCase().includes(name), name);
  }
});
