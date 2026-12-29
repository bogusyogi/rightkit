import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { CEILINGS, crateSizeProblems, MAX_LINES, SLACK } from "./crate-size.mjs";

function problems(t, count, ceiling) {
  const root = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "rk-crate-size-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const tree = { "scripts/preflight.mjs": "", "crates/a/src/lib.rs": "//\n".repeat(count), [CEILINGS]: JSON.stringify(ceiling === undefined ? {} : { a: ceiling }) };
  for (const [file, text] of Object.entries(tree)) {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), text);
  }
  return crateSizeProblems({ root, files: Object.keys(tree) }).map((found) => found.problem);
}

test("a crate at the limit passes and one line more fails", (t) => {
  assert.deepEqual(problems(t, MAX_LINES), []);
  assert.match(problems(t, MAX_LINES + 1)[0], /over 20000$/);
});

test("a listed crate may not grow by one line, and its ceiling follows it down", (t) => {
  const ceiling = MAX_LINES + 5_000;
  assert.deepEqual(problems(t, ceiling, ceiling), []);
  assert.deepEqual(problems(t, ceiling - SLACK, ceiling), []);
  assert.match(problems(t, ceiling + 1, ceiling)[0], /grew to 25001/);
  assert.match(problems(t, ceiling - SLACK - 1, ceiling)[0], /its ceiling is still 25000/);
  assert.match(problems(t, MAX_LINES, ceiling)[0], /needs no ceiling/);
});
