#!/usr/bin/env node
// Diagnosis for a red shard job (ci.yml): Gate prints only the end of a step's log, and no Gate file holds a test
// program's exit code. Prints the failing lines of the gate's job logs, keeps those logs for upload, and runs up to
// three failed programs once more for their exit code and last lines. It never changes the job's result.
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
  }
  return found.filter(Boolean);
}

const again = [];
for (const dir of fs.existsSync(jobs) ? fs.readdirSync(jobs) : []) {
  for (const file of fs.readdirSync(path.join(jobs, dir)).filter((name) => name.endsWith(".log"))) {
    const full = path.join(jobs, dir, file);
    const lines = fs.readFileSync(full, "utf8").split(/\r?\n/);
    const bad = /-test-/.test(file) ? programs(lines).filter((p) => p.result !== "ok") : [];
    for (const p of bad.filter((p) => NO_RESULT_ON_PURPOSE.test(p.command))) console.log(`no result on purpose, not counted: ${p.command}`);
    const failed = bad.filter((p) => !NO_RESULT_ON_PURPOSE.test(p.command));
    const marked = lines.flatMap((line, n) => (MARKS.test(line) ? [n] : []));
    if (!marked.length && !failed.length) continue;
    fs.copyFileSync(full, path.join(out, `${dir}-${file}`));
    let shown = -1;
    for (const n of marked) {
      for (let i = Math.max(n, shown + 1); i <= Math.min(n + 12, lines.length - 1); i += 1) say(`${dir}/${file}:${i + 1}: ${lines[i]}`);
      shown = Math.max(shown, n + 12);
    }
    const crate = lines.map((line) => line.match(/^\$ cargo test -p (\S+)/)?.[1]).find(Boolean);
    for (const p of failed) again.push({ ...p, crate });
  }
}

for (const p of again.slice(0, 3)) {
  const exe = fs.existsSync(p.command) ? p.command : p.command.split(" ")[0];
  const cwd = p.crate && fs.existsSync(path.join("crates", p.crate)) ? path.join("crates", p.crate) : ".";
  console.log(`::group::run again (${p.result === "none" ? "it printed no test result" : "it failed"}): ${exe}`);
  const run = spawnSync(path.resolve(exe), [], { cwd, encoding: "utf8", timeout: 120_000, maxBuffer: 64 * 1024 * 1024 });
  const code = run.status === null ? `none (${run.signal ?? run.error?.code ?? "not started"})` : `${run.status} (0x${(run.status >>> 0).toString(16)})`;
  console.log(`exit code: ${code}`);
  console.log(`${run.stdout ?? ""}${run.stderr ?? ""}`.trimEnd().split(/\r?\n/).slice(-40).join("\n"));
  console.log("::endgroup::");
}
if (again.length > 3) console.log(`${again.length - 3} more failed program(s) not run again`);
