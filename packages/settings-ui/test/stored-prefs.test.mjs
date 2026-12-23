import { test } from "node:test";
import assert from "node:assert/strict";
import { createStoredPrefs } from "../dist/stored-prefs.js";

test("a saved preference reaches the subscribers until they leave, even when storage refuses it", () => {
  globalThis.localStorage = {
    getItem: () => null,
    setItem: () => {
      throw new Error("full");
    },
  };
  const prefs = createStoredPrefs({ key: "k", defaults: { output: "text" } });
  const heard = [];
  const leave = prefs.subscribe((next) => heard.push(next.output));
  prefs.save({ output: "audio" });
  leave();
  prefs.save({ output: "video" });
  assert.deepEqual(heard, ["audio"]);
  delete globalThis.localStorage;
});
