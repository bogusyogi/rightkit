import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const template = readFileSync(path.join(here, "templates", "nsis-app-hooks.nsh"), "utf8").replace(/\r\n/g, "\n");
const lines = template.split("\n");

test("P195: the installer template names one step deadline of 30 minutes", () => {
  assert.match(template, /^!define RK_STEP_TIMEOUT_MS 1800000$/m);
});

test("P195: a step that reaches its deadline aborts the install by name, in every macro that runs a child", () => {
  assert.match(template, /^!macro RK_ABORT_IF_TIMED_OUT WHAT$/m);
  assert.match(template, /\$0 S== "timeout"/);
  const checks = template.match(/!insertmacro RK_ABORT_IF_TIMED_OUT/g) ?? [];
  assert.ok(checks.length >= 3, `expected a check after each step, found ${checks.length}`);
});

test("P195: every nsExec::Exec in every installer template carries a /TIMEOUT", () => {
  const dir = path.join(here, "templates");
  const files = readdirSync(dir).filter((name) => name.endsWith(".nsh"));
  assert.ok(files.length >= 2, "the templates folder holds the installer templates");
  for (const name of files) {
    const text = readFileSync(path.join(dir, name), "utf8").replace(/\r\n/g, "\n");
    const unbounded = text.split("\n").flatMap((line, index) => /\bnsExec::Exec\b/.test(line) && !/\bnsExec::Exec\s+\/TIMEOUT=/.test(line) ? [`${index + 1}: ${line.trim().slice(0, 80)}`] : []);
    assert.deepEqual(unbounded, [], `${name}: these installer steps would wait without a deadline`);
  }
});
