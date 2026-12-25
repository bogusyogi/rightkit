import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("./failed-test-logs.mjs", import.meta.url));

// The fake test programs are shell scripts, which Windows does not start by path.
test("a program that printed no result and passes again is not called failed", { skip: process.platform === "win32" }, () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "failed-logs-"));
  const program = (name, code) => {
    const file = path.join(home, name);
    fs.writeFileSync(file, `#!/bin/sh\nexit ${code}\n`, { mode: 0o755 });
    return file;
  };
  const passes = program("window_test-1", 0);
  const fails = program("capture_test-1", 101);
  const crashes = program("silent_crash-1", 139);
  fs.mkdirSync(path.join(home, "jobs", "a"), { recursive: true });
  fs.writeFileSync(path.join(home, "jobs", "a", "01-test-1.log"), [
    "$ cargo test -p rightkit-x", `$ ${passes}`, "test it_opens ... ok",
    `$ ${fails}`, "thread '<unnamed>' panicked at tests/capture.rs:1:1:", "test it_refuses ... FAILED",
    `$ ${crashes}`, "",
  ].join("\n"));
  const run = spawnSync(process.execPath, [SCRIPT, home, path.join(home, "out")], { encoding: "utf8" });
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stdout, /run again \(it failed\): .*capture_test-1/);
  assert.match(run.stdout, /run again \(it printed no test result\): .*silent_crash-1/);
  assert.doesNotMatch(run.stdout, /run again \([^)]*\): .*window_test-1/);
  assert.match(run.stdout, /1 program\(s\) printed no test result and passed when run again: not failures/);
  assert.doesNotMatch(run.stdout, /more failed program/);
  fs.rmSync(home, { recursive: true, force: true });
});
