import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

export function git(root, ...args) {
  return execFileSync("git", ["-C", root, ...args], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
}

export function write(root, rel, content) {
  const target = path.join(root, rel);
  mkdirSync(path.dirname(target), { recursive: true });
  writeFileSync(target, content);
}

export function read(root, rel) {
  return readFileSync(path.join(root, rel), "utf8");
}

export function commitAll(root, message = "fixture") {
  git(root, "add", "-A");
  git(root, "-c", "commit.gpgsign=false", "commit", "-q", "-m", message);
}

export function makeRepo(files = {}) {
  const root = mkdtempSync(path.join(os.tmpdir(), "rightkit-lint-"));
  git(root, "init", "-q");
  git(root, "config", "user.email", "fixture@example.invalid");
  git(root, "config", "user.name", "fixture");
  for (const [rel, content] of Object.entries(files)) write(root, rel, content);
  if (Object.keys(files).length) commitAll(root);
  return root;
}
