import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { checkout, commit, git, repo } from "./fixture-repo.mjs";

const FILES = { "a.txt": "one\r\ntwo\n", "a/b.txt": "é", "a-b": "", "a/c/d.json": "{}\n", "ab/é.txt": "x" };

test("the commits are the ones git itself makes of the same files, and git finds no fault in them", (t) => {
  const { dir, sha } = repo(FILES);
  const second = commit(dir, { "a/b.txt": null, "z/new.txt": "new\n" });
  const real = fs.mkdtempSync(path.join(os.tmpdir(), "rk-fixture-real-"));
  t.after(() => fs.rmSync(real, { recursive: true, force: true }));
  git(real, ["init", "-q", "-b", "main"]);
  for (const [file, text] of Object.entries(FILES)) {
    fs.mkdirSync(path.dirname(path.join(real, file)), { recursive: true });
    fs.writeFileSync(path.join(real, file), text);
  }
  git(real, ["-c", "core.autocrlf=false", "add", "-A"]);
  const tree = git(real, ["write-tree"]);
  assert.equal(git(dir, ["rev-parse", `${sha}^{tree}`]), tree);
  git(dir, ["fsck", "--strict", "--no-dangling"]);
  assert.equal(git(dir, ["log", "--format=%H %s", "main"]), `${second} change\n${sha} base`);
  assert.equal(git(dir, ["-c", "core.quotepath=false", "diff", "--name-status", "--no-renames", sha, second]), "D\ta/b.txt\nA\tz/new.txt");
});

test("a branch starts at the current commit or at a named one, and the folder holds the files of the branch it is on", () => {
  const { dir, sha } = repo(FILES);
  const main = commit(dir, { "a.txt": "main\n", "only-main.txt": "m" });
  checkout(dir, "fix/x", sha);
  assert.equal(fs.readFileSync(path.join(dir, "a.txt"), "utf8"), FILES["a.txt"]);
  assert.equal(fs.existsSync(path.join(dir, "only-main.txt")), false);
  const side = commit(dir, { "a.txt": "side\n" });
  assert.equal(git(dir, ["rev-parse", "HEAD", "HEAD^", "fix/x", "main"]), [side, sha, side, main].join("\n"));
  checkout(dir, "main");
  assert.equal(fs.readFileSync(path.join(dir, "a.txt"), "utf8"), "main\n");
  checkout(dir, "next");
  assert.equal(git(dir, ["rev-parse", "next"]), main);
});
