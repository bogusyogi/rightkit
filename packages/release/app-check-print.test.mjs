import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { main, runAppCheck } from "./app-check.mjs";

// Some preflight rules enforce an invariant with no scan-gap id.
test("a rule with no gap id prints without one, listed and failing", async (t) => {
  const repo = mkdtempSync(path.join(os.tmpdir(), "app-check-print-"));
  t.after(() => rmSync(repo, { recursive: true, force: true }));
  writeFileSync(path.join(repo, "file.txt"), "text\n");
  const git = (...args) => execFileSync("git", args, { cwd: repo, windowsHide: true });
  git("init", "-q");
  git("add", "file.txt");
  git("-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "seed");
  const rules = [{ id: "no-gap", run: () => [{ problem: "found" }] }];

  const listed = [];
  await main(["--list"], { out: (line) => listed.push(line), rules });
  assert.deepEqual(listed, ["no-gap release"]);
  assert.match(runAppCheck({ repo, rules, central: null }).text, /^FAIL no-gap: found$/m);
});
