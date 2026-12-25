import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { templateContractShape } from "./nsis-upgrade-template.mjs";

const template = readFileSync(new URL("./templates/nsis-in-place-upgrade.nsi", import.meta.url), "utf8");

test("the shipped NSIS template satisfies the in-place upgrade contract", () => {
  assert.equal(templateContractShape(template), "legacy-skip-page");
});

test("the shipped NSIS template and hooks name no app", () => {
  const hooks = ["nsis-preserve-documents.nsh", "nsis-app-hooks.nsh"]
    .map((file) => readFileSync(new URL(`./templates/${file}`, import.meta.url), "utf8"));
  for (const name of ["rightpass", "heardright", "viewright", "coderight", "mailright"]) {
    for (const source of [template, ...hooks]) assert.ok(!source.toLowerCase().includes(name), name);
  }
});

test("the shipped NSIS template carries no dead upstream install or uninstall sections", () => {
  assert.ok(!template.includes("inert source compatibility"));
});
