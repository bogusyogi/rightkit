import assert from "node:assert/strict";
import { test } from "node:test";
import { releasePlatform } from "../src/state/platform.ts";

test("both spellings of the Mac give the release platform darwin", () => {
  const read = (value) => releasePlatform({ __RIGHTKIT_PLATFORM__: value });
  assert.equal(read("macos"), "darwin");
  assert.equal(read("darwin"), "darwin");
  assert.equal(read("windows"), "windows");
  for (const other of ["linux", "", 3, undefined]) assert.equal(read(other), null);
});
