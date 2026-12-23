import { test } from "node:test";
import assert from "node:assert/strict";
import { readKept, writeKept } from "../dist/kept.js";

test("keeps the text as written under its key and removes an empty one", () => {
  const stored = new Map();
  globalThis.localStorage = {
    getItem: (key) => stored.get(key) ?? null,
    setItem: (key, value) => stored.set(key, value),
    removeItem: (key) => stored.delete(key),
  };
  try {
    writeKept("app.draft", " two words ");
    assert.equal(stored.get("app.draft"), " two words ");
    assert.equal(readKept("app.draft"), " two words ");
    writeKept("app.draft", "");
    assert.equal(stored.has("app.draft"), false);
    assert.equal(readKept("app.draft"), null);
  } finally {
    delete globalThis.localStorage;
  }
});
