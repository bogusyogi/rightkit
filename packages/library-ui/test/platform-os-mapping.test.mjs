import { test } from "node:test";
import assert from "node:assert/strict";
import { osFromPlatform } from "../dist/queue/lib/platform.js";

test("RightKit platform names map onto the three UI OS families", () => {
  assert.equal(osFromPlatform("macos"), "macos");
  assert.equal(osFromPlatform("ios"), "macos");
  assert.equal(osFromPlatform("windows"), "windows");
  assert.equal(osFromPlatform("linux"), "linux");
  assert.equal(osFromPlatform("unknown"), "linux");
});
