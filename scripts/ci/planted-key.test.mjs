import assert from "node:assert/strict";
import os from "node:os";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

// End to end: the real preflight step on a scratch clone of this repository, as the gate runs it for a build that names a workspace.
test("a named build's preflight refuses a private key planted in the named folder, and passes without it", { timeout: 600_000 }, (t) => {
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
  const objects = path.resolve(root, git(root, "rev-parse", "--git-common-dir"), "objects");
  if (fs.existsSync(path.join(path.dirname(objects), "shallow"))) return t.skip("a shallow checkout has no parent commit to compare");
  const copy = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "planted-key-"));
  t.after(() => fs.rmSync(copy, { recursive: true, force: true }));
  // An empty repository that borrows this one's objects: the files of HEAD, no second copy of the history.
  git(copy, "init", "-q");
  fs.writeFileSync(path.join(copy, ".git/objects/info/alternates"), objects + "\n");
  git(copy, "reset", "-q", "--hard", git(root, "rev-parse", "HEAD"));
  const preflight = () => {
    const env = { ...process.env, GATE_LANE: "check", GATE_COMMIT: git(copy, "rev-parse", "HEAD"), GATE_WORKSPACES: "ax-go" };
    delete env.NODE_TEST_CONTEXT;
    return spawnSync(process.execPath, ["scripts/ci/gate-preflight.mjs"], { cwd: copy, encoding: "utf8", env });
  };
  const clean = preflight();
  assert.equal(clean.status, 0, clean.stdout + clean.stderr);
  assert.match(clean.stdout, /no CI plan for a build that names its workspaces; 1 named directories scanned/);
  const body = Buffer.from("made-up key, not a secret ".repeat(6)).toString("base64");
  fs.writeFileSync(path.join(copy, "ax/signing.pem"), `-----BEGIN PRIVATE KEY-----\n${body}\n-----END PRIVATE KEY-----\n`);
  git(copy, "add", "ax/signing.pem");
  git(copy, "-c", "user.name=preflight test", "-c", "user.email=test@example.invalid", "-c", "core.hooksPath=", "commit", "-q", "-m", "a made-up key in a named folder");
  const planted = preflight();
  assert.equal(planted.status, 1, planted.stdout + planted.stderr);
  assert.match(planted.stdout + planted.stderr, /secret scan refused ax\/signing\.pem/);
});
