#!/usr/bin/env node
// Diagnosis for a red shard job (ci.yml): Gate prints only the end of a step's log, and no Gate file holds a test
// program's exit code. Prints the failing lines of the gate's job logs, keeps those logs for upload, and runs up to
// three failed programs once more for their exit code and last lines. A program that printed no test result and no
// failure (a `harness = false` test prints none when it passes) is run again too, and named only if it then fails.
// It never changes the job's result.
//   node scripts/ci/failed-test-logs.mjs <gate home> <folder for the logs>
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const MARKS = /panicked at|\.\.\. FAILED|test result: FAILED|^error|gate: the program did not end/;
const NO_RESULT_ON_PURPOSE = /shell_engine_fixture/;
const [home, out] = process.argv.slice(2);
const jobs = path.join(home, "jobs");
fs.mkdirSync(out, { recursive: true });

let printed = 0;
const say = (line) => { if (printed < 400) console.log(line); printed += 1; };

/** The test programs of one log: each starts with "$ <path>"; cargo's own command line is not one. */
function programs(lines) {
  const found = [];
  for (const line of lines) {
    if (line.startsWith("$ ")) found.push(line.startsWith("$ cargo ") ? null : { command: line.slice(2).trim(), result: "none" });
    const last = found.at(-1);
    if (last && /^test result: /.test(line)) last.result = line.startsWith("test result: ok") ? "ok" : "failed";
    else if (last?.result === "none" && /panicked at|\.\.\. FAILED/.test(line)) last.result = "failed";
  }
  return found.filter(Boolean);
}

const again = [];
const quiet = [];
for (const dir of fs.existsSync(jobs) ? fs.readdirSync(jobs) : []) {
  for (const file of fs.readdirSync(path.join(jobs, dir)).filter((name) => name.endsWith(".log"))) {
    const full = path.join(jobs, dir, file);
    const lines = fs.readFileSync(full, "utf8").split(/\r?\n/);
    const bad = /-test-/.test(file) ? programs(lines).filter((p) => p.result !== "ok") : [];
    for (const p of bad.filter((p) => NO_RESULT_ON_PURPOSE.test(p.command))) console.log(`no result on purpose, not counted: ${p.command}`);
    const counted = bad.filter((p) => !NO_RESULT_ON_PURPOSE.test(p.command));
    const failed = counted.filter((p) => p.result === "failed");
    const silent = counted.filter((p) => p.result === "none");
    const marked = lines.flatMap((line, n) => (MARKS.test(line) ? [n] : []));
    if (!marked.length && !failed.length && !silent.length) continue;
    fs.copyFileSync(full, path.join(out, `${dir}-${file}`));
    let shown = -1;
    for (const n of marked) {
      for (let i = Math.max(n, shown + 1); i <= Math.min(n + 12, lines.length - 1); i += 1) say(`${dir}/${file}:${i + 1}: ${lines[i]}`);
      shown = Math.max(shown, n + 12);
    }
    const crate = lines.map((line) => line.match(/^\$ cargo test -p (\S+)/)?.[1]).find(Boolean);
    for (const p of failed) again.push({ ...p, crate });
    for (const p of silent) quiet.push({ ...p, crate });
  }
}

function rerun(p) {
  const exe = fs.existsSync(p.command) ? p.command : p.command.split(" ")[0];
  const cwd = p.crate && fs.existsSync(path.join("crates", p.crate)) ? path.join("crates", p.crate) : ".";
  const run = spawnSync(path.resolve(exe), [], { cwd, encoding: "utf8", timeout: 120_000, maxBuffer: 64 * 1024 * 1024 });
  const code = run.status === null ? `none (${run.signal ?? run.error?.code ?? "not started"})` : `${run.status} (0x${(run.status >>> 0).toString(16)})`;
  return { exe, passed: run.status === 0, code, tail: `${run.stdout ?? ""}${run.stderr ?? ""}`.trimEnd().split(/\r?\n/).slice(-40).join("\n") };
}

function show(why, result) {
  console.log(`::group::run again (${why}): ${result.exe}`);
  console.log(`exit code: ${result.code}`);
  console.log(result.tail);
  console.log("::endgroup::");
}

for (const p of again.slice(0, 3)) show("it failed", rerun(p));
if (again.length > 3) console.log(`${again.length - 3} more failed program(s) not run again`);

let passed = 0;
for (const p of quiet.slice(0, 8)) {
  const result = rerun(p);
  if (result.passed) passed += 1;
  else show("it printed no test result", result);
}
if (passed) console.log(`${passed} program(s) printed no test result and passed when run again: not failures`);
if (quiet.length > 8) console.log(`${quiet.length - 8} more program(s) without a test result not run again`);
