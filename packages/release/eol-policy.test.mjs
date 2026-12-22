// G04 reports CRLF confirmed in the committed bytes, not any carriage return, and refuses what it cannot read (rk#1659).
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { RULES } from "./app-check.mjs";

const rule = RULES.find((r) => r.id === "eol-policy");

// `.gitattributes` is written after the commit, so git does not normalise the bytes being committed.
function repository(t, files, attributes = "* text eol=lf\nraw.dat -text\n") {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-eol-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const git = (...args) => {
    const r = spawnSync("git", ["-C", root, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", "-c", "core.hooksPath=/dev/null", ...args], { encoding: "utf8", windowsHide: true });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout.trim();
  };
  git("init", "-q");
  for (const [file, content] of Object.entries(files)) fs.writeFileSync(path.join(root, file), content);
  git("add", "-A");
  git("commit", "-q", "-m", "files");
  fs.writeFileSync(path.join(root, ".gitattributes"), attributes);
  return { root, git, commit: git("rev-parse", "HEAD") };
}
const check = ({ root, commit }) => rule.run({ root, commit, repo: root });

test("a bare carriage return is not CRLF", (t) => {
  assert.deepEqual(check(repository(t, { "bare.txt": "one\rtwo\n" })), []);
});
test("committed CRLF is reported, and only for the files that hold it", (t) => {
  const findings = check(repository(t, { "crlf.txt": "one\r\ntwo\r\n", "bare.txt": "one\rtwo\n", "lf.txt": "one\ntwo\n" }));
  assert.equal(findings.length, 1);
  assert.match(findings[0].problem, /^1 file\(s\) committed with CRLF .*: crlf\.txt$/);
});
test("CRLF in a binary file or a -text file is left alone", (t) => {
  assert.deepEqual(check(repository(t, { "image.bin": "a\0b\r\n", "raw.dat": "one\r\n" })), []);
});
test("a commit or a blob that cannot be read is refused, not passed", (t) => {
  const repo = repository(t, { "crlf.txt": "one\r\n" });
  assert.throws(() => check({ ...repo, commit: "0".repeat(40) }), /git grep failed/);
  const blob = repo.git("rev-parse", `${repo.commit}:crlf.txt`);
  fs.rmSync(path.join(repo.root, ".git", "objects", blob.slice(0, 2), blob.slice(2)), { force: true });
  assert.throws(() => check(repo), /git grep failed/);
});
