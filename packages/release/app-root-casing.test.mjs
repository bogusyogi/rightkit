// Windows accepts a directory in any casing; the app named to the rules is the one git committed (rk#2303).
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { guardCommand } from "./app-check.mjs";

test("a cwd whose casing differs from the git root names the committed app directory", { skip: process.platform !== "win32" && "win32 paths only" }, (t) => {
  const repo = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), "rk-casing-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const init = spawnSync("git", ["-C", repo, "init", "-q"], { encoding: "utf8", windowsHide: true });
  assert.equal(init.status, 0, init.stderr);
  const app = path.join(repo, "Apps", "Desktop");
  fs.mkdirSync(app, { recursive: true });
  fs.writeFileSync(path.join(app, "right-release.config.json"), "{}\n");
  let seen;
  const run = (options) => { seen = options; return { exitCode: 0, lines: [], errLines: [] }; };
  for (const cwd of [path.join(repo, "apps", "desktop"), path.join(repo.toUpperCase(), "APPS", "DESKTOP")]) {
    assert.equal(guardCommand({ args: ["package", "--platform", "win"], cwd, env: {}, run }), null);
    assert.deepEqual(seen.releaseApps, ["Apps/Desktop"], cwd);
  }
});
