import { test } from "node:test";
import assert from "node:assert/strict";
import { sessionIdFromDeeplink } from "../dist/lib/sessionLinks.js";

test("a session link names its session, decoded and untrimmed", () => {
  assert.equal(sessionIdFromDeeplink("app://session/review%20child%2F1", "app:"), "review child/1");
  assert.equal(sessionIdFromDeeplink("app://session/%20edge%20", "app:"), " edge ");
});

test("another route is not a session link", () => {
  assert.equal(sessionIdFromDeeplink("app://recipes/demo", "app:"), null);
  assert.equal(sessionIdFromDeeplink("app://sessions/old-form", "app:"), null);
});
