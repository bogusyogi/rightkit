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

test("clearStagedDir refuses a linked folder that leads outside the app and deletes nothing", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "clear-staged-link-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const appRoot = path.join(root, "app");
  const outside = path.join(root, "outside");
  fs.mkdirSync(path.join(outside, "runtime"), { recursive: true });
  fs.writeFileSync(path.join(outside, "runtime", "keep"), "x");
  fs.mkdirSync(appRoot);
  // A junction on Windows needs no symlink privilege; elsewhere the type is ignored.
  fs.symlinkSync(outside, path.join(appRoot, "linked"), "junction");

  assert.throws(() => clearStagedDir({ appRoot, dir: "linked/runtime", marker: "bin/m" }), /--dir/);
  assert.throws(() => clearStagedDir({ appRoot, dir: "res", marker: "linked/new/m" }), /--marker/);
  assert.equal(fs.readFileSync(path.join(outside, "runtime", "keep"), "utf8"), "x");
  assert.deepEqual(fs.readdirSync(outside), ["runtime"]);
});
