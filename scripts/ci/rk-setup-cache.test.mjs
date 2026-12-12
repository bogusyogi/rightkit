// orthic#36 item 137: Swatinem/rust-cache never saves again on an exact key hit, so a partial target saved by a failed or
// stopped job is what every later run with that key restores. RightKit's own setup action must not save from one.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";

const action = readFileSync(fileURLToPath(new URL("../../.github/actions/rk-setup/action.yml", import.meta.url)), "utf8");

test("rk-setup's rust-cache step saves nothing from a failed or stopped job", () => {
  const steps = action.split(/\n(?= {4}- )/).filter((step) => /uses: Swatinem\/rust-cache@/.test(step));
  assert.equal(steps.length, 1, "one rust-cache step");
  // Stated on the step, not left to the action's default: its post step runs on `success() || env.CACHE_ON_FAILURE == 'true'`.
  assert.match(steps[0], /\n {8}cache-on-failure: false\n/);
  assert.ok(!/cache-on-failure:\s*["']?true/.test(action));
});
