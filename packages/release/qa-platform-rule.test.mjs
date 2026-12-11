// rightkit#2225 (orthic#36 proposal 109, O2): G13 accepts every platform rightkit-qa's util::platform() returns, linux included,
// and still refuses a spelling that never matches.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { runRules } from "./app-check.mjs";

const check = (requirement) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-qa-platform-rule-"));
  try {
    const file = "tests/qa/journey.rs";
    fs.mkdirSync(path.join(root, "tests", "qa"), { recursive: true });
    fs.writeFileSync(path.join(root, file), `const REQUIRES: &[&str] = &["${requirement}", "app:coderight"];\n`);
    return runRules({ root, files: [file], only: ["qa-platform"] }).failures;
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
};

test("G13 accepts darwin, windows and linux, the values rightkit-qa platform() returns", () => {
  for (const platform of ["darwin", "windows", "linux"]) assert.deepEqual(check(`platform:${platform}`), [], platform);
});

test("G13 still refuses a platform rightkit-qa never returns, and names the three it does", () => {
  for (const platform of ["macos", "win32", "Linux"]) {
    const failures = check(`platform:${platform}`);
    assert.equal(failures.length, 1, platform);
    assert.match(failures[0].problem, /never matches/);
    assert.match(failures[0].fix, /"platform:darwin", "platform:windows" or "platform:linux"/);
  }
});
