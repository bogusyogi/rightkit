import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { lockfileDigestsForBuild } from "./sealed-file-binding.mjs";

test("a lockfile that Git checked out with Windows line endings is the committed one, and an edited one is not", () => {
  const root = mkdtempSync(path.join(tmpdir(), "lock-eol-"));
  const git = (...args) => {
    const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", ...args], { cwd: root, encoding: "utf8" });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout.trim();
  };
  try {
    const lock = "version = 4\n\n[[package]]\nname = \"a\"\n";
    git("init", "-q");
    writeFileSync(path.join(root, ".gitattributes"), "* text=auto\n");
    writeFileSync(path.join(root, "Cargo.lock"), lock);
    git("add", "-A");
    git("commit", "-qm", "x");
    const commit = git("rev-parse", "HEAD");
    const committed = { "Cargo.lock": createHash("sha256").update(lock).digest("hex") };
    assert.deepEqual(lockfileDigestsForBuild({ repoRoot: root, commit }), committed);
    rmSync(path.join(root, "Cargo.lock"));
    git("-c", "core.eol=crlf", "-c", "core.autocrlf=true", "checkout", "--", "Cargo.lock"); // as the Dell's Git writes it
    assert.match(git("ls-files", "--eol", "Cargo.lock"), /w\/crlf/);
    assert.deepEqual(lockfileDigestsForBuild({ repoRoot: root, commit }), committed);
    writeFileSync(path.join(root, "Cargo.lock"), lock.replace("a", "b").replaceAll("\n", "\r\n"));
    assert.throws(() => lockfileDigestsForBuild({ repoRoot: root, commit }), /source bytes differ/);
  } finally { rmSync(root, { recursive: true, force: true }); }
});
