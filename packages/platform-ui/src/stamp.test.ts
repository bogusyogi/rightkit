import { test } from "node:test";
import assert from "node:assert/strict";
import { formatUnixDate, formatUnixDateTime } from "./stamp.js";

test("Unix seconds become the locale's date and time text", () => {
  const unix = 1_800_000_000;
  assert.equal(formatUnixDateTime(unix), new Date(1_800_000_000_000).toLocaleString());
  assert.equal(formatUnixDate(unix), new Date(1_800_000_000_000).toLocaleDateString());
});
