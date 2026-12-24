import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { restoreUpdate, stageUpdate, updateLedger } from "./chrome-update.mjs";

const PIN = "ci/chrome-for-testing.json";
const LOCK = "pnpm-lock.yaml";

/** A checkout on main holding two files the update writes and one it does not, and the ledger taken before any write. */
function checkout(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-chrome-stage-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", ...args], { cwd: root, encoding: "utf8" });
  const write = (file, text) => { fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true }); fs.writeFileSync(path.join(root, file), text); };
  const read = (file) => fs.readFileSync(path.join(root, file), "utf8");
  const staged = () => git("diff", "--cached", "--name-only").split("\n").filter(Boolean);
  git("init", "-q", "-b", "main");
  write(PIN, "1");
  write(LOCK, "1");
  write("notes.md", "1");
  git("add", "-A");
  git("commit", "-q", "-m", "base");
  const head = git("rev-parse", "HEAD").trim();
  const ledger = updateLedger(root);
  const update = (file, text) => { write(file, text); ledger.wrote(file); };
  return { root, git, write, read, staged, head, ledger, update };
}

test("the daily update stages only what it writes, and nothing when the checkout holds any other change", (t) => {
  const { root, write, staged, head, ledger, update } = checkout(t);
  update(PIN, "2");
  for (const [file, text] of [["stray dir/new.txt", "x"], ["notes.md", "2"], [LOCK, "theirs"]]) {
    write(file, text);
    assert.deepEqual(stageUpdate(root, ledger, head), { own: [PIN], others: [file], moved: null });
    assert.deepEqual(staged(), []);
    if (file === "stray dir/new.txt") fs.rmSync(path.join(root, "stray dir"), { recursive: true }); else write(file, "1");
  }
  write(PIN, "theirs");
  assert.deepEqual(stageUpdate(root, ledger, head), { own: [], others: [PIN], moved: null });
  assert.deepEqual(staged(), []);
  write(PIN, "2");
  assert.deepEqual(stageUpdate(root, ledger, head), { own: [PIN], others: [], moved: null });
  assert.deepEqual(staged(), [PIN]);
});

test("a failed update restores only what it wrote", (t) => {
  const { root, write, read, ledger, update } = checkout(t);
  update(PIN, "2");
  update(LOCK, "2");
  write(LOCK, "theirs");
  write("notes.md", "theirs");
  assert.deepEqual(restoreUpdate(root, ledger), [PIN]);
  assert.deepEqual([read(PIN), read(LOCK), read("notes.md")], ["1", "theirs", "theirs"]);
});

test("the daily update stages nothing off main or after HEAD moved", (t) => {
  const { root, git, write, staged, head, ledger, update } = checkout(t);
  update(PIN, "2");
  git("checkout", "-q", "-b", "feature");
  assert.equal(stageUpdate(root, ledger, head).moved, "on feature, not main");
  assert.deepEqual(staged(), []);
  git("checkout", "-q", "main");
  write("notes.md", "2");
  git("commit", "-q", "-m", "theirs", "--", "notes.md");
  assert.match(stageUpdate(root, ledger, head).moved, /^HEAD moved/);
  assert.deepEqual(staged(), []);
});
