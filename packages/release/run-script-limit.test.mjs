import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { RUN_SCRIPT_LIMIT_BYTES, runScans } from "./deterministic-scans.mjs";

// orthic#36 proposal 75: the run-script size is read from the committed workflow, so a host where actionlint
// cannot be found still names the oversized step instead of reporting only the missing tool.
function workflow(bytes) {
  const line = "          echo padding-padding-padding-padding-padding-padding-padding-padding\n";
  const body = line.repeat(Math.ceil(bytes / (line.length - 10)));
  return `name: t\non: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: |\n${body}`;
}

function fixture(t, bytes) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-run-script-limit-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.mkdirSync(path.join(dir, ".github/workflows"), { recursive: true });
  const file = ".github/workflows/big.yml";
  fs.writeFileSync(path.join(dir, file), workflow(bytes));
  const plan = {
    roots: { contentRoot: dir, liveRoot: dir },
    scans: [{ id: "actionlint", class: "A", tool: "actionlint", requires: ["shellcheck"], args: [file], root: "content", command: `actionlint ${file}`, runScriptLimit: { files: [file], bytes: RUN_SCRIPT_LIMIT_BYTES } }],
  };
  return { plan, trackedFiles: [file] };
}

const noTools = { PATH: "/nonexistent-rk-run-script-limit" };

test("a run: step over the limit fails by its size when actionlint is not installed", async (t) => {
  const f = fixture(t, 3900);
  const result = await runScans(f.plan, { classes: ["A"], trackedFiles: f.trackedFiles, env: noTools, deps: { env: noTools } });
  const row = result.scans.find((s) => s.id === "actionlint");
  assert.equal(row.status, "fail");
  assert.equal(row.code, "RUN_SCRIPT_TOO_LARGE", JSON.stringify(row));
  assert.match(row.detail, new RegExp(`over ${RUN_SCRIPT_LIMIT_BYTES} bytes`));
  assert.match(row.detail, /big\.yml:7 \d+ bytes/);
});

test("a run: step under the limit still reports the tool problem, not its size", async (t) => {
  const f = fixture(t, 1000);
  const result = await runScans(f.plan, { classes: ["A"], trackedFiles: f.trackedFiles, env: noTools, deps: { env: noTools } });
  const row = result.scans.find((s) => s.id === "actionlint");
  assert.equal(row.status, "fail");
  assert.notEqual(row.code, "RUN_SCRIPT_TOO_LARGE", JSON.stringify(row));
});
