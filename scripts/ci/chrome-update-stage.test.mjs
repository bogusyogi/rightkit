import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { stageUpdate } from "./chrome-update.mjs";

test("the daily update stages only what it writes, and nothing when the checkout holds any other change", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-chrome-stage-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", ...args], { cwd: root, encoding: "utf8" });
  const write = (file, text) => { fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true }); fs.writeFileSync(path.join(root, file), text); };
  const staged = () => git("diff", "--cached", "--name-only").split("\n").filter(Boolean);
  git("init", "-q");
  write("ci/chrome-for-testing.json", "1");
  write("notes.md", "1");
  git("add", "-A");
  git("commit", "-q", "-m", "base");

  write("ci/chrome-for-testing.json", "2");
  for (const [file, text] of [["stray dir/new.txt", "x"], ["notes.md", "2"]]) {
    write(file, text);
    assert.deepEqual(stageUpdate(root), { own: ["ci/chrome-for-testing.json"], others: [file] });
    assert.deepEqual(staged(), []);
    if (file === "notes.md") write(file, "1"); else fs.rmSync(path.join(root, "stray dir"), { recursive: true });
  }
  assert.deepEqual(stageUpdate(root), { own: ["ci/chrome-for-testing.json"], others: [] });
  assert.deepEqual(staged(), ["ci/chrome-for-testing.json"]);
});
