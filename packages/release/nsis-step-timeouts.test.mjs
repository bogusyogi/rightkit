import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const template = readFileSync(path.join(here, "templates", "nsis-app-hooks.nsh"), "utf8").replace(/\r\n/g, "\n");
const lines = template.split("\n");

test("P195: the installer template names one step deadline", () => {
  assert.match(template, /^!define RK_STEP_TIMEOUT_MS \d+$/m);
});

test("P195: every nsExec::Exec in the installer template carries a /TIMEOUT", () => {
  const unbounded = lines.flatMap((line, index) => /\bnsExec::Exec\b/.test(line) && !/\bnsExec::Exec\s+\/TIMEOUT=/.test(line) ? [`${index + 1}: ${line.trim().slice(0, 80)}`] : []);
  assert.deepEqual(unbounded, [], "these installer steps would wait without a deadline");
});
