#!/usr/bin/env node
// Runs the rows of one crate on one system (linux-feature-rows.mjs), in order, the way the publish verify runs them: clippy,
// check, doc, test and serial rows, then consumer rows. A red row does not stop the others; every red one is listed at the end
// with its exit status. A row that gives no result (any status but 0 and 101, a full disk, a start failure) stops the run at once.
// A row over its limit is killed and named as timed out.
//   run-rows.mjs <crate> <linux|macos|windows>
//   env: ONLY (test names, a check only: each named test runs alone), RUNNER_TEMP (folder of the test output),
//        GITHUB_OUTPUT (gets reached=true when the rows ran to the end), GITHUB_STEP_SUMMARY
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { rowsFor } from "./linux-feature-rows.mjs";
import { ortRuntimeEnv } from "./provision-ort.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const WIN = process.platform === "win32";
const MINUTE = 60_000;
const DRAIN_MS = 5000;
const TEST_KINDS = new Set(["test", "serial"]);
const RED_STATUS = 101;
const NO_SPACE = /No space left on device|\(os error 28\)/;
const TOOL_ERROR = /^(?:error|ld:)/;
const RAN = /^running [1-9][0-9]* tests?$/m;

function killTree(child) {
  try {
    if (WIN) spawnSync("taskkill", ["/T", "/F", "/PID", String(child.pid)], { stdio: "ignore" });
    else process.kill(-child.pid, "SIGKILL");
  } catch { /* already gone */ }
}

/** Runs one row. Resolves { status, output, timedOut, error }; status is null when the row was killed or did not start. */
export function runRow(row, { cwd = ROOT, env = process.env, args = row.args, write = () => {} } = {}) {
  return new Promise((resolve) => {
    let output = "";
    let timedOut = false;
    let exited = null;
    let timer = null;
    // A promise settles once: a later finish (the close after the exit, or a drain timer) changes nothing.
    const finish = (status, error) => {
      clearTimeout(timer);
      resolve({ status, output, timedOut, error });
    };
    let child;
    try {
      child = spawn(row.command, args, { cwd, env: { ...env, ...row.env }, stdio: ["ignore", "pipe", "pipe"], detached: !WIN });
    } catch (error) {
      resolve({ status: null, output, timedOut, error: error.message });
      return;
    }
    timer = setTimeout(() => {
      timedOut = true;
      killTree(child);
      setTimeout(() => finish(null), DRAIN_MS).unref();
    }, row.limitMinutes * MINUTE);
    const onData = (chunk) => {
      const text = chunk.toString("utf8");
      output += text;
      write(text);
    };
    child.stdout.on("data", onData);
    child.stderr.on("data", onData);
    child.on("error", (error) => finish(null, error.message));
    // A test may leave a child process holding the pipes: the row ends when it exits, not when its pipes close.
    child.on("exit", (code) => {
      exited = code;
      setTimeout(() => finish(code), DRAIN_MS).unref();
    });
    child.on("close", (code) => finish(exited ?? code));
  });
}

/** A cargo, rustc or ld error line that reports a full disk, outside any test's captured output. */
export function diskFull(output) {
  let captured = false;
  for (const line of output.split("\n")) {
    if (/^---- .* stdout ----\r?$/.test(line)) captured = true;
    else if (/^(?:successes|failures):\r?$/.test(line)) captured = false;
    if (!captured && TOOL_ERROR.test(line) && NO_SPACE.test(line)) return true;
    if (!captured && /\(os error 28\)/.test(line)) return true;
  }
  return false;
}

/** The verdict of one run: { stop } when it gives no result, { red } when it is red, otherwise {} (passed). */
export function judge(row, result, only) {
  if (result.error) return { stop: `could not start: ${result.error}` };
  if (result.status !== 0 && diskFull(result.output)) return { stop: "the disk is full" };
  if (result.timedOut) return { red: `timed out after ${row.limitMinutes} minutes` };
  const ranNone = only && TEST_KINDS.has(row.kind) && !RAN.test(result.output);
  if (result.status === 0) return ranNone ? { red: "matched no test" } : {};
  if (result.status === RED_STATUS) return { red: ranNone ? `exit ${RED_STATUS}; matched no test` : `exit ${RED_STATUS}` };
  return { stop: `exit ${result.status}` };
}

/** A row run for one test name: the row's arguments up to the test separator, then the name. */
export function alone(args, name) {
  const at = args.indexOf("--");
  const base = at < 0 ? args : args.slice(0, at);
  // The harness flags behind the separator (--test-threads=1 of a serial row, --show-output) stay; the test name follows them.
  const flags = at < 0 ? [] : args.slice(at + 1).filter((arg) => arg.startsWith("--"));
  return [...base, "--", ...flags, name];
}

/**
 * Runs the rows in order. Returns { reds, reached }: reds lists every red row with its reason; reached is false when a row gave
 * no result and the run stopped there. `provide` (optional) gives the environment of the test rows, called once before the first.
 * `countTests(text)` (optional) returns the status of the test count of all test output; a status other than 0 is "no test ran".
 */
export async function runRows(rows, { only = "", cwd = ROOT, env = process.env, provide = null, countTests = null, write = (text) => process.stdout.write(text) } = {}) {
  const reds = [];
  const testOutput = [];
  const names = only.split(/\s+/).filter(Boolean);
  let provided = provide ? null : {};
  for (const row of rows) {
    if (names.length && !TEST_KINDS.has(row.kind)) continue;
    let extra = {};
    if (TEST_KINDS.has(row.kind)) {
      if (provided === null) {
        try {
          provided = await provide();
        } catch (error) {
          provided = {};
          reds.push(`ort-runtime: ${error.message}`);
          write(`::error::provision-ort: ${error.message}\n`);
        }
      }
      extra = provided;
    }
    const cases = names.length
      ? names.map((name) => ({ label: `${row.kind} ${row.args.join(" ")} ${name}`, args: alone(row.args, name) }))
      : [{ label: `${row.kind} ${row.args.join(" ")}`, args: row.args }];
    for (const { label, args } of cases) {
      write(`::group::${label}\n`);
      const result = await runRow(row, { cwd, env: { ...env, ...extra }, args, write });
      write("::endgroup::\n");
      const verdict = judge(row, result, names.length > 0);
      if (verdict.stop) {
        write(`::error::${label}: no result: ${verdict.stop}\n`);
        return { reds, reached: false };
      }
      if (verdict.red) {
        reds.push(`${label}: ${verdict.red}`);
        write(`FAIL ${label} (${verdict.red})\n`);
      } else {
        write(`PASS ${label}\n`);
      }
      if (TEST_KINDS.has(row.kind)) testOutput.push(result.output);
    }
  }
  if (countTests && !names.length) {
    const status = await countTests(testOutput.join("\n"));
    if (status !== 0) reds.push("no test ran");
  }
  return { reds, reached: true };
}

/** The line that says a crate runs without its assets on this machine (ci/asset-gated.json), or null when it runs strict. */
export function assetNote(plan) {
  if (plan.assets.requireAssets === "0") return `${plan.crate}: assets missing on this machine: ${plan.assets.reason}; tests that need them are skipped`;
  return null;
}

/** The file the test output of a run is kept in for the count. */
export function testOutputFile(env) {
  return path.join(env.RUNNER_TEMP ?? os.tmpdir(), "test-output");
}

/** The names of the tests to run alone (ONLY), or "" for a full run. */
export function onlyOf(env) {
  return env.ONLY ?? "";
}

/** GitHub's step output: reached=true when the rows ran to their end. */
export function recordReached(env, reached) {
  if (reached && env.GITHUB_OUTPUT) fs.appendFileSync(env.GITHUB_OUTPUT, "reached=true\n");
}

/** The exit status: 1 when a row gave no result or any row is red, 0 otherwise. */
export function exitCodeOf(reds, reached) {
  if (!reached) return 1;
  return reds.length ? 1 : 0;
}

/** The whole job for one crate: the asset line, the rows, the test count, the reds and the exit status. */
export async function main(argv, env, write) {
  const [crate, system = "linux"] = argv;
  if (!crate) throw new Error("usage: run-rows.mjs <crate> <linux|macos|windows>");
  const plan = rowsFor(crate, system);
  const note = assetNote(plan);
  if (note) {
    write(`::warning::${note}\n`);
    if (env.GITHUB_STEP_SUMMARY) fs.appendFileSync(env.GITHUB_STEP_SUMMARY, `- ${note}\n`);
  }
  const only = onlyOf(env);
  const countTests = only ? null : async (text) => {
    const file = testOutputFile(env);
    fs.writeFileSync(file, text);
    const counted = spawnSync(process.execPath, [path.join(ROOT, "scripts", "ci", "test-count.mjs"), "crate", crate, system, file], { cwd: ROOT, stdio: "inherit" });
    return counted.status;
  };
  const { reds, reached } = await runRows(plan.rows, {
    only,
    env,
    provide: plan.ortProvided ? () => ortRuntimeEnv() : null,
    countTests,
    write,
  });
  recordReached(env, reached);
  for (const red of reds) write(`red: ${red}\n`);
  return exitCodeOf(reds, reached);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2), process.env, (text) => process.stdout.write(text)).then(
    (code) => {
      process.exitCode = code;
    },
    (error) => {
      console.error(error.message);
      process.exitCode = 1;
    },
  );
}
