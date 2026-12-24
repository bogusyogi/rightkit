import { test } from "node:test";
import assert from "node:assert/strict";
import { SIGN_IN_BROWSERS } from "../../src/queue/controllers/useJobSignIn.ts";

test("cookie-import browser ids are ones the shell accepts, the default first", () => {
  assert.deepEqual([...SIGN_IN_BROWSERS], ["edge", "chrome", "firefox", "brave"]);
});
