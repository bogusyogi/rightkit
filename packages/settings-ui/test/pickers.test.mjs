import { test } from "node:test";
import assert from "node:assert/strict";
import { createPairValidator } from "../dist/pair-validator.js";
import { micPickerState, unavailableMicName } from "../dist/mic-device-select.js";
import { resolveMicSelection } from "../dist/mic-device-options.js";
import { PARAKEET_TDT_LANGUAGE_NAMES } from "../dist/languages.js";

test("pair validator checks the key before the value", () => {
  const validate = createPairValidator({
    keyRequired: "kr", valueRequired: "vr",
    keyLimit: { max: 2, message: "kl" }, valueLimit: { max: 3, message: "vl" },
  });
  assert.equal(validate("", ""), "kr");
  assert.equal(validate("abc", ""), "kl");
  assert.equal(validate("ab", ""), "vr");
  assert.equal(validate("ab", "abcd"), "vl");
  assert.equal(validate("ab", "abc"), null);
  assert.equal(createPairValidator({ keyRequired: "kr", valueRequired: "vr" })("a".repeat(999), "b"), null);
});

test("microphone picker states", () => {
  assert.equal(micPickerState(true, "x", 0), "loading");
  assert.equal(micPickerState(false, "x", 0), "error");
  assert.equal(micPickerState(false, "x", 1), "ready");
  assert.equal(micPickerState(false, "", 0), "empty");
});

test("a saved microphone that is gone is named", () => {
  const devices = [{ id: 1, name: "Built-in", default: true }];
  const gone = 'device:{"platform_id":"p","name":"USB"}';
  assert.equal(unavailableMicName(resolveMicSelection(devices, gone), gone, "Saved"), "USB");
  assert.equal(unavailableMicName(resolveMicSelection(devices, "id:bad"), "id:bad", "Saved"), "Saved");
  assert.equal(unavailableMicName(resolveMicSelection(devices, undefined), undefined, "Saved"), null);
});

test("Parakeet TDT language list", () => {
  assert.equal(PARAKEET_TDT_LANGUAGE_NAMES.length, 25);
  assert.equal(new Set(PARAKEET_TDT_LANGUAGE_NAMES).size, 25);
});
