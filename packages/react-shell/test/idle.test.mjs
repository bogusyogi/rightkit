import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { runWhenIdle } from "../dist/idle.js";

describe("runWhenIdle", () => {
  it("hands the task to requestIdleCallback with a timeout", () => {
    const seen = [];
    let ran = 0;
    runWhenIdle(
      () => {
        ran += 1;
      },
      {
        requestIdleCallback: (callback, options) => {
          seen.push(options);
          callback();
        },
      },
      500,
    );
    assert.deepEqual(seen, [{ timeout: 500 }]);
    assert.equal(ran, 1);
  });

  it("falls back to a timer when requestIdleCallback is missing", async () => {
    let ran = 0;
    runWhenIdle(() => {
      ran += 1;
    }, {});
    assert.equal(ran, 0, "task must not run synchronously");
    await new Promise((resolve) => setTimeout(resolve, 10));
    assert.equal(ran, 1);
  });
});
