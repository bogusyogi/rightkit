// orthic#36 item 137: Swatinem/rust-cache never saves again on an exact key hit, so a partial target saved by a failed or
// stopped job is what every later run with that key restores. RightKit's own setup action must not save from one.
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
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

// Item 137 is closed for rk-setup only (the reviewer's condition on rightkit#2277, orthic#36 comment 7644662323). Two
// seeding steps still save a failed run's cache, by the seeding route's design; their owner decides that. This holds
// the list to those two, so a third step that can save from a failed job is seen when it is written.
test("item 137: the only rust-cache steps that can save a failed job's cache are the two seeding steps", () => {
  const github = fileURLToPath(new URL("../../.github/", import.meta.url));
  const files = readdirSync(github, { recursive: true }).map((f) => String(f).split("\\").join("/")).filter((f) => /\.ya?ml$/.test(f)).sort();
  const found = [];
  for (const file of files) {
    const lines = readFileSync(`${github}/${file}`, "utf8").split("\n");
    lines.forEach((line, at) => {
      if (!/^\s*-?\s*uses: Swatinem\/rust-cache@/.test(line)) return;
      const indent = line.search(/\S/);
      const step = [];
      for (let i = at + 1; i < lines.length && (lines[i].trim() === "" || lines[i].search(/\S/) > indent); i += 1) step.push(lines[i]);
      const setting = step.map((l) => /^\s*cache-on-failure:\s*(.+?)\s*$/.exec(l)?.[1]).filter(Boolean);
      found.push([file, setting.length === 1 ? setting[0] : `stated ${setting.length} times`]);
    });
  }
  assert.deepEqual(found, [
    ["actions/rk-setup/action.yml", "false"],
    ["workflows/publish.yml", "${{ inputs.seed_rust_cache }}"],
    ["workflows/qualify-direct.yml", "${{ inputs.seed_rust_cache }}"],
  ]);
});
