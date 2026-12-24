import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { clearStagedDir } from "./clear-staged-dir.mjs";

test("clearStagedDir empties the folder, writes the marker and refuses a path outside the app", (t) => {
  const appRoot = fs.mkdtempSync(path.join(os.tmpdir(), "clear-staged-"));
  t.after(() => fs.rmSync(appRoot, { recursive: true, force: true }));
  fs.mkdirSync(path.join(appRoot, "res", "runtime", "old"), { recursive: true });
  fs.writeFileSync(path.join(appRoot, "res", "runtime", "old", "stale"), "x");

  clearStagedDir({ appRoot, dir: "res/runtime", marker: "bin/runtime-cleared.txt" });

  assert.deepEqual(fs.readdirSync(path.join(appRoot, "res", "runtime")), []);
  assert.equal(fs.readFileSync(path.join(appRoot, "bin", "runtime-cleared.txt"), "utf8"), "runtime cleared\n");
  for (const dir of ["..", "../other", ".", undefined]) {
    assert.throws(() => clearStagedDir({ appRoot, dir, marker: "bin/m" }), /--dir/);
  }
});
