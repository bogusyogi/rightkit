import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { alone, assetNote, exitCodeOf, judge, main, onlyOf, recordReached, runRows, testOutputFile } from "./run-rows.mjs";

const script = fileURLToPath(new URL("./run-rows.mjs", import.meta.url));

// Stand-in rows: each is a real node process with a script of its own, so the run's exit codes and output are real.
const PASS = 'console.log("running 1 test\\ntest result: ok. 1 passed; 0 failed; 0 ignored")';
const RED = "process.exit(101)";
const NO_RESULT = "process.exit(3)";
const HANG = "setInterval(() => {}, 1000)";
const NONE = 'console.log("running 0 tests")';
const row = (script, { kind = "test", limitMinutes = 1, env = {}, command = process.execPath } = {}) => ({
  kind,
  command,
  args: command === process.execPath ? ["-e", script] : [],
  env,
  limitMinutes,
});
const collect = () => {
  const chunks = [];
  return { chunks, write: (text) => chunks.push(text), text: () => chunks.join("") };
};

test("a red row does not stop the others, and the red is listed with its exit status", async () => {
  const out = collect();
  const result = await runRows([row(RED), row(PASS)], { write: out.write });
  assert.equal(result.reached, true, "the run reached its end");
  assert.equal(result.reds.length, 1);
  assert.match(result.reds[0], /exit 101$/, "the red names its exit status");
  assert.match(out.text(), /PASS /, "the row after the red one still ran and passed");
});

test("a row over its limit is ended and named as timed out, and the next row still runs", async () => {
  const out = collect();
  const result = await runRows([row(HANG, { limitMinutes: 0.02 }), row(PASS)], { write: out.write });
  assert.equal(result.reached, true);
  assert.equal(result.reds.length, 1);
  assert.match(result.reds[0], /timed out after 0\.02 minutes$/, "the hanging row names itself");
  assert.match(out.text(), /PASS /, "the row after it ran");
});

test("a status other than 0 and 101 is no result: the run stops there and the later rows do not run", async () => {
  const out = collect();
  const result = await runRows([row(NO_RESULT), row(PASS)], { write: out.write });
  assert.equal(result.reached, false, "no result does not reach the end");
  assert.deepEqual(result.reds, [], "no result is not a red row");
  assert.match(out.text(), /no result: exit 3/);
  assert.doesNotMatch(out.text(), /PASS /, "the row after it did not run");
});

test("a row that cannot start is no result", async () => {
  const out = collect();
  const result = await runRows([row("", { command: "/nonexistent/rightkit-row-stand-in" }), row(PASS)], { write: out.write });
  assert.equal(result.reached, false);
  assert.match(out.text(), /no result: could not start/);
});

test("the count reads the output of every test row, and a count that is red makes the run red", async () => {
  const out = collect();
  let counted = null;
  const result = await runRows([row(PASS), row(PASS, { kind: "serial" }), row(PASS, { kind: "clippy" })], {
    write: out.write,
    countTests: async (text) => {
      counted = text;
      return 1;
    },
  });
  assert.equal(result.reached, true);
  assert.deepEqual(result.reds, ["no test ran"]);
  assert.equal(counted.match(/test result: ok/g).length, 2, "the two test rows are counted, not the clippy row");
});

test("only: each named test runs alone, the clippy row is left out, and the count is not run", async () => {
  const out = collect();
  let counted = false;
  const result = await runRows([row(RED, { kind: "clippy" }), row(PASS)], {
    only: "alpha",
    write: out.write,
    countTests: async () => {
      counted = true;
      return 0;
    },
  });
  assert.deepEqual(result.reds, [], "the clippy row, which is red, did not run");
  assert.equal(counted, false, "the count is for a full run");
  assert.doesNotMatch(out.text(), /clippy/);
  assert.match(out.text(), /PASS test/, "the named test ran");
});

test("only: a name that runs no test is red", async () => {
  const out = collect();
  const result = await runRows([row(NONE)], { only: "gamma", write: out.write });
  assert.equal(result.reds.length, 1);
  assert.match(result.reds[0], /matched no test$/);
});

test("the rows get the provided environment, and a failed provision is red while the tests still run", async () => {
  const out = collect();
  let calls = 0;
  const env = { RK_STAND_IN: "1" };
  const check = 'if (process.env.RK_STAND_IN !== "1") process.exit(7); console.log("running 1 test")';
  const ok = await runRows([row(check), row(check)], {
    write: out.write,
    provide: async () => {
      calls += 1;
      return env;
    },
  });
  assert.equal(calls, 1, "provided once, before the first test row");
  assert.deepEqual(ok.reds, [], "both rows saw the environment");
  const failed = collect();
  const red = await runRows([row(PASS)], {
    write: failed.write,
    provide: async () => {
      throw new Error("no catalog");
    },
  });
  assert.deepEqual(red.reds, ["ort-runtime: no catalog"]);
  assert.match(failed.text(), /PASS /, "the test still ran");
});

test("judge: passed, red, timed out and no result are told apart", () => {
  const test1 = { kind: "test", limitMinutes: 1 };
  assert.deepEqual(judge(test1, { status: 0, output: "running 1 test", timedOut: false }, false), {});
  assert.deepEqual(judge(test1, { status: 101, output: "", timedOut: false }, false), { red: "exit 101" });
  assert.deepEqual(judge(test1, { status: null, output: "", timedOut: true }, false), { red: "timed out after 1 minutes" });
  assert.deepEqual(judge(test1, { status: 3, output: "", timedOut: false }, false), { stop: "exit 3" });
  assert.deepEqual(judge(test1, { status: 0, output: "", timedOut: false, error: "x" }, false), { stop: "could not start: x" });
  assert.deepEqual(judge(test1, { status: 101, output: "error: No space left on device (os error 28)", timedOut: false }, false), { stop: "the disk is full" });
});

test("judge: a full disk stops only a red row whose cargo, rustc or ld says so; a green row or a test's own output does not", () => {
  const test1 = { kind: "test", limitMinutes: 1 };
  const green = { status: 0, output: "error: No space left on device (os error 28)", timedOut: false };
  assert.deepEqual(judge(test1, green, false), {}, "a green row that prints it stays green");
  const captured = "running 1 test\n---- t stdout ----\nerror: No space left on device\n\nfailures:\n    t\n";
  assert.deepEqual(judge(test1, { status: 101, output: captured, timedOut: false }, false), { red: "exit 101" }, "a failed test's captured output is not the disk");
  assert.deepEqual(judge({ kind: "clippy", limitMinutes: 1 }, { status: 101, output: "ld: write() failed, No space left on device", timedOut: false }, false), { stop: "the disk is full" }, "an ld line stops the run");
  assert.deepEqual(judge(test1, { status: 101, output: "No space left on device", timedOut: false }, false), { red: "exit 101" }, "a bare line without cargo, rustc or ld does not stop");
});

test("alone keeps the row's flags behind the separator, then the test name", () => {
  assert.deepEqual(alone(["test", "--locked", "--", "--test-threads=1", "--show-output"], "alpha"), ["test", "--locked", "--", "--test-threads=1", "--show-output", "alpha"], "a serial row keeps --test-threads=1");
  assert.deepEqual(alone(["test", "--locked", "--", "--show-output"], "alpha"), ["test", "--locked", "--", "--show-output", "alpha"], "a test row keeps --show-output");
  assert.deepEqual(alone(["test", "--locked"], "alpha"), ["test", "--locked", "--", "alpha"]);
});

test("the asset line names a crate that runs without its assets, with the file's reason; a strict crate has no line", () => {
  assert.equal(assetNote({ crate: "rightkit-ocr", assets: { requireAssets: "1" } }), null);
  assert.equal(assetNote({ crate: "rightkit-ocr", assets: { requireAssets: "0", reason: "the OS recognizer" } }), "rightkit-ocr: assets missing on this machine: the OS recognizer; tests that need them are skipped");
});

test("the test output is kept in RUNNER_TEMP, and in the system temp folder when RUNNER_TEMP is not set", () => {
  assert.equal(testOutputFile({ RUNNER_TEMP: "/runner/temp" }), path.join("/runner/temp", "test-output"));
  assert.equal(testOutputFile({}), path.join(os.tmpdir(), "test-output"));
});

test("ONLY names the tests to run alone; without it the run is a full run", () => {
  assert.equal(onlyOf({ ONLY: "alpha beta" }), "alpha beta");
  assert.equal(onlyOf({}), "");
});

test("the reached output is written only when the rows reached their end", () => {
  const file = path.join(os.tmpdir(), `run-rows-reached-${process.pid}.txt`);
  const absent = path.join(os.tmpdir(), `run-rows-absent-${process.pid}.txt`);
  try {
    recordReached({ GITHUB_OUTPUT: file }, true);
    assert.equal(fs.readFileSync(file, "utf8"), "reached=true\n");
    recordReached({ GITHUB_OUTPUT: absent }, false);
    assert.equal(fs.existsSync(absent), false, "a run that gave no result writes no reached");
  } finally {
    fs.rmSync(file, { force: true });
    fs.rmSync(absent, { force: true });
  }
});

test("the exit status is 1 when a row gave no result or any row is red, and 0 for a clean run", () => {
  assert.equal(exitCodeOf([], false), 1);
  assert.equal(exitCodeOf(["clippy: exit 101"], true), 1);
  assert.equal(exitCodeOf([], true), 0);
});

test("a run with no crate is refused with the usage before any row is planned", async () => {
  await assert.rejects(main([], {}, () => {}), /usage: run-rows\.mjs <crate>/);
});

test("the command exits 1 with the usage on stderr when no crate is given", () => {
  const run = spawnSync(process.execPath, [script], { encoding: "utf8" });
  assert.equal(run.status, 1);
  assert.match(run.stderr, /usage: run-rows\.mjs <crate>/);
});
