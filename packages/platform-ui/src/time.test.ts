import { test } from "node:test";
import assert from "node:assert/strict";
import { timecode } from "./time.js";

test("timecode reads m:ss below an hour and h:mm:ss from one hour up", () => {
  const cases: [number, string][] = [
    [0, "0:00"], [5, "0:05"], [59, "0:59"], [60, "1:00"], [605, "10:05"], [3599, "59:59"], [3600, "1:00:00"], [3725, "1:02:05"],
  ];
  for (const [seconds, text] of cases) assert.equal(timecode(seconds), text, String(seconds));
});

test("timecode reads a negative, NaN or infinite value as zero", () => {
  for (const seconds of [-5, -0.5, Number.NaN, Number.POSITIVE_INFINITY]) assert.equal(timecode(seconds), "0:00", String(seconds));
});
