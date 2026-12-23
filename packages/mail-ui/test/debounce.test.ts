import { mock, test } from "node:test";
import assert from "node:assert/strict";
import { createTrailingDebounce } from "../src/lib/debounce";

test("a burst coalesces into one trailing call, a later call fires again, and cancel drops a pending one", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    let calls = 0;
    const debounced = createTrailingDebounce(() => void calls++, 400);
    debounced();
    mock.timers.tick(300);
    debounced();
    debounced();
    mock.timers.tick(399);
    assert.equal(calls, 0, "the delay counts from the last call");
    mock.timers.tick(1);
    assert.equal(calls, 1);
    debounced();
    mock.timers.tick(400);
    assert.equal(calls, 2);
    debounced();
    debounced.cancel();
    mock.timers.tick(1000);
    assert.equal(calls, 2);
  } finally {
    mock.timers.reset();
  }
});
