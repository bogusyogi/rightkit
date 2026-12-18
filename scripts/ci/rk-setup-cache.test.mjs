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

// A step that uses rust-cache, however it is written: quoted, in another letter case, or through an action whose name
// carries rust-cache (the reviewer's note, orthic#36 comment 7645144376). A local action that wraps it is a file under
// .github and is read like the rest. Each is given with what it says for cache-on-failure.
const USES_RUST_CACHE = /^\s*-?\s*uses:\s*["']?[^"'\s#]*rust-cache[^"'\s#]*/i;
function rustCacheSteps(files) {
  const found = [];
  for (const [file, text] of files) {
    const lines = text.split("\n");
    lines.forEach((line, at) => {
      if (!USES_RUST_CACHE.test(line)) return;
      // The step's keys all start where `uses` does. Its other keys may come before `uses` as well as after.
      const key = line.search(/uses:/i);
      const inStep = (l) => l.trim() === "" || l.search(/\S/) >= key;
      const step = [];
      for (let i = at + 1; i < lines.length && inStep(lines[i]); i += 1) step.push(lines[i]);
      if (!/^\s*-/.test(line)) {
        let i = at - 1;
        for (; i >= 0 && inStep(lines[i]); i -= 1) step.push(lines[i]);
        const opens = i >= 0 ? /^(\s*-\s+)\S/.exec(lines[i]) : null;
        if (opens) step.push(lines[i].slice(opens[1].length));
      }
      const setting = step.map((l) => /^\s*cache-on-failure:\s*(.+?)\s*$/.exec(l)?.[1]).filter(Boolean);
      found.push([file, setting.length === 1 ? setting[0] : `stated ${setting.length} times`]);
    });
  }
  return found;
}

// Item 137 is closed for rk-setup only (the reviewer's condition on rightkit#2277, orthic#36 comment 7644662323). Two
// seeding steps still save a failed run's cache, by the seeding route's design; their owner decides that. This holds
// the list to those two, so a third step that can save from a failed job is seen when it is written.
test("item 137: the only rust-cache steps that can save a failed job's cache are the two seeding steps", () => {
  const github = fileURLToPath(new URL("../../.github/", import.meta.url));
  const files = readdirSync(github, { recursive: true }).map((f) => String(f).split("\\").join("/")).filter((f) => /\.ya?ml$/.test(f)).sort();
  assert.deepEqual(rustCacheSteps(files.map((f) => [f, readFileSync(`${github}/${f}`, "utf8")])), [
    ["actions/rk-setup/action.yml", "false"],
    ["workflows/ffmpeg-windows.yml", "false"],
    ["workflows/publish.yml", "${{ inputs.seed_rust_cache }}"],
    ["workflows/qualify-direct.yml", "${{ inputs.seed_rust_cache }}"],
  ]);
});

test("item 137: a rust-cache step is found however it is written", () => {
  const workflow = (uses, ...rest) => ["jobs:", "  a:", "    steps:", "      - run: echo before", "        with:", "          cache-on-failure: not-the-step-before", `      ${uses}`, ...rest.map((l) => `        ${l}`), "      - run: echo after", "        with:", "          cache-on-failure: not-this-step", ""].join("\n");
  const one = (uses, ...rest) => rustCacheSteps([["w.yml", workflow(uses, ...rest)]]);
  assert.deepEqual(one("- uses: Swatinem/rust-cache@v2", "with:", "  cache-on-failure: true"), [["w.yml", "true"]]);
  assert.deepEqual(one('- uses: "Swatinem/rust-cache@v2"', "with:", "  cache-on-failure: true"), [["w.yml", "true"]], "quoted");
  assert.deepEqual(one("- uses: 'Swatinem/rust-cache@v2'", "with:", '  cache-on-failure: "true"'), [["w.yml", '"true"']], "quoted the other way");
  assert.deepEqual(one("- uses: swatinem/Rust-Cache@v2", "with:", "  cache-on-failure: true"), [["w.yml", "true"]], "another letter case");
  assert.deepEqual(one("- uses:   acme/our-rust-cache-wrapper@v1", "with:", "  cache-on-failure: true"), [["w.yml", "true"]], "an action that wraps it");
  assert.deepEqual(one("- name: Cache", "uses: Swatinem/rust-cache@v2", "with:", "  cache-on-failure: true"), [["w.yml", "true"]], "uses is not the step's first key");
  assert.deepEqual(one("- with:", "    cache-on-failure: true", "name: Cache", "uses: Swatinem/rust-cache@v2"), [["w.yml", "true"]], "uses is the step's last key");
  assert.deepEqual(one("- cache-on-failure: true", "uses: Swatinem/rust-cache@v2"), [["w.yml", "true"]], "the line that opens the step is the step's too");
  assert.deepEqual(one("- uses: Swatinem/rust-cache@v2"), [["w.yml", "stated 0 times"]], "left to the action's default");
  assert.deepEqual(one("- uses: Swatinem/rust-cache@v2", "with:", "  cache-on-failure: false", "  cache-on-failure: true"), [["w.yml", "stated 2 times"]]);
  assert.deepEqual(rustCacheSteps([["w.yml", workflow("- uses: Swatinem/rust-cache@v2", "with:", "  cache-on-failure: true").split("\n").join("\r\n")]]), [["w.yml", "true"]], "Windows line ends");
  assert.deepEqual(one("# - uses: Swatinem/rust-cache@v2"), [], "a comment is not a step");
  assert.deepEqual(one("- uses: actions/cache@v4", "with:", "  path: target # not rust-cache"), [], "another action");
  assert.deepEqual(rustCacheSteps([["a.yml", workflow("- uses: Swatinem/rust-cache@v2")], ["b.yml", workflow("- uses: actions/checkout@v4")], ["c.yml", workflow("- uses: swatinem/rust-cache@v2", "with:", "  cache-on-failure: false")]]), [["a.yml", "stated 0 times"], ["c.yml", "false"]]);
});
